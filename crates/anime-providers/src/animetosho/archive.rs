use super::{Aid, Client, Error, Read, Result, Series, parse};
use crate::{Freshness, Policy};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{Read as _, Write},
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;
use tokio::{sync::Mutex, task::yield_now, time::Instant};
use tokio::{task::spawn_blocking, time::timeout};

const DAY: u64 = 86400;
const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_ROWS: usize = 100_000;
#[derive(Default)]
pub(super) struct Archive {
    current: RwLock<Option<Arc<Snapshot>>>,
    updating: Mutex<()>,
}
#[derive(Serialize, Deserialize)]
struct Snapshot {
    version: u8,
    site: String,
    timestamp: u64,
    rows: Vec<Record>,
}
#[derive(Serialize, Deserialize, Clone)]
struct Record {
    series: Arc<Series>,
    seen: u64,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Archive {
    fn snapshot(&self) -> Option<Arc<Snapshot>> {
        self.current.read().expect("archive").clone()
    }
    pub(super) fn get(&self, aid: Aid, policy: Policy) -> Option<Read<Series>> {
        let snapshot = self.snapshot()?;
        let index = snapshot
            .rows
            .binary_search_by_key(&aid, |r| r.series.aid)
            .ok()?;
        let row = &snapshot.rows[index];
        let age = now().checked_sub(row.seen)?;
        if age >= 7 * DAY || age >= DAY && policy == Policy::RequireFresh {
            return None;
        }
        Some(Read {
            value: Arc::clone(&row.series),
            age: Duration::from_secs(age),
            freshness: if age >= DAY {
                Freshness::Stale
            } else {
                Freshness::Fresh
            },
        })
    }
}
impl Client {
    /// Restore a complete archive without contacting either origin.
    /// # Errors
    /// Rejects unreadable, expired or incompatible snapshots.
    pub async fn load_archive(&self, path: &Path) -> Result<usize> {
        let _guard = self.0.archive.updating.lock().await;
        let path = path.to_owned();
        let site = self.0.site.to_string();
        let snapshot = spawn_blocking(move || load(&path, &site))
            .await
            .map_err(|_| Error::Storage)??;
        let len = snapshot.rows.len();
        tracing::info!(
            event = "anime_provider.archive_loaded",
            rows = len,
            age_seconds = now().saturating_sub(snapshot.timestamp)
        );
        *self.0.archive.current.write().map_err(|_| Error::Storage)? = Some(Arc::new(snapshot));
        Ok(len)
    }

    /// Run a full crawl explicitly. A disk failure leaves the new memory view usable.
    /// # Errors
    /// Returns Busy on concurrent refresh, or the crawl, deadline or disk error.
    pub async fn refresh_archive(&self, path: &Path) -> Result<usize> {
        let _guard = self
            .0
            .archive
            .updating
            .try_lock()
            .map_err(|_| Error::Busy)?;
        let start = Instant::now();
        let mut pages = 0;
        let result = async {
            let snapshot = timeout(Duration::from_secs(3600), self.crawl(&mut pages))
                .await
                .map_err(|_| Error::Deadline)??;
            let count = snapshot.rows.len();
            tracing::debug!(
                event = "anime_provider.archive_built",
                rows = count,
                retained = snapshot
                    .rows
                    .iter()
                    .filter(|r| r.seen < snapshot.timestamp)
                    .count()
            );
            let snapshot = Arc::new(snapshot);
            let disk = snapshot.clone();
            let path = path.to_owned();
            let write = spawn_blocking(move || stage(&path, &disk))
                .await
                .map_err(|_| Error::Storage)?;
            *self.0.archive.current.write().map_err(|_| Error::Storage)? = Some(snapshot);
            let (tmp, path) = write?;
            tmp.persist(path).map_err(|_| Error::Storage)?;
            Ok(count)
        }
        .await;
        tracing::info!(
            event = "anime_provider.archive",
            pages,
            ?result,
            elapsed_ms = crate::ms(start.elapsed())
        );
        result
    }

    async fn crawl(&self, pages: &mut usize) -> Result<Snapshot> {
        let mut page = 1;
        let mut rows = BTreeMap::new();
        let mut seen = HashSet::new();
        let mut bytes = 0;
        let timestamp = now();
        loop {
            *pages += 1;
            if *pages > 2000 {
                return Err(Error::TooLarge);
            }
            let mut url = self.0.site.clone();
            url.set_path("/animes");
            url.set_query(Some(&format!("page={page}")));
            let (result, size) = self
                .0
                .http
                .get(url, move |body, url| parse::archive_page(body, url, page))
                .await?;
            bytes += size;
            if bytes > MAX_BYTES {
                return Err(Error::TooLarge);
            }
            let mut ids: Vec<_> = result.series.iter().map(|s| s.aid).collect();
            ids.sort_unstable();
            ids.dedup();
            if ids.is_empty() || !seen.insert(ids) {
                return Err(Error::InvalidResponse);
            }
            for series in result.series {
                rows.insert(
                    series.aid,
                    Record {
                        series: Arc::new(series),
                        seen: timestamp,
                    },
                );
            }
            if rows.len() > MAX_ROWS {
                return Err(Error::TooLarge);
            }
            let Some(next) = result.next_page else { break };
            page = next;
            yield_now().await;
        }
        if let Some(previous) = self.0.archive.snapshot() {
            for row in &previous.rows {
                if timestamp.saturating_sub(row.seen) < 7 * DAY {
                    rows.entry(row.series.aid).or_insert_with(|| row.clone());
                }
            }
        }
        if rows.len() > MAX_ROWS {
            return Err(Error::TooLarge);
        }
        Ok(Snapshot {
            version: 1,
            site: self.0.site.to_string(),
            timestamp,
            rows: rows.into_values().collect(),
        })
    }
}

fn load(path: &Path, site: &str) -> Result<Snapshot> {
    let mut bytes = vec![];
    File::open(path)
        .map_err(|_| Error::Storage)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Storage)?;
    if bytes.len() > MAX_BYTES {
        return Err(Error::TooLarge);
    }
    let snapshot: Snapshot = serde_json::from_slice(&bytes).map_err(|_| Error::InvalidResponse)?;
    let time = now();
    if snapshot.version != 1
        || snapshot.site != site
        || snapshot.timestamp > time
        || time - snapshot.timestamp >= 7 * DAY
        || snapshot.rows.is_empty()
        || snapshot.rows.len() > MAX_ROWS
        || !snapshot
            .rows
            .is_sorted_by(|a, b| a.series.aid < b.series.aid)
        || snapshot
            .rows
            .iter()
            .any(|r| r.seen > snapshot.timestamp || r.series.title.trim().is_empty())
    {
        return Err(Error::InvalidResponse);
    }
    Ok(snapshot)
}
fn stage(path: &Path, snapshot: &Snapshot) -> Result<(NamedTempFile, PathBuf)> {
    let bytes = serde_json::to_vec(snapshot).map_err(|_| Error::Storage)?;
    if bytes.len() > MAX_BYTES {
        return Err(Error::TooLarge);
    }
    let mut file = NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))
        .map_err(|_| Error::Storage)?;
    file.write_all(&bytes)
        .and_then(|()| file.as_file().sync_all())
        .map_err(|_| Error::Storage)?;
    Ok((file, path.to_owned()))
}
