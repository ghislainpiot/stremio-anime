//! Account-scoped torrent operations. The caller chooses every download and playback file.
#[cfg(feature = "fixtures")]
use std::net::SocketAddr;

mod http;
mod identity;
mod providers;

use reqwest::{ClientBuilder, Url, redirect::Policy, retry};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::{Arc, OnceLock, Weak},
    time::Duration,
};
use tokio::{
    sync::{Mutex, watch},
    time::{Instant, sleep, timeout_at},
};
use tracing::Instrument;

use http::{Call, Result};
pub use http::{Error, Kind, Phase};
pub use identity::{InfoHash, InvalidIdentity, Magnet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    TorBox,
    RealDebrid,
}

impl Provider {
    pub fn supports_lookup(self) -> bool {
        matches!(self, Self::TorBox)
    }

    pub fn supports_cached_only(self) -> bool {
        matches!(self, Self::TorBox)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitPolicy {
    CachedOnly,
    AllowDownload,
}

/// One live generation of an account transfer. This cannot authorize a file.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct TransferRef(u64);

pub enum Known {
    Absent,
    Running,
    Active(Transfer),
    Uncertain,
}

pub const MAX_BATCH: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cache {
    Hit,
    Miss,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pending {
    Metadata,
    Queued,
    Downloading,
    Processing,
    Paused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    Selected,
    Unselected,
    NotApplicable,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct FileId {
    scope: u64,
    number: u64,
    path: Arc<str>,
    bytes: Option<u64>,
}

#[derive(Clone)]
pub struct File {
    id: FileId,
    selection: Selection,
    access: Access,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Unavailable,
    Blocked,
    Linkable,
}

impl File {
    /// Build an offline fixture. Scope zero cannot select files on a real transfer.
    #[cfg(feature = "fixtures")]
    pub fn fixture(number: u64, path: &str, selection: Selection) -> Self {
        Self {
            id: FileId {
                scope: 0,
                number,
                path: path.into(),
                bytes: None,
            },
            selection,
            access: match selection {
                Selection::Unselected => Access::Unavailable,
                _ => Access::Linkable,
            },
        }
    }

    pub fn is_blocked(&self) -> bool {
        self.access == Access::Blocked
    }

    /// True only when this snapshot proves which provider link to request.
    pub fn can_link(&self) -> bool {
        self.access == Access::Linkable
    }

    pub fn id(&self) -> &FileId {
        &self.id
    }
    pub fn path(&self) -> &str {
        &self.id.path
    }
    pub fn bytes(&self) -> Option<u64> {
        self.id.bytes
    }
    pub fn selection(&self) -> Selection {
        self.selection
    }
}

pub enum State {
    Pending(Pending),
    NeedsSelection(Vec<File>),
    Available(Vec<File>),
}

impl State {
    fn label(&self) -> &'static str {
        match self {
            Self::Pending(_) => "pending",
            Self::NeedsSelection(_) => "needs_selection",
            Self::Available(_) => "available",
        }
    }
}

pub struct DownloadUrl(Url);

impl DownloadUrl {
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for DownloadUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DownloadUrl([redacted])")
    }
}

#[derive(Clone)]
pub struct Client {
    account: Arc<Account>,
    submissions: Arc<Mutex<HashMap<InfoHash, Submission>>>,
}

struct Account {
    provider: Provider,
    token: String,
    base: String,
    http: reqwest::Client,
    budget: Duration,
}

type Completion = Option<(Result<Transfer>, u32)>;

enum Submission {
    Running(watch::Receiver<Completion>),
    // A queued transfer or a completed write that no caller has claimed yet.
    Retained(Transfer),
    Active(Weak<Inner>),
    Uncertain(Error),
}

#[derive(Clone)]
pub struct Transfer(Arc<Inner>);

#[derive(Default)]
enum SelectionState {
    #[default]
    Unselected,
    Uncertain,
    Confirmed,
}

enum TransferId {
    Active(String),
    Queued { promoted: OnceLock<String> },
}

impl TransferId {
    fn active(&self) -> Option<&str> {
        match self {
            Self::Active(id) => Some(id),
            Self::Queued { promoted, .. } => promoted.get().map(String::as_str),
        }
    }
}

struct Inner {
    account: Arc<Account>,
    id: TransferId,
    hash: InfoHash,
    scope: u64,
    selection: Mutex<SelectionState>,
}

impl Account {
    fn call(&self, phase: Phase) -> Call {
        Call::new(self.provider, phase, self.budget)
    }
}

impl Client {
    /// Connect to a loopback test server with a synthetic credential.
    /// # Errors
    /// Reject non-loopback addresses or invalid HTTP configuration.
    #[cfg(feature = "fixtures")]
    pub fn fixture(provider: Provider, addr: SocketAddr) -> Result<Self> {
        if !addr.ip().is_loopback() {
            return Err(Error::new(Phase::Configure, Kind::Configuration));
        }
        let mut client = Self::with_builder(
            provider,
            "fixture".into(),
            // One poll is sufficient to exercise pending responses in fixture servers.
            Duration::from_secs(2),
            ClientBuilder::new().no_proxy(),
        )?;
        Arc::get_mut(&mut client.account)
            .ok_or(Error::new(Phase::Configure, Kind::Configuration))?
            .base = format!("http://{addr}");
        Ok(client)
    }
    /// Create one client per account. Clones share requests and transfer handles.
    ///
    /// # Errors
    /// Returns a configuration error for an invalid token, deadline or transport.
    pub fn new(provider: Provider, token: String, budget: Duration) -> Result<Self> {
        Self::with_builder(provider, token, budget, reqwest::Client::builder())
    }

    /// Configure the HTTP transport. The client disables redirects and automatic retries.
    ///
    /// # Errors
    /// Returns a configuration error for an invalid token, deadline or transport.
    pub fn with_builder(
        provider: Provider,
        token: String,
        budget: Duration,
        builder: ClientBuilder,
    ) -> Result<Self> {
        let base = match provider {
            Provider::RealDebrid => "https://api.real-debrid.com/rest/1.0",
            Provider::TorBox => "https://api.torbox.app/v1/api/torrents",
        };
        if token.trim().is_empty()
            || token.contains(char::is_control)
            || budget.is_zero()
            || Instant::now().checked_add(budget).is_none()
        {
            return Err(Error::new(Phase::Configure, Kind::Configuration));
        }
        let http = builder
            .redirect(Policy::none())
            .retry(retry::never())
            .build()
            .map_err(|_| Error::new(Phase::Configure, Kind::Configuration))?;
        Ok(Self {
            account: Arc::new(Account {
                provider,
                base: base.into(),
                http,
                token,
                budget,
            }),
            submissions: Arc::default(),
        })
    }

    pub fn provider(&self) -> Provider {
        self.account.provider
    }

    /// Check availability without creating a transfer.
    ///
    /// # Errors
    /// Returns provider or transport failures separately from a miss.
    pub async fn cache(&self, hash: InfoHash) -> Result<Cache> {
        if !self.provider().supports_lookup() {
            return Ok(Cache::Unsupported);
        }
        Ok(if self.cache_batch(&[hash]).await?.contains(&hash) {
            Cache::Hit
        } else {
            Cache::Miss
        })
    }

    /// Return all hits in one read. Only a successful response proves a miss.
    ///
    /// # Errors
    /// Reject unsupported lookups, empty or oversized batches and invalid replies.
    pub async fn cache_batch(&self, hashes: &[InfoHash]) -> Result<HashSet<InfoHash>> {
        let mut call = self.account.call(Phase::Cache);
        call.retries = 0;
        let result = self.account.cache(&mut call, hashes).await;
        let label = match &result {
            Ok(hits) if hits.is_empty() => "miss",
            Ok(hits) if hits.len() == hashes.len() => "hit",
            Ok(_) => "mixed",
            Err(_) => "failed",
        };
        call.finish(result, label)
    }

    /// Inspect the ledger without claiming a cancelled caller's result.
    pub async fn known(&self, hash: InfoHash) -> Known {
        match self.submissions.lock().await.get(&hash) {
            Some(Submission::Running(_)) => Known::Running,
            Some(Submission::Uncertain(_)) => Known::Uncertain,
            Some(Submission::Retained(t)) => Known::Active(t.clone()),
            Some(Submission::Active(w)) => w
                .upgrade()
                .map_or(Known::Absent, |t| Known::Active(Transfer(t))),
            None => Known::Absent,
        }
    }

    /// Claim only this generation. A missing handle never starts a new submission.
    pub async fn resume(&self, hash: InfoHash, expected: TransferRef) -> Option<Transfer> {
        let mut map = self.submissions.lock().await;
        let t = match map.get(&hash)? {
            Submission::Retained(t) => t.clone(),
            Submission::Active(w) => Transfer(w.upgrade()?),
            _ => return None,
        };
        if t.reference() != expected {
            return None;
        }
        if t.0.id.active().is_some() {
            map.insert(hash, Submission::Active(Arc::downgrade(&t.0)));
        }
        Some(t)
    }

    /// Share a submission while it runs or its handle is alive.
    /// An uncertain submission stays blocked on this client.
    ///
    /// # Errors
    /// Returns a provider error or an uncertain write outcome. Do not replay uncertain writes.
    pub async fn submit(&self, magnet: Magnet) -> Result<Transfer> {
        self.submit_with(magnet, SubmitPolicy::AllowDownload).await
    }

    /// Apply the policy to a new write only. All callers share the same hash ledger.
    ///
    /// # Errors
    /// A refused cached-only write never falls back to a download.
    pub async fn submit_with(&self, magnet: Magnet, policy: SubmitPolicy) -> Result<Transfer> {
        let mut call = self.account.call(Phase::Submit);
        let result = self.submit_once(magnet, policy, &mut call).await;
        let outcome = if result.as_ref().is_ok_and(|t| t.0.id.active().is_none()) {
            "queued"
        } else {
            "submitted"
        };
        call.finish(result, outcome)
    }

    async fn submit_once(
        &self,
        magnet: Magnet,
        policy: SubmitPolicy,
        call: &mut Call,
    ) -> Result<Transfer> {
        let hash = magnet.hash();
        let mut map = timeout_at(call.deadline, self.submissions.lock())
            .await
            .map_err(|_| Error::new(Phase::Submit, Kind::Deadline))?;
        let (mut rx, owner) = match map.get(&hash) {
            Some(Submission::Active(weak)) if let Some(inner) = weak.upgrade() => {
                call.submission = Some("reused");
                return Ok(Transfer(inner));
            }
            Some(Submission::Retained(t)) => {
                call.submission = Some("reused");
                let transfer = t.clone();
                if t.0.id.active().is_some() {
                    map.insert(hash, Submission::Active(Arc::downgrade(&transfer.0)));
                }
                return Ok(transfer);
            }
            Some(Submission::Uncertain(e)) => {
                call.submission = Some("blocked");
                return Err(*e);
            }
            Some(Submission::Running(rx)) => {
                call.submission = Some("joined");
                (rx.clone(), false)
            }
            _ => {
                // Prune expired handles only when the next insertion would grow the map.
                if map.len() == map.capacity() {
                    map.retain(
                        |_, entry| !matches!(entry, Submission::Active(w) if w.strong_count() == 0),
                    );
                }
                call.submission = Some("created");
                let (tx, rx) = watch::channel(None);
                map.insert(hash, Submission::Running(rx.clone()));
                tokio::spawn(
                    self.clone()
                        .submit_worker(magnet, policy, call.clone(), tx)
                        .in_current_span(),
                );
                (rx, true)
            }
        };
        drop(map);
        let uncertain = || Error {
            outcome_unknown: true,
            ..Error::new(Phase::Submit, Kind::Deadline)
        };
        let (result, attempts) = timeout_at(call.deadline, rx.wait_for(Option::is_some))
            .await
            .map_err(|_| uncertain())?
            .map_err(|_| Error::new(Phase::Submit, Kind::OutcomeUnknown))?
            .clone()
            .ok_or(Error::new(Phase::Submit, Kind::OutcomeUnknown))?;
        if owner {
            call.attempts = attempts;
        }
        let transfer = result?;
        // A cancelled waiter must leave the result available for the next caller.
        let mut map = timeout_at(call.deadline, self.submissions.lock())
            .await
            .map_err(|_| uncertain())?;
        if transfer.0.id.active().is_some() {
            map.insert(hash, Submission::Active(Arc::downgrade(&transfer.0)));
        }
        Ok(transfer)
    }

    async fn submit_worker(
        self,
        magnet: Magnet,
        policy: SubmitPolicy,
        mut call: Call,
        tx: watch::Sender<Completion>,
    ) {
        let hash = magnet.hash();
        let result = self
            .account
            .create(&mut call, &magnet, policy)
            .await
            .map(|id| Transfer::new(self.account.clone(), id, hash));
        let mut map = self.submissions.lock().await;
        match &result {
            Ok(t) => {
                map.insert(hash, Submission::Retained(t.clone()));
            }
            Err(e) if e.outcome_unknown => {
                map.insert(hash, Submission::Uncertain(*e));
            }
            Err(_) => {
                map.remove(&hash);
            }
        }
        tx.send_replace(Some((result, call.attempts)));
    }
}

impl Transfer {
    fn new(account: Arc<Account>, id: TransferId, hash: InfoHash) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(Arc::new(Inner {
            account,
            id,
            hash,
            scope: NEXT.fetch_add(1, Ordering::Relaxed),
            selection: Mutex::default(),
        }))
    }

    pub fn provider(&self) -> Provider {
        self.0.account.provider
    }

    pub fn reference(&self) -> TransferRef {
        TransferRef(self.0.scope)
    }

    /// A lost acknowledgement or a concurrent selection must be reconciled first.
    pub fn can_select(&self) -> bool {
        self.0
            .selection
            .try_lock()
            .is_ok_and(|s| matches!(*s, SelectionState::Unselected))
    }

    /// Check a known ID once. Do not scan the account to promote a queued transfer.
    ///
    /// # Errors
    /// Returns transport, protocol or terminal transfer errors without retrying.
    pub async fn inspect_once(&self) -> Result<State> {
        if self.0.id.active().is_none() {
            return Ok(State::Pending(Pending::Queued));
        }
        let mut call = self.0.account.call(Phase::Inspect);
        call.retries = 0;
        let result = self.0.snapshot(&mut call).await.map(|s| s.state());
        call.finish_state(result)
    }

    /// Read the current state without changing the download.
    ///
    /// # Errors
    /// Returns transport, protocol or terminal transfer errors.
    pub async fn inspect(&self) -> Result<State> {
        self.observe(false).await
    }

    /// Poll until files are available, input is required, or the client budget expires.
    ///
    /// Return the last pending phase when there is no time for another poll.
    ///
    /// # Errors
    /// An incomplete HTTP read is an inspection error.
    pub async fn wait(&self) -> Result<State> {
        self.observe(true).await
    }

    async fn observe(&self, wait: bool) -> Result<State> {
        let mut call = self.0.account.call(Phase::Inspect);
        let result = loop {
            match self.0.snapshot(&mut call).await {
                Ok(snapshot) => match snapshot.state() {
                    State::Pending(reason) => {
                        call.pending = Some(reason);
                        let interval = Duration::from_secs(2);
                        if !wait
                            || call.deadline.saturating_duration_since(Instant::now()) <= interval
                        {
                            break Ok(State::Pending(reason));
                        }
                        sleep(interval).await;
                        if Instant::now() >= call.deadline {
                            break Ok(State::Pending(reason));
                        }
                    }
                    state => break Ok(state),
                },
                Err(e) => break Err(e),
            }
        };
        call.finish_state(result)
    }

    /// Select exactly these files. Concurrent requests must agree on the complete set.
    ///
    /// # Errors
    /// Rejects unsupported, empty, duplicate, foreign, stale or conflicting selections.
    pub async fn select(&self, files: &[FileId]) -> Result<State> {
        let mut call = self.0.account.call(Phase::Select);
        let set: HashSet<_> = files.iter().cloned().collect();
        let result = if self.provider() != Provider::RealDebrid {
            Err(Error::new(Phase::Select, Kind::Unsupported))
        } else if set.is_empty()
            || set.len() != files.len()
            || set.iter().any(|id| id.scope != self.0.scope)
        {
            Err(Error::new(Phase::Select, Kind::InvalidSelection))
        } else {
            self.0.select(&mut call, set).await
        };
        call.finish_state(result)
    }

    /// Recheck the chosen file and request its URL without selecting files.
    ///
    /// # Errors
    /// Rejects unavailable, stale, foreign and ambiguous file references.
    pub async fn link(&self, file: &FileId) -> Result<DownloadUrl> {
        let mut call = self.0.account.call(Phase::Link);
        let result = if file.scope != self.0.scope {
            Err(Error::new(Phase::Link, Kind::InvalidSelection))
        } else {
            self.0.link(&mut call, file).await
        };
        call.finish(result, "ready")
    }
}

#[cfg(test)]
mod tests;
