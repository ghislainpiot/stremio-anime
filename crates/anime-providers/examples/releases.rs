//! Read a source twice to show cold and warm operations without submitting a transfer.
use anime_providers::{
    Request,
    animetosho::{self, Aid, Eid},
    subsplease,
};
use std::{env, error::Error, io, time::Duration};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt()
        .json()
        .with_writer(io::stderr)
        .init();
    let args: Vec<_> = env::args().skip(1).collect();
    let request = || Request::new(Duration::from_secs(12));
    match args.as_slice() {
        [name, slug] if name == "subsplease" => {
            let client = subsplease::Client::new()?;
            let slug = slug.parse()?;
            for _ in 0..2 {
                let read = client.inventory(&slug, request()).await?;
                println!(
                    "{} releases, {} rejected, age {:?}",
                    read.value.releases.len(),
                    read.value.rejected,
                    read.age
                );
            }
        }
        [name, aid, rest @ ..] if name == "animetosho" && rest.len() <= 1 => {
            let client = animetosho::Client::new()?;
            let aid = Aid(aid.parse()?);
            let eid = rest.first().map(|id| id.parse().map(Eid)).transpose()?;
            for _ in 0..2 {
                let read = client.releases(aid, eid, request()).await?;
                println!(
                    "{} releases, {} rejected, age {:?}",
                    read.value.rows.len(),
                    read.value.rejected,
                    read.age
                );
            }
        }
        _ => return Err("expected subsplease <slug> or animetosho <aid> [eid]".into()),
    }
    Ok(())
}
