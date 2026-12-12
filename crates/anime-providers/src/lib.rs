//! Read-only anime catalogs. Clone clients to share caches and connection pools.
use std::{cell::Cell, result};
pub mod animetosho;
mod cache;
mod http;
pub mod subsplease;

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::time::{Instant, timeout_at};
use tracing::Instrument;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("invalid identifier or endpoint")]
    InvalidInput,
    #[error("resource missing or deleted")]
    Missing,
    #[error("request deadline exceeded")]
    Deadline,
    #[error("provider queue full")]
    Busy,
    #[error("provider requested a delay of {0:?}")]
    RateLimited(Duration),
    #[error("transport failure")]
    Transport,
    #[error("unexpected HTTP status {0}")]
    Status(u16),
    #[error("resource exceeds limits")]
    TooLarge,
    #[error("invalid provider response")]
    InvalidResponse,
    #[error("conflicting release identity")]
    Conflict,
    #[error("metadata could not be verified")]
    Unverified,
    #[error("untrusted redirect or metadata origin")]
    Origin,
    #[error("restart the scan from page one")]
    ExpiredCursor,
    #[error("archive I/O failure")]
    Storage,
}
pub type Result<T> = result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    AllowStale,
    RequireFresh,
}
#[derive(Clone, Copy)]
pub struct Request {
    pub deadline: Instant,
    pub policy: Policy,
}
impl Request {
    pub fn new(budget: Duration) -> Self {
        Self {
            deadline: Instant::now() + budget,
            policy: Policy::AllowStale,
        }
    }
    #[must_use]
    pub fn fresh(self) -> Self {
        Self {
            policy: Policy::RequireFresh,
            ..self
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    Fresh,
    Stale,
}
pub struct Read<T> {
    pub value: Arc<T>,
    pub age: Duration,
    pub freshness: Freshness,
}

fn id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Default, Clone, Copy)]
struct Activity {
    hits: u32,
    stale: u32,
    loads: u32,
    refreshes: u32,
}

// The scope follows the caller future. Background refreshes get their own
// fetch spans and cannot change a completed request's counters.
tokio::task_local! {static ACTIVITY: Cell<Activity>;}
fn record(change: impl FnOnce(&mut Activity)) {
    let _ = ACTIVITY.try_with(|cell| {
        let mut activity = cell.get();
        change(&mut activity);
        cell.set(activity);
    });
}

struct Operation {
    provider: &'static str,
    operation: &'static str,
    request_id: u64,
    start: Instant,
    done: bool,
}
impl Drop for Operation {
    fn drop(&mut self) {
        if !self.done {
            tracing::debug!(
                event = "anime_provider.operation",
                provider = self.provider,
                operation = self.operation,
                request_id = self.request_id,
                outcome = "cancelled",
                elapsed_ms = ms(self.start.elapsed())
            );
        }
    }
}
async fn operation<T>(
    provider: &'static str,
    operation: &'static str,
    request: Request,
    work: impl Future<Output = Result<Read<T>>>,
    counts: impl FnOnce(&T) -> (usize, usize),
) -> Result<Read<T>> {
    let request_id = id();
    let mut guard = Operation {
        provider,
        operation,
        request_id,
        start: Instant::now(),
        done: false,
    };
    let span = tracing::info_span!("provider", provider, operation, request_id);
    let (result, activity) = ACTIVITY
        .scope(Cell::default(), async {
            let result = if Instant::now() >= request.deadline {
                Err(Error::Deadline)
            } else {
                timeout_at(request.deadline, work.instrument(span))
                    .await
                    .unwrap_or(Err(Error::Deadline))
            };
            (result, ACTIVITY.with(Cell::get))
        })
        .await;
    let (outcome, item_count, rejected_count, age_ms) = match &result {
        Ok(read) => {
            let (count, rejected) = counts(&read.value);
            let outcome = if read.freshness == Freshness::Stale {
                "stale"
            } else if rejected > 0 {
                "partial"
            } else {
                "ok"
            };
            (outcome, count, rejected, ms(read.age))
        }
        Err(_) => ("error", 0, 0, 0),
    };
    tracing::info!(
        event = "anime_provider.operation",
        provider, operation, request_id, outcome, item_count, rejected_count, age_ms,
        hits = activity.hits,
        stale_reads = activity.stale,
        loads = activity.loads,
        refreshes = activity.refreshes,
        error = ?result.as_ref().err(),
        elapsed_ms = ms(guard.start.elapsed())
    );
    guard.done = true;
    result
}

fn ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
