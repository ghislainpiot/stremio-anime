use std::result;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime},
};

use reqwest::{RequestBuilder, header::RETRY_AFTER};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::time::{Instant, sleep, timeout_at};
use tracing::{Instrument, Span, field};

use crate::{Provider, State};

const MAX_BODY: usize = 8 * 1024 * 1024;
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Phase {
    Configure,
    Cache,
    Submit,
    Inspect,
    Select,
    Link,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    NotCached,
    Configuration,
    Authentication,
    AccessDenied,
    PlanRestricted,
    ActiveLimit,
    BlockedFile,
    RateLimited,
    Transport,
    Deadline,
    Provider,
    Malformed,
    TooLarge,
    UnknownState,
    TransferFailed,
    InvalidSelection,
    Conflict,
    Unsupported,
    NotReady,
    UnverifiedMapping,
    OutcomeUnknown,
}

#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error("{phase:?} failed ({kind:?})")]
pub struct Error {
    pub phase: Phase,
    pub kind: Kind,
    pub http_status: Option<u16>,
    pub api_code: Option<&'static str>,
    pub retry_after: Option<Duration>,
    pub outcome_unknown: bool,
}

impl Error {
    pub fn new(phase: Phase, kind: Kind) -> Self {
        Self {
            phase,
            kind,
            http_status: None,
            api_code: None,
            retry_after: None,
            outcome_unknown: kind == Kind::OutcomeUnknown,
        }
    }
}

pub(crate) type Result<T> = result::Result<T, Error>;

#[derive(Clone)]
pub(crate) struct Call {
    id: u64,
    span: Span,
    provider: Provider,
    operation: Phase,
    start: Instant,
    pub deadline: Instant,
    pub attempts: u32,
    pub retries: u8,
    pub submission: Option<&'static str>,
    pub polls: u32,
    pub pending: Option<crate::Pending>,
}

impl Call {
    pub(crate) fn finish_state(mut self, result: Result<State>) -> Result<State> {
        if let Ok(state) = &result {
            self.pending = match state {
                State::Pending(reason) => Some(*reason),
                _ => None,
            };
        }
        let label = result.as_ref().map_or("failed", State::label);
        self.finish(result, label)
    }

    pub(crate) fn finish<T>(&self, result: Result<T>, outcome: &str) -> Result<T> {
        let elapsed_ms = millis(self.start.elapsed());
        match &result {
            Err(e) if e.kind != Kind::Deadline || e.outcome_unknown => tracing::warn!(
                parent: &self.span,
                event = "debrid.operation",
                request_id = self.id,
                provider = ?self.provider,
                operation = ?self.operation,
                submission = self.submission,
                phase = ?e.phase,
                kind = ?e.kind,
                outcome = "failed",
                http_status = e.http_status,
                api_code = e.api_code,
                retry_after_ms = e.retry_after.map(millis),
                outcome_unknown = e.outcome_unknown,
                elapsed_ms,
                attempts = self.attempts,
                polls = self.polls,
                pending = self.pending.map(field::debug),
            ),
            _ => tracing::info!(
                parent: &self.span,
                event = "debrid.operation",
                request_id = self.id,
                provider = ?self.provider,
                operation = ?self.operation,
                submission = self.submission,
                phase = result.as_ref().err().map(|e| field::debug(e.phase)),
                outcome = if result.is_err() { "deadline" } else { outcome },
                elapsed_ms,
                attempts = self.attempts,
                polls = self.polls,
                pending = self.pending.map(field::debug),
            ),
        }
        result
    }

    pub(crate) fn new(provider: Provider, operation: Phase, budget: Duration) -> Self {
        let start = Instant::now();
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        Self {
            id,
            span: tracing::debug_span!("debrid", request_id = id, ?provider, ?operation)
                .or_current(),
            provider,
            operation,
            start,
            deadline: start.checked_add(budget).unwrap_or(start),
            attempts: 0,
            retries: 2,
            submission: None,
            polls: 0,
            pending: None,
        }
    }

    pub(crate) async fn send<T: DeserializeOwned>(
        &mut self,
        phase: Phase,
        request: RequestBuilder,
    ) -> Result<T> {
        let read = matches!(phase, Phase::Cache | Phase::Inspect);
        let mut remaining = self.retries;
        let mut original = Some(request);
        loop {
            if Instant::now() >= self.deadline {
                return Err(Error::new(phase, Kind::Deadline));
            }
            self.attempts += 1;
            let request = original.take().ok_or(Error::new(phase, Kind::Malformed))?;
            if read && remaining > 0 {
                original = request.try_clone();
            }
            let started = Instant::now();
            let exchange = exchange(self.provider, phase, request).instrument(self.span.clone());
            let attempt = timeout_at(self.deadline, exchange).await;
            let mut result = attempt.unwrap_or_else(|_| Err(Error::new(phase, Kind::Deadline)));
            let failure = result.as_ref().err();
            tracing::debug!(
                parent: &self.span,
                event = "debrid.attempt",
                request_id = self.id,
                provider = ?self.provider,
                phase = ?phase,
                attempt = self.attempts,
                elapsed_ms = millis(started.elapsed()),
                success = result.is_ok(),
                kind = failure.map(|e| field::debug(e.kind)),
                http_status = failure.and_then(|e| e.http_status),
                api_code = failure.and_then(|e| e.api_code),
            );
            let Err(e) = &mut result else { return result };
            if !read {
                e.outcome_unknown = matches!(
                    e.kind,
                    Kind::Transport | Kind::Malformed | Kind::Deadline | Kind::TooLarge
                ) || matches!(e.http_status, Some(500..=599));
                return result;
            }
            if remaining == 0
                || !(matches!(e.kind, Kind::Transport | Kind::RateLimited)
                    || matches!(e.http_status, Some(502..=504)))
            {
                return result;
            }
            let backoff = Duration::from_millis((100 << (2 - remaining)) + self.id % 97);
            let delay = backoff.max(e.retry_after.unwrap_or_default());
            if delay >= self.deadline.saturating_duration_since(Instant::now()) {
                return result;
            }
            tracing::debug!(
                parent: &self.span,
                event = "debrid.retry",
                request_id = self.id,
                phase = ?phase,
                delay_ms = millis(delay),
            );
            sleep(delay).await;
            remaining -= 1;
        }
    }
}

async fn exchange<T: DeserializeOwned>(
    provider: Provider,
    phase: Phase,
    request: RequestBuilder,
) -> Result<T> {
    let mut error = Error::new(phase, Kind::Transport);
    let mut response = request.send().await.map_err(|_| error)?;
    let status = response.status();
    error.http_status = Some(status.as_u16());
    error.retry_after = response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| {
            s.parse().ok().map(Duration::from_secs).or_else(|| {
                httpdate::parse_http_date(s)
                    .ok()
                    .map(|t| t.duration_since(SystemTime::now()).unwrap_or_default())
            })
        });
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| error)? {
        if chunk.len() > MAX_BODY - bytes.len() {
            return Err(Error {
                kind: Kind::TooLarge,
                ..error
            });
        }
        bytes.extend_from_slice(&chunk);
    }
    let body = serde_json::from_slice::<Value>(&bytes).ok();
    let failed = body
        .as_ref()
        .is_some_and(|v| v["success"] == false || v["error_code"].is_number());
    if !status.is_success() || failed {
        let body = body.unwrap_or_default();
        error.api_code = match (body["error_code"].as_i64(), body["error"].as_str()) {
            (Some(8), _) => Some("bad_token"),
            (Some(34), _) => Some("too_many_requests"),
            (_, Some("BAD_TOKEN")) => Some("BAD_TOKEN"),
            (_, Some("AUTH_ERROR")) => Some("AUTH_ERROR"),
            (_, Some("RATE_LIMITED")) => Some("RATE_LIMITED"),
            (_, Some("RATE_LIMIT_EXCEEDED")) => Some("RATE_LIMIT_EXCEEDED"),
            (_, Some("PLAN_RESTRICTED_FEATURE")) => Some("PLAN_RESTRICTED_FEATURE"),
            (_, Some("ACTIVE_LIMIT")) => Some("ACTIVE_LIMIT"),
            (_, Some("DOWNLOAD_NOT_CACHED")) => Some("DOWNLOAD_NOT_CACHED"),
            (_, Some("DOWNLOAD_NOT_FOUND")) => Some("DOWNLOAD_NOT_FOUND"),
            _ => None,
        };
        error.kind = match error.api_code {
            Some("bad_token" | "BAD_TOKEN" | "AUTH_ERROR") => Kind::Authentication,
            Some("too_many_requests" | "RATE_LIMITED" | "RATE_LIMIT_EXCEEDED") => Kind::RateLimited,
            Some("PLAN_RESTRICTED_FEATURE") => Kind::PlanRestricted,
            Some("ACTIVE_LIMIT") => Kind::ActiveLimit,
            _ => match status.as_u16() {
                401 => Kind::Authentication,
                403 => Kind::AccessDenied,
                429 => Kind::RateLimited,
                _ => Kind::Provider,
            },
        };
        return Err(error);
    }
    error.kind = Kind::Malformed;
    let data = match provider {
        Provider::RealDebrid if phase == Phase::Select && matches!(status.as_u16(), 202 | 204) => {
            Value::Null
        }
        Provider::RealDebrid if phase == Phase::Select => return Err(error),
        Provider::RealDebrid => body.ok_or(error)?,
        Provider::TorBox => {
            let mut body = body.ok_or(error)?;
            if body["success"] != true
                || body["data"].is_null()
                || (phase == Phase::Cache && (status.as_u16() != 200 || !body["error"].is_null()))
            {
                return Err(error);
            }
            body["data"].take()
        }
    };
    serde_json::from_value(data).map_err(|_| error)
}
fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}
