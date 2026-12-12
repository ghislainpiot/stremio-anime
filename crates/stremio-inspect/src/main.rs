mod fixture;

use std::{
    error::Error,
    io::{self, Write},
    net::SocketAddr,
    process::ExitCode,
    time::{Duration, Instant},
};

use clap::{Args, Parser, Subcommand};
use fixture::fixture;
use stremio_sdk::{
    Query, Request, Resource,
    client::{Client, ClientError},
    query, server,
};
use tokio::net::TcpListener;

/// Inspect the local fixture or a running Stremio add-on.
#[derive(Parser)]
struct Cli {
    /// Query this HTTP(S) manifest URL instead of the local fixture.
    #[arg(long, value_name = "MANIFEST_URL", global = true)]
    url: Option<String>,
    /// Report the transport, resource and elapsed time on stderr.
    #[arg(short, long, global = true)]
    verbose: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the fixture over HTTP.
    Serve {
        #[arg(long, default_value = "127.0.0.1:7000")]
        bind: SocketAddr,
    },
    /// List capabilities and catalogs.
    Manifest,
    /// List items in a catalog.
    Catalog(Parameters),
    /// Look up an item and its videos.
    Meta(Parameters),
    /// List streams for a video.
    Stream(Parameters),
    /// List subtitles for a video.
    Subtitles(Parameters),
}

#[derive(Args)]
struct Parameters {
    #[arg(value_name = "TYPE")]
    content_type: String,
    id: String,
    /// Pass an unencoded extra. Repeat the flag to pass more than one.
    #[arg(long, value_name = "KEY=VALUE")]
    extra: Vec<String>,
}

impl Parameters {
    fn into_query(self, resource: Resource) -> Query {
        let mut request = Request::new(self.content_type, self.id).unwrap_or_else(|_| {
            usage_error("expected a nonempty type and ID without dot segments")
        });
        for extra in self.extra {
            let Some((key, value)) = extra.split_once('=').filter(|(key, _)| !key.is_empty())
            else {
                usage_error("expected --extra KEY=VALUE");
            };
            request = request.with_extra(key, value);
        }
        Query::Resource(resource, request)
    }
}

fn usage_error(message: &str) -> ! {
    use clap::{CommandFactory, error::ErrorKind};
    Cli::command()
        .error(ErrorKind::InvalidValue, message)
        .exit()
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    if let Err(error) = run(Cli::parse()).await {
        eprintln!("error: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn run(cli: Cli) -> Result<(), Box<dyn Error>> {
    let request = match cli.command {
        Command::Serve { bind } => {
            if cli.url.is_some() {
                usage_error("serve does not accept --url");
            }
            let listener = TcpListener::bind(bind).await?;
            eprintln!("http://{}/manifest.json", listener.local_addr()?);
            axum::serve(listener, server::router(fixture())).await?;
            return Ok(());
        }
        Command::Manifest => Query::Manifest,
        Command::Catalog(args) => args.into_query(Resource::Catalog),
        Command::Meta(args) => args.into_query(Resource::Meta),
        Command::Stream(args) => args.into_query(Resource::Stream),
        Command::Subtitles(args) => args.into_query(Resource::Subtitles),
    };

    let resource = match &request {
        Query::Manifest => "manifest",
        Query::Resource(kind, _) => kind.as_str(),
    };
    let start = Instant::now();
    let transport = if cli.url.is_some() { "http" } else { "local" };
    let result = inspect(request, cli.url.as_deref()).await;
    if cli.verbose {
        let status = if result.is_ok() {
            "completed"
        } else {
            "failed"
        };
        eprintln!("{transport} {resource} {status} in {:?}", start.elapsed());
    }
    let json = result?;
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, &json)?;
    writeln!(stdout)?;
    Ok(())
}

async fn inspect(request: Query, url: Option<&str>) -> Result<serde_json::Value, Box<dyn Error>> {
    if let Some(url) = url {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(30));
        let remote = match Client::new(http, url) {
            Err(ClientError::InvalidUrl) => {
                usage_error("expected an HTTP(S) manifest URL ending in /manifest.json")
            }
            result => result?,
        };
        Ok(remote.query(&request).await?)
    } else {
        Ok(serde_json::to_value(query(&fixture(), request).await?)?)
    }
}
