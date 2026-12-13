use crate::{
    availability::{Availability, Intent},
    episode::Episode,
};
use anime_playback::{ChoiceError, Target, unique_file};
use anime_providers::{Request, subsplease};
use axum::{
    extract::{Path, State},
    http::{HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Redirect, Response},
};
use data_encoding::BASE64URL_NOPAD;
use debrid::{
    Client, FileId, InfoHash, Kind, Known, Magnet, Pending, Phase, State as Files, SubmitPolicy,
    Transfer,
};
use moka::future::Cache;
use std::{slice, sync::Arc, time::Duration};
use tokio::time::{Instant, timeout_at};
use tracing::field;

pub(crate) struct Choice {
    pub(crate) episode: Episode,
    pub(crate) title: String,
    pub(crate) resolution: String,
    pub(crate) hash: InfoHash,
}
impl Choice {
    pub(crate) fn quality(&self) -> String {
        let suffix = if self.resolution.parse::<u32>().is_ok() {
            "p"
        } else {
            ""
        };
        format!("{}{suffix}", self.resolution)
    }

    pub(crate) fn target(&self) -> Target<'static> {
        Target::SubsPleaseEpisode(self.episode.number.get())
    }
}

pub(crate) fn random_key() -> Result<String, anime_providers::Error> {
    let mut random = [0u8; 24];
    getrandom::fill(&mut random).map_err(|_| anime_providers::Error::Busy)?;
    Ok(BASE64URL_NOPAD.encode(&random))
}

pub(crate) struct Ticket {
    pub(crate) choice: Choice,
    pub(crate) intent: Intent,
}

pub(crate) type Tickets = Cache<String, Arc<Ticket>>;
#[derive(Clone)]
pub(crate) struct Playback {
    subs: subsplease::Client,
    tickets: Tickets,
    availability: Arc<Availability>,
    notice: String,
    probes: Cache<String, Probe>,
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
        Kind::NotCached
        | Kind::RateLimited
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
    pub(crate) fn new(
        subs: subsplease::Client,
        tickets: Tickets,
        account: Client,
        availability: Arc<Availability>,
        notice: String,
    ) -> Self {
        Self {
            subs,
            tickets,
            account,
            availability,
            notice,
            // Desktop opens the same URL several times to identify the format.
            probes: Cache::builder()
                .max_capacity(4096)
                .time_to_live(Duration::from_secs(5))
                .build(),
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

    async fn acquire(
        &self,
        key: &str,
        choice: &Choice,
        intent: Intent,
        budget: Request,
    ) -> Result<Transfer, Status> {
        let magnet = self.verify(key, choice, budget).await?;
        let hash = choice.hash;
        let policy = match intent {
            Intent::Existing(expected) => {
                let t = self
                    .account
                    .resume(hash, expected)
                    .await
                    .ok_or(Status::GONE)?;
                return Ok(self.transfers.get_with(hash, async { t }).await);
            }
            Intent::Submit(policy) => policy,
        };
        self.transfers
            .try_get_with(hash, async {
                if matches!(self.account.known(hash).await, Known::Absent) {
                    if policy == SubmitPolicy::CachedOnly && self.availability.refused(hash) {
                        return Err(Status::SERVICE_UNAVAILABLE);
                    }
                    if let Some(error) = self.availability.cooldown(Phase::Submit).await {
                        return Err(provider(error));
                    }
                }
                match self.account.submit_with(magnet, policy).await {
                    Ok(t) => Ok(t),
                    Err(error) => {
                        if error.kind == Kind::NotCached {
                            self.availability.refuse(hash).await;
                        }
                        self.availability.failed(error).await;
                        Err(provider(error))
                    }
                }
            })
            .await
            .map_err(|status| *status)
    }

    async fn resolve(
        &self,
        key: &str,
        ticket: &Ticket,
        budget: Request,
        phase: &mut Phase,
    ) -> Result<Destination, Status> {
        let probe = self
            .probes
            .try_get_with_by_ref(
                key,
                Box::pin(async {
                    let transfer = self
                        .acquire(key, &ticket.choice, ticket.intent, budget)
                        .await?;
                    let reference = transfer.reference();
                    self.availability.invalidate(reference).await;
                    let result = self.prepare(&transfer, ticket.choice.target(), phase).await;
                    if let Ok(Probe::Pending(reason)) = result {
                        self.availability.pending(reference, reason).await;
                    } else {
                        self.availability.invalidate(reference).await;
                    }
                    result
                }),
            )
            .await
            .map_err(|status| *status)?;
        match probe {
            Probe::Pending(reason) => {
                *phase = Phase::Inspect;
                Ok(Destination::Pending(reason))
            }
            Probe::Ready(transfer, id) => {
                // Only pending notices survive the probe. Links must be fresh for each GET.
                self.probes.invalidate(key).await;
                *phase = Phase::Link;
                let url = self
                    .availability
                    .operation(Phase::Link, transfer.link(&id))
                    .await
                    .map_err(provider)?;
                HeaderValue::from_str(url.as_str())
                    .map(Destination::Media)
                    .map_err(|_| Status::BAD_GATEWAY)
            }
        }
    }

    async fn prepare(
        &self,
        transfer: &Transfer,
        target: Target<'_>,
        phase: &mut Phase,
    ) -> Result<Probe, Status> {
        *phase = Phase::Inspect;
        let initial = self
            .availability
            .operation(Phase::Inspect, transfer.wait())
            .await
            .map_err(provider)?;
        if let Files::Pending(reason) = initial {
            return Ok(Probe::Pending(reason));
        }
        let id = unique_file(&initial, target).map_err(file)?;
        if matches!(initial, Files::NeedsSelection(_)) {
            if self.availability.policy == SubmitPolicy::CachedOnly {
                return Err(Status::FORBIDDEN);
            }
            *phase = Phase::Select;
            let selected = self
                .availability
                .operation(Phase::Select, transfer.select(slice::from_ref(id)))
                .await
                .map_err(provider)?;
            let ready = match selected {
                Files::Pending(_) => {
                    *phase = Phase::Inspect;
                    self.availability
                        .operation(Phase::Inspect, transfer.wait())
                        .await
                        .map_err(provider)?
                }
                other => other,
            };
            if let Files::Pending(reason) = ready {
                return Ok(Probe::Pending(reason));
            }
            if unique_file(&ready, target).map_err(file)? != id
                || !matches!(ready, Files::Available(_))
            {
                return Err(Status::CONFLICT);
            }
        }
        Ok(Probe::Ready(transfer.clone(), id.clone()))
    }
}

#[derive(Clone)]
enum Probe {
    Ready(Transfer, FileId),
    Pending(Pending),
}

enum Destination {
    Media(HeaderValue),
    Pending(Pending),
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
    let Some(ticket) = app.tickets.get(&key).await else {
        return Status::GONE.into_response();
    };
    let mut phase = Phase::Submit;
    let result = timeout_at(
        budget.deadline,
        app.resolve(&key, &ticket, budget, &mut phase),
    )
    .await
    .unwrap_or(Err(Status::SERVICE_UNAVAILABLE));
    let pending = match result {
        Ok(Destination::Pending(reason)) => Some(reason),
        _ => None,
    };
    let (outcome, response) = match result {
        Ok(Destination::Media(location)) => (
            "redirect",
            (Status::TEMPORARY_REDIRECT, [(header::LOCATION, location)]).into_response(),
        ),
        Ok(Destination::Pending(Pending::Paused)) => ("paused", Status::CONFLICT.into_response()),
        Ok(Destination::Pending(_)) => ("notice", Redirect::temporary(&app.notice).into_response()),
        Err(Status::SERVICE_UNAVAILABLE) => (
            "failed",
            (Status::SERVICE_UNAVAILABLE, [(header::RETRY_AFTER, "5")]).into_response(),
        ),
        Err(status) => ("failed", status.into_response()),
    };
    tracing::info!(
        event = "addon.play",
        intent = match ticket.intent {
            Intent::Existing(_) => "existing",
            Intent::Submit(SubmitPolicy::AllowDownload) => "may_download",
            Intent::Submit(SubmitPolicy::CachedOnly) => "cached_only",
        },
        ?phase,
        pending = pending.map(field::debug),
        result = outcome,
        status = response.status().as_u16(),
        elapsed_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
    );
    response
}
