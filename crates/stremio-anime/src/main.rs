mod addon;
mod availability;
mod config;
mod episode;
mod notice;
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
use config::Config;
use moka::future::Cache;
use std::{env, error::Error, io, sync::Arc, time::Duration};
use stremio_sdk::server;
use tokio::{net::TcpListener, signal};
use url::Url;

fn routes(
    base: Url,
    key: &str,
    subs: subsplease::Client,
    account: debrid::Client,
    tickets: play::Tickets,
    policy: debrid::SubmitPolicy,
) -> Router {
    let availability = Arc::new(availability::Availability::new(account.clone(), policy));
    let notice = format!("{base}notice/preparing.mp4");
    let browse = addon::Browse::new(base, subs.clone(), tickets.clone(), availability.clone());
    let playback = play::Playback::new(subs, tickets, account, availability, notice);
    Router::new()
        .nest(&format!("/a/{key}"), server::router(browse.clone()))
        .route("/poster/{id}", get(addon::poster).with_state(browse))
        .route(
            "/play/{ticket}",
            get(play::open).head(play::probe).with_state(playback),
        )
        .route("/notice/preparing.mp4", get(notice::preparing))
        .layer(middleware::from_fn(private))
}

async fn private(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
        .headers_mut()
        .entry(header::REFERRER_POLICY)
        .or_insert(HeaderValue::from_static("no-referrer"));
    response
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt()
        .json()
        .with_writer(io::stderr)
        .init();
    let Config {
        listen,
        base,
        key,
        policy,
    } = match env::args().nth(1).as_deref() {
        Some("url") => {
            println!("{}", Config::load()?.manifest());
            return Ok(());
        }
        None => Config::load()?,
        _ => return Err("usage: stremio-anime [url]".into()),
    };
    let (provider, token) = config::account()?;
    let account = debrid::Client::new(provider, token, Duration::from_secs(8))?;
    let subs = subsplease::Client::new()?;
    let listener = TcpListener::bind(listen).await?;
    let tickets = Cache::builder()
        .max_capacity(4096)
        .time_to_live(Duration::from_secs(1800))
        .build();
    let app = routes(base, &key, subs.clone(), account, tickets, policy);
    tracing::info!(addr = %listen, ?provider, ?policy, "listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = signal::ctrl_c().await;
        })
        .await?;
    subs.stop().await;
    Ok(())
}
