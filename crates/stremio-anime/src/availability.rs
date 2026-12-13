use anime_playback::unique_file;
use debrid::{
    Cache as Hint, Client, Error, InfoHash, Kind, Known, MAX_BATCH, Pending, Phase, State,
    SubmitPolicy, Transfer, TransferRef,
};
use moka::{Expiry, future::Cache};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant as StdInstant},
};
use tokio::{
    sync::{Mutex, Semaphore},
    time::{Instant, timeout_at},
};

use crate::play::Choice;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Intent {
    Existing(TransferRef),
    Submit(SubmitPolicy),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Ready(TransferRef),
    Cached,
    Continue(TransferRef),
    MayDownload,
    Unknown,
    Pending(TransferRef, Pending),
    Download,
    CheckStatus(TransferRef),
    Omit,
}

impl Action {
    pub(crate) fn intent(self, policy: SubmitPolicy) -> Option<Intent> {
        match self {
            Self::Ready(id) | Self::CheckStatus(id) | Self::Pending(id, _) => {
                Some(Intent::Existing(id))
            }
            Self::Cached | Self::Unknown => Some(Intent::Submit(SubmitPolicy::CachedOnly)),
            Self::Continue(id) if policy == SubmitPolicy::AllowDownload => {
                Some(Intent::Existing(id))
            }
            Self::Download | Self::MayDownload if policy == SubmitPolicy::AllowDownload => {
                Some(Intent::Submit(policy))
            }
            _ => None,
        }
    }

    pub(crate) fn rank(self) -> u8 {
        match self {
            Self::Ready(_) => 0,
            Self::Cached => 1,
            Self::Continue(_) | Self::MayDownload | Self::Unknown => 2,
            Self::Pending(..) | Self::CheckStatus(_) => 3,
            Self::Download => 4,
            Self::Omit => 5,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Ready(_) => "Ready",
            Self::Cached => "Cached",
            Self::Continue(_) => "Continue · May download",
            Self::MayDownload => "May download",
            Self::Unknown => "Unknown",
            Self::Pending(_, Pending::Metadata) => "Preparing",
            Self::Pending(_, Pending::Queued) => "Queued",
            Self::Pending(_, Pending::Downloading) => "Downloading",
            Self::Pending(_, Pending::Processing) => "Processing",
            Self::Pending(_, Pending::Paused) => "Paused",
            Self::Download => "Download",
            Self::CheckStatus(_) => "Check status",
            Self::Omit => "Unavailable",
        }
    }

    pub(crate) fn guidance(self) -> &'static str {
        match self {
            Self::Ready(_) => "The episode file is ready.",
            Self::Cached => "The provider reports a cached copy.",
            Self::Continue(_) | Self::MayDownload => "Play now. This may start a download.",
            Self::Unknown => "Try cached playback only. If it fails, reload streams.",
            Self::Download => "Start a download and play if ready.",
            Self::Pending(..) | Self::CheckStatus(_) => {
                "Check the existing transfer and play if ready."
            }
            Self::Omit => "",
        }
    }

    fn new_release(guarded: bool, hint: Option<Hint>) -> Self {
        match hint {
            Some(Hint::Miss) => Self::Download,
            _ if !guarded => Self::MayDownload,
            Some(Hint::Hit) => Self::Cached,
            _ => Self::Unknown,
        }
    }

    fn failure(error: Error) -> Option<Self> {
        match error.kind {
            Kind::Authentication
            | Kind::AccessDenied
            | Kind::PlanRestricted
            | Kind::ActiveLimit
            | Kind::TransferFailed
            | Kind::BlockedFile
            | Kind::Conflict
            | Kind::InvalidSelection
            | Kind::UnverifiedMapping => Some(Self::Omit),
            Kind::RateLimited if error.phase != Phase::Cache => Some(Self::Omit),
            _ if error.phase == Phase::Inspect && error.http_status == Some(404) => {
                Some(Self::Omit)
            }
            _ => None,
        }
    }

    fn observed(transfer: &Transfer, state: &State, choice: &Choice) -> Self {
        if let State::Pending(phase) = state {
            return if *phase == Pending::Paused {
                Self::Omit
            } else {
                Self::Pending(transfer.reference(), *phase)
            };
        }
        match unique_file(state, choice.target()) {
            Ok(_) if matches!(state, State::Available(_)) => Self::Ready(transfer.reference()),
            Ok(_) if transfer.can_select() => Self::Continue(transfer.reference()),
            _ => Self::Omit,
        }
    }
}

type Hits = Arc<HashSet<InfoHash>>;

struct Report {
    requested: Vec<InfoHash>,
    hits: Option<Hits>,
    problem: Option<Action>,
    calls: u8,
}

impl Report {
    fn hint(&self, hash: InfoHash) -> Option<Hint> {
        let hits = self.hits.as_ref()?;
        self.requested.binary_search(&hash).ok()?;
        Some(if hits.contains(&hash) {
            Hint::Hit
        } else {
            Hint::Miss
        })
    }
}

struct ReportExpiry;
impl Expiry<Vec<InfoHash>, Hits> for ReportExpiry {
    fn expire_after_create(
        &self,
        keys: &Vec<InfoHash>,
        hits: &Hits,
        _: StdInstant,
    ) -> Option<Duration> {
        Some(Duration::from_secs(if hits.len() == keys.len() {
            30
        } else {
            10
        }))
    }
}

// Only this view can read the ledger during browsing. A snapshot never owns a transfer.
pub(crate) struct Availability {
    account: Client,
    pub(crate) policy: SubmitPolicy,
    reports: Cache<Vec<InfoHash>, Hits>,
    observations: Cache<TransferRef, Arc<State>>,
    refusals: Cache<InfoHash, ()>,
    permits: Semaphore,
    cooldowns: Mutex<HashMap<Phase, (Instant, Error)>>,
}

impl Availability {
    pub(crate) fn new(account: Client, policy: SubmitPolicy) -> Self {
        Self {
            account,
            policy,
            reports: Cache::builder()
                .max_capacity(512)
                .expire_after(ReportExpiry)
                .build(),
            observations: Cache::builder()
                .max_capacity(256)
                .time_to_live(Duration::from_secs(5))
                .build(),
            refusals: Cache::builder()
                .max_capacity(512)
                .time_to_live(Duration::from_secs(30))
                .build(),
            permits: Semaphore::new(4),
            cooldowns: Mutex::default(),
        }
    }

    pub(crate) async fn cooldown(&self, phase: Phase) -> Option<Error> {
        self.cooldowns
            .lock()
            .await
            .get(&phase)
            .and_then(|(until, error)| (*until > Instant::now()).then_some(*error))
    }

    pub(crate) async fn failed(&self, error: Error) {
        let delay = match error.kind {
            Kind::RateLimited | Kind::Authentication | Kind::PlanRestricted | Kind::ActiveLimit => {
                10
            }
            Kind::Transport | Kind::Deadline | Kind::Malformed
                if matches!(error.phase, Phase::Cache | Phase::Inspect) =>
            {
                2
            }
            _ if error.retry_after.is_some() => 1,
            _ => return,
        };
        let delay = error
            .retry_after
            .unwrap_or_default()
            .max(Duration::from_secs(delay));
        let Some(until) = Instant::now().checked_add(delay) else {
            return;
        };
        let mut cooldowns = self.cooldowns.lock().await;
        if cooldowns
            .get(&error.phase)
            .is_none_or(|(old, _)| *old < until)
        {
            cooldowns.insert(error.phase, (until, error));
        }
    }

    pub(crate) fn refused(&self, hash: InfoHash) -> bool {
        self.refusals.contains_key(&hash)
    }

    pub(crate) async fn refuse(&self, hash: InfoHash) {
        self.refusals.insert(hash, ()).await;
    }

    pub(crate) async fn invalidate(&self, id: TransferRef) {
        self.observations.invalidate(&id).await;
    }

    pub(crate) async fn pending(&self, id: TransferRef, reason: Pending) {
        self.observations
            .insert(id, Arc::new(State::Pending(reason)))
            .await;
    }

    /// Share endpoint cooldowns between optional reads and playback.
    pub(crate) async fn operation<T>(
        &self,
        phase: Phase,
        request: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        if let Some(error) = self.cooldown(phase).await {
            return Err(error);
        }
        let result = request.await;
        if let Err(error) = &result {
            self.failed(*error).await;
        }
        result
    }

    async fn read<T>(
        &self,
        phase: Phase,
        request: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Option<Error>> {
        let _permit = self.permits.try_acquire().map_err(|_| None)?;
        self.operation(phase, request).await.map_err(Some)
    }

    async fn inspect(&self, transfer: &Transfer) -> Result<Arc<State>, Action> {
        self.observations
            .try_get_with(transfer.reference(), async {
                self.read(Phase::Inspect, transfer.inspect_once())
                    .await
                    .map(Arc::new)
            })
            .await
            .map_err(|e| {
                e.and_then(Action::failure)
                    .unwrap_or(Action::CheckStatus(transfer.reference()))
            })
    }

    async fn playable_action(&self, transfer: &Transfer, state: &State, choice: &Choice) -> Action {
        let action = Action::observed(transfer, state, choice);
        let phase = match action {
            Action::Ready(_) => Phase::Link,
            Action::Continue(_) => Phase::Select,
            _ => return action,
        };
        self.cooldown(phase)
            .await
            .and_then(Action::failure)
            .unwrap_or(action)
    }

    async fn probe(&self, mut requested: Vec<InfoHash>, deadline: Instant) -> Report {
        requested.sort_unstable();
        let mut calls = 0;
        let (hits, problem) = if requested.is_empty() || Instant::now() >= deadline {
            (None, None)
        } else {
            let report = self.reports.try_get_with(requested.clone(), async {
                self.read(Phase::Cache, async {
                    calls += 1;
                    self.account.cache_batch(&requested).await
                })
                .await
                .map(Arc::new)
            });
            match timeout_at(deadline, report).await {
                Ok(Ok(hits)) => (Some(hits), None),
                Ok(Err(e)) => (None, e.and_then(Action::failure)),
                Err(_) => {
                    self.failed(Error::new(Phase::Cache, Kind::Deadline)).await;
                    (None, None)
                }
            }
        };
        Report {
            requested,
            hits,
            problem,
            calls,
        }
    }

    pub(crate) async fn list(&self, choices: &[Choice], deadline: Instant) -> Vec<Action> {
        let started = Instant::now();
        let deadline = deadline.min(started + Duration::from_millis(750));
        let provider = self.account.provider();
        let mut hashes = vec![];
        let mut active = vec![];
        for choice in choices {
            match self.account.known(choice.hash).await {
                Known::Active(t) if active.len() < 2 => active.push(t),
                Known::Absent
                    if provider.supports_lookup()
                        && hashes.len() < MAX_BATCH
                        && !self.refused(choice.hash) =>
                {
                    hashes.push(choice.hash)
                }
                _ => {}
            }
        }
        let observe = async |transfer: Option<&Transfer>| {
            let transfer = transfer?;
            if Instant::now() >= deadline {
                return None;
            }
            let Ok(state) = timeout_at(deadline, Box::pin(self.inspect(transfer))).await else {
                self.failed(Error::new(Phase::Inspect, Kind::Deadline))
                    .await;
                return None;
            };
            Some((transfer.reference(), state))
        };
        let (report, first, second) = tokio::join!(
            self.probe(hashes, deadline),
            observe(active.first()),
            observe(active.get(1))
        );
        let states = [first, second];
        let blocked = self
            .cooldown(Phase::Submit)
            .await
            .and_then(Action::failure)
            .or(report.problem);
        let mut actions = Vec::with_capacity(choices.len());
        let (mut hits, mut misses, mut unknown, mut unsupported) = (0, 0, 0, 0);
        let mut retained = 0;
        // A submission may have started while the batch was in flight.
        for choice in choices {
            let action = match self.account.known(choice.hash).await {
                Known::Uncertain | Known::Running => Action::Omit,
                Known::Active(t) => {
                    retained += 1;
                    match states.iter().flatten().find(|(id, _)| *id == t.reference()) {
                        Some((_, Ok(state))) => self.playable_action(&t, state, choice).await,
                        Some((_, Err(action))) => *action,
                        None => Action::CheckStatus(t.reference()),
                    }
                }
                Known::Absent => {
                    let hint = if self.refused(choice.hash) {
                        Some(Hint::Miss)
                    } else if !provider.supports_lookup() {
                        Some(Hint::Unsupported)
                    } else {
                        report.hint(choice.hash)
                    };
                    match hint {
                        Some(Hint::Hit) => hits += 1,
                        Some(Hint::Miss) => misses += 1,
                        Some(Hint::Unsupported) => unsupported += 1,
                        None => unknown += 1,
                    }
                    blocked.unwrap_or_else(|| {
                        Action::new_release(provider.supports_cached_only(), hint)
                    })
                }
            };
            actions.push(action);
        }
        tracing::info!(
            event = "addon.availability",
            ?provider,
            candidates = choices.len(),
            lookup_calls = report.calls,
            hits,
            misses,
            unknown,
            unsupported,
            retained,
            ready = actions
                .iter()
                .filter(|a| matches!(a, Action::Ready(_)))
                .count(),
            pending = actions
                .iter()
                .filter(|a| matches!(a, Action::Pending(..)))
                .count(),
            elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            budget_exhausted = Instant::now() >= deadline
        );
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn only_explicit_download_choices_allow_an_unguarded_write(
            candidates in prop::collection::btree_set(0u8..80, 1..40).prop_map(Vec::from_iter).prop_shuffle(),
            cached in prop::collection::btree_set(0u8..80, 0..40),
            guarded in any::<bool>(),
        ) {
            let hash = |n| InfoHash::from([n;20]);
            let mut requested: Vec<_> = candidates.iter().take(MAX_BATCH).copied().map(hash).collect();
            let hits = requested.iter().copied().filter(|h|cached.iter().any(|n|hash(*n)==*h)).collect();
            requested.sort_unstable();
            let report = Report { requested, hits: Some(Arc::new(hits)), problem: None, calls: 1 };
            for (index,n) in candidates.iter().enumerate() {
                let hint = report.hint(hash(*n));
                let action = Action::new_release(guarded,hint);
                let strict = action.intent(SubmitPolicy::CachedOnly);
                let allow = action.intent(SubmitPolicy::AllowDownload);
                let guarded_submit = Some(Intent::Submit(SubmitPolicy::CachedOnly));
                prop_assert!(strict.is_none() || strict == guarded_submit);
                if guarded && hint != Some(Hint::Miss) {
                    prop_assert!(allow == guarded_submit && strict == allow);
                } else {
                    prop_assert!(strict.is_none() && allow == Some(Intent::Submit(SubmitPolicy::AllowDownload)));
                }
                if index >= MAX_BATCH {
                    prop_assert!(hint.is_none());
                    let expected = if guarded {Action::Unknown} else {Action::MayDownload};
                    prop_assert!(action == expected);
                } else if !cached.contains(n) {
                    prop_assert!(action == Action::Download);
                } else if guarded {
                    prop_assert!(action == Action::Cached);
                } else {
                    prop_assert!(action == Action::MayDownload);
                }
            }
            prop_assert!(Action::new_release(true,Some(Hint::Unsupported)) == Action::Unknown);
        }
    }
}
