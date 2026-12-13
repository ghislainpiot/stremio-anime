use stremio_sdk::server;
mod addon;
mod episode;
mod play;
#[cfg(test)]
mod tests;
use anime_providers::subsplease;
use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, header},
    middleware::{self, Next},
    response::Response,
    routing::get,
};
use data_encoding::BASE64URL_NOPAD;
use debrid::Provider;
use moka::future::Cache;
use std::{
    env,
    error::Error,
    io,
    net::{Ipv4Addr, SocketAddr},
    time::Duration,
};
use tokio::{net::TcpListener, signal};

fn routes(
    addr: SocketAddr,
    key: &str,
    subs: subsplease::Client,
    account: debrid::Client,
    tickets: play::Tickets,
) -> Router {
    let browse = addon::Browse::new(format!("http://{addr}"), subs.clone(), tickets.clone());
    let playback = play::Playback::new(subs, tickets, account);
    Router::new()
        .nest(&format!("/a/{key}"), server::router(browse.clone()))
        .route("/poster/{id}", get(addon::poster).with_state(browse))
        .route(
            "/play/{ticket}",
            get(play::open).head(play::probe).with_state(playback),
        )
        .layer(middleware::from_fn(private))
}

async fn private(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt()
        .json()
        .with_writer(io::stderr)
        .init();
    let key = env::var("STREMIO_ANIME_KEY").map_err(|_| "missing STREMIO_ANIME_KEY")?;
    if key.len() != 32 || BASE64URL_NOPAD.decode(key.as_bytes()).is_err() {
        return Err("expected a 32-character base64url installation key".into());
    }
    let port = env::var("STREMIO_ANIME_PORT")
        .unwrap_or_else(|_| "7010".to_owned())
        .parse::<u16>()?;
    if port == 0 {
        return Err("use a non-zero port".into());
    }
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    match env::args().nth(1).as_deref() {
        Some("url") => {
            println!("http://{addr}/a/{key}/manifest.json");
            return Ok(());
        }
        None => {}
        _ => return Err("usage: stremio-anime [url]".into()),
    }
    let (provider, var) = match env::var("STREMIO_ANIME_PROVIDER").as_deref() {
        Ok("torbox") => (Provider::TorBox, "TORBOX_TOKEN"),
        Ok("realdebrid") => (Provider::RealDebrid, "REALDEBRID_TOKEN"),
        _ => return Err("set STREMIO_ANIME_PROVIDER to torbox or realdebrid".into()),
    };
    let account = debrid::Client::new(
        provider,
        env::var(var).map_err(|_| "missing debrid token")?,
        Duration::from_secs(8),
    )?;
    let subs = subsplease::Client::new()?;
    let listener = TcpListener::bind(addr).await?;
    let tickets = Cache::builder()
        .max_capacity(4096)
        .time_to_live(Duration::from_secs(1800))
        .build();
    let app = routes(addr, &key, subs.clone(), account, tickets);
    tracing::info!(%addr,?provider,"listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = signal::ctrl_c().await;
        })
        .await?;
    subs.stop().await;
    Ok(())
}
