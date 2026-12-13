use crate::episode::Episode;
use anime_playback::{ChoiceError, Target, unique_file};
use anime_providers::{Request, subsplease};
use axum::{
    extract::{Path, State},
    http::{HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use debrid::{Client, FileId, InfoHash, Kind, Magnet, State as Files, Transfer};
use moka::future::Cache;
use std::{slice, sync::Arc, time::Duration};
use tokio::time::{Instant, timeout_at};

pub(crate) struct Choice {
    pub(crate) episode: Episode,
    pub(crate) resolution: String,
    pub(crate) hash: InfoHash,
}
pub(crate) type Tickets = Cache<String, Arc<Choice>>;
#[derive(Clone)]
pub(crate) struct Playback {
    subs: subsplease::Client,
    tickets: Tickets,
    account: Client,
    transfers: Cache<InfoHash, Transfer>,
}
fn provider(error: debrid::Error) -> Status {
    tracing::warn!(phase=?error.phase,kind=?error.kind,outcome_unknown=error.outcome_unknown,"playback failed");
    if error.outcome_unknown {
        return Status::BAD_GATEWAY;
    }
    match error.kind {
        Kind::BlockedFile | Kind::AccessDenied => Status::FORBIDDEN,
        Kind::UnverifiedMapping | Kind::InvalidSelection | Kind::Conflict => Status::CONFLICT,
        Kind::RateLimited
        | Kind::NotReady
        | Kind::Transport
        | Kind::Deadline
        | Kind::ActiveLimit => Status::SERVICE_UNAVAILABLE,
        _ => Status::BAD_GATEWAY,
    }
}
fn file(error: ChoiceError) -> Status {
    match error {
        ChoiceError::Pending => Status::SERVICE_UNAVAILABLE,
        ChoiceError::Blocked => Status::FORBIDDEN,
        _ => Status::CONFLICT,
    }
}
impl Playback {
    pub(crate) fn new(subs: subsplease::Client, tickets: Tickets, account: Client) -> Self {
        Self {
            subs,
            tickets,
            account,
            transfers: Cache::builder()
                .max_capacity(256)
                .time_to_idle(Duration::from_secs(3600))
                .build(),
        }
    }
    async fn verify(&self, key: &str, choice: &Choice, budget: Request) -> Result<Magnet, Status> {
        let list = self
            .subs
            .inventory(&choice.episode.slug, budget.fresh())
            .await
            .map_err(|error| {
                tracing::warn!(%error, "inventory check failed");
                Status::SERVICE_UNAVAILABLE
            })?;
        let Some((_, download)) = choice
            .episode
            .choices(&list.value)
            .into_iter()
            .find(|(_, d)| d.magnet.hash() == choice.hash && d.resolution == choice.resolution)
        else {
            if list.value.rejected > 0 {
                return Err(Status::SERVICE_UNAVAILABLE);
            }
            self.tickets.invalidate(key).await;
            return Err(Status::GONE);
        };
        Ok(download.magnet.clone())
    }

    async fn resolve(&self, key: &str, budget: Request) -> Result<HeaderValue, Status> {
        let choice = self.tickets.get(key).await.ok_or(Status::GONE)?;
        let magnet = self.verify(key, &choice, budget).await?;
        let transfer = self
            .transfers
            .try_get_with(choice.hash, self.account.submit(magnet))
            .await
            .map_err(|e| provider(*e))?;
        let target = Target::SubsPleaseEpisode(choice.episode.number.get());
        let id = playable_file(&transfer, target).await?;
        let url = transfer.link(&id).await.map_err(provider)?;
        HeaderValue::from_str(url.as_str()).map_err(|_| Status::BAD_GATEWAY)
    }
}

async fn playable_file(transfer: &Transfer, target: Target<'_>) -> Result<FileId, Status> {
    let initial = transfer.wait().await.map_err(provider)?;
    let id = unique_file(&initial, target).map_err(file)?;
    match initial {
        Files::Available(_) => return Ok(id.clone()),
        Files::Pending(_) => return Err(Status::SERVICE_UNAVAILABLE),
        Files::NeedsSelection(_) => {}
    }
    let selected = transfer
        .select(slice::from_ref(id))
        .await
        .map_err(provider)?;
    let ready = match selected {
        Files::Pending(_) => transfer.wait().await.map_err(provider)?,
        other => other,
    };
    if !matches!(ready, Files::Available(_)) || unique_file(&ready, target).map_err(file)? != id {
        return Err(Status::CONFLICT);
    }
    Ok(id.clone())
}

pub(crate) async fn probe(State(app): State<Playback>, Path(key): Path<String>) -> Status {
    if app.tickets.contains_key(&key) {
        Status::OK
    } else {
        Status::GONE
    }
}
pub(crate) async fn open(State(app): State<Playback>, Path(key): Path<String>) -> Response {
    let start = Instant::now();
    let budget = Request::new(Duration::from_secs(25));
    let result = timeout_at(budget.deadline, app.resolve(&key, budget))
        .await
        .unwrap_or(Err(Status::SERVICE_UNAVAILABLE));
    let response = match result {
        Ok(location) => {
            (Status::TEMPORARY_REDIRECT, [(header::LOCATION, location)]).into_response()
        }
        Err(Status::SERVICE_UNAVAILABLE) => {
            (Status::SERVICE_UNAVAILABLE, [(header::RETRY_AFTER, "5")]).into_response()
        }
        Err(status) => status.into_response(),
    };
    tracing::info!(
        event = "addon.play",
        status = response.status().as_u16(),
        elapsed_ms = start.elapsed().as_millis()
    );
    response
}
