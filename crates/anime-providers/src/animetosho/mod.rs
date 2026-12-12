//! Explicit feed pagination, torrent inspection and an optional on-disk archive.
mod archive;
mod files;
mod parse;
use crate::{
    Error, Read, Request, Result,
    cache::{Kind, Refreshes, Resource},
    http::{Transport, root},
    id, operation,
};
use debrid::{InfoHash, Magnet};
pub use files::{ReportedFile, Scope, Subtitle, Verified};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, num::NonZeroU64, sync::Arc, time::Duration};
use tokio::time::Instant;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize, Ord, PartialOrd)]
pub struct Aid(pub NonZeroU64);
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct Eid(pub NonZeroU64);
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Ord, PartialOrd)]
pub struct ReleaseId(pub NonZeroU64);

#[derive(Clone, Serialize, Deserialize)]
pub struct Series {
    pub aid: Aid,
    pub title: String,
    pub aliases: Vec<String>,
    pub poster: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Query {
    aid: Aid,
    eid: Option<Eid>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Cursor {
    query: Query,
    generation: u64,
    page: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    First(Query),
    Next(Cursor),
}
pub struct Page {
    pub rows: Vec<Arc<Release>>,
    pub next: Option<Cursor>,
    pub rejected: usize,
    generation: u64,
}
pub struct Release {
    pub id: ReleaseId,
    pub aid: Option<Aid>,
    pub eid: Option<Eid>,
    pub title: String,
    pub magnet: Magnet,
    pub files: Option<u32>,
    pub bytes: Option<u64>,
    pub seeders: Option<u32>,
    pub seadex: bool,
}
pub struct Detail {
    pub release: Release,
    pub reported: Vec<ReportedFile>,
    pub batch: bool,
    metadata: Option<Url>,
    fetched: Instant,
}
#[derive(Clone)]
pub struct Client(Arc<Inner>);

struct Inner {
    site: Url,
    feed: Url,
    storage: Url,
    http: Arc<Transport>,
    series: Arc<Resource<Aid, Series>>,
    pages: Arc<Resource<Key, Page>>,
    details: Arc<Resource<ReleaseId, Detail>>,
    verified: Arc<Resource<InfoHash, Verified>>,
    jobs: Refreshes,
    archive: archive::Archive,
}
impl Client {
    /// # Errors
    /// Fails if the HTTP pool cannot be built.
    pub fn new() -> Result<Self> {
        let url = |v: &str| v.parse().map_err(|_| Error::InvalidInput);
        Self::with_origins(
            url("https://animetosho.net/")?,
            url("https://feed.animetosho.net/")?,
            url("https://storage.animetosho.net/")?,
            Duration::from_secs(1),
        )
    }
    /// Use one shared start interval across all three origins.
    /// # Errors
    /// Rejects invalid origins or HTTP configuration.
    pub fn with_origins(site: Url, feed: Url, storage: Url, interval: Duration) -> Result<Self> {
        Ok(Self(Arc::new(Inner {
            site: root(site)?,
            feed: root(feed)?,
            storage: root(storage)?,
            http: Transport::new(1, interval)?,
            series: Resource::new(Kind::Series, 4, 21600, 86400),
            pages: Resource::new(Kind::Page, 12, 120, 600),
            details: Resource::new(Kind::Detail, 8, 3600, 3600),
            verified: Resource::new(Kind::Verified, 8, 86400, 86400),
            jobs: Refreshes::default(),
            archive: archive::Archive::default(),
        })))
    }
    /// Cancel scheduled refreshes across all clones.
    pub async fn stop(&self) {
        self.0.jobs.stop().await
    }

    /// # Errors
    /// Returns missing, transport or parse errors if the archive cannot serve the ID.
    pub async fn series(&self, aid: Aid, req: Request) -> Result<Read<Series>> {
        operation(
            "animetosho",
            "series",
            req,
            async {
                if let Some(read) = self.0.archive.get(aid, req.policy) {
                    return Ok(read);
                }
                let http = self.0.http.clone();
                let mut url = self.0.site.clone();
                url.set_path(&format!("series/{}", aid.0));
                self.0
                    .series
                    .read(
                        aid,
                        req.policy,
                        &self.0.jobs,
                        async move {
                            http.get(url, move |body, url| parse::series(body, url, aid))
                                .await
                        },
                        |_| false,
                    )
                    .await
            },
            |_| (1, 0),
        )
        .await
    }
    /// Read one page. Missing episode evidence remains explicit on each row.
    /// # Errors
    /// Fails on transport, deadline or invalid feed data.
    pub async fn releases(&self, aid: Aid, eid: Option<Eid>, req: Request) -> Result<Read<Page>> {
        self.page(Key::First(Query { aid, eid }), req).await
    }
    /// # Errors
    /// Also fails if page one expired, was replaced or belongs to another client.
    pub async fn next(&self, cursor: Cursor, req: Request) -> Result<Read<Page>> {
        self.page(Key::Next(cursor), req).await
    }
    async fn page(&self, key: Key, req: Request) -> Result<Read<Page>> {
        operation(
            "animetosho",
            "page",
            req,
            async {
                let (query, page) = match key {
                    Key::First(q) => (q, 1),
                    Key::Next(c) => {
                        self.check_cursor(c, req).await?;
                        (c.query, c.page)
                    }
                };
                let mut url = self.0.feed.clone();
                let http = self.0.http.clone();
                let mut result = self
                    .0
                    .pages
                    .read(
                        key,
                        req.policy,
                        &self.0.jobs,
                        async move {
                            url.set_path("json");
                            url.query_pairs_mut()
                                .append_pair("aids", &query.aid.0.to_string())
                                .append_pair("page", &page.to_string());
                            if let Some(eid) = query.eid {
                                url.query_pairs_mut().append_pair("eid", &eid.0.to_string());
                            }
                            let generation = match key {
                                Key::First(_) => id(),
                                Key::Next(c) => c.generation,
                            };
                            http.get(url, move |body, _| {
                                parse::page(body, query, page, generation)
                            })
                            .await
                        },
                        |v| v.rows.is_empty(),
                    )
                    .await?;
                if let Key::Next(c) = key {
                    let first = self.check_cursor(c, req).await?;
                    result.age = result.age.max(first.age);
                    if first.freshness == crate::Freshness::Stale {
                        result.freshness = first.freshness;
                    }
                }
                Ok(result)
            },
            |v| (v.rows.len(), v.rejected),
        )
        .await
    }
    async fn check_cursor(&self, c: Cursor, req: Request) -> Result<Read<Page>> {
        let first = self
            .0
            .pages
            .peek(&Key::First(c.query))
            .await
            .ok_or(Error::ExpiredCursor)?;
        if first.value.generation != c.generation
            || (req.policy == crate::Policy::RequireFresh
                && first.freshness == crate::Freshness::Stale)
        {
            return Err(Error::ExpiredCursor);
        }
        Ok(first)
    }

    /// Fetch detail for a feed row and check its identity on every read.
    /// # Errors
    /// Rejects deleted releases, changed hashes and inconsistent IDs.
    pub async fn detail(&self, row: &Release, req: Request) -> Result<Read<Detail>> {
        operation(
            "animetosho",
            "detail",
            req,
            async {
                let mut url = self.0.feed.clone();
                url.set_path("json");
                let id = row.id;
                url.set_query(Some(&format!("show=torrent&id={}", id.0)));
                let http = self.0.http.clone();
                let result = self
                    .0
                    .details
                    .read(
                        id,
                        req.policy,
                        &self.0.jobs,
                        async move { http.get(url, move |body, _| parse::detail(body, id)).await },
                        |_| false,
                    )
                    .await?;
                let found = &result.value.release;
                if found.magnet.hash() != row.magnet.hash()
                    || conflicts(row.aid, found.aid)
                    || conflicts(row.eid, found.eid)
                {
                    return Err(Error::Conflict);
                }
                Ok(result)
            },
            |v| (v.reported.len(), 0),
        )
        .await
    }
    /// Fetch and verify torrent metadata, independently of reported files.
    /// # Errors
    /// Rejects expired detail, unsafe metadata origins and hash or path mismatches.
    pub async fn verified_files(&self, detail: &Detail, req: Request) -> Result<Read<Verified>> {
        operation(
            "animetosho",
            "verified",
            req,
            async {
                if detail.fetched.elapsed() >= Duration::from_secs(3600) {
                    return Err(Error::Unverified);
                }
                let hash = detail.release.magnet.hash();
                let url = detail.metadata.clone();
                let http = self.0.http.clone();
                let origins = [self.0.storage.origin(), self.0.feed.origin()];
                self.0
                    .verified
                    .read(
                        hash,
                        req.policy,
                        &self.0.jobs,
                        async move {
                            let url = url.ok_or(Error::Unverified)?;
                            if !origins.contains(&url.origin()) {
                                return Err(Error::Origin);
                            }
                            let (verified, bytes) = http
                                .fetch(url, true, move |body, _| files::verify(body, hash))
                                .await?;
                            // The root directory is repeated in every expanded path.
                            let expanded = verified
                                .paths()
                                .iter()
                                .map(|p| p.capacity() + size_of::<String>())
                                .sum();
                            Ok((verified, bytes.max(expanded)))
                        },
                        |_| false,
                    )
                    .await
            },
            |v| (v.paths().len(), 0),
        )
        .await
    }
}

fn conflicts<T: Eq>(a: Option<T>, b: Option<T>) -> bool {
    a.zip(b).is_some_and(|(a, b)| a != b)
}

/// Progress belongs to one caller. Pages and their rows remain shared.
pub struct Scan {
    pub freshness: crate::Freshness,
    pub age: Duration,
    pub rows: Vec<Arc<Release>>,
    pub rejected: usize,
    pub stop: Stop,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    End,
    RepeatedPage,
    Limit,
    Failed(Error),
}
impl Client {
    /// Explicitly walk at most ten pages. Inspect the stop reason before treating
    /// an empty result as evidence of absence.
    pub async fn scan(&self, aid: Aid, eid: Option<Eid>, req: Request) -> Scan {
        let mut result = Scan {
            freshness: crate::Freshness::Fresh,
            age: Duration::ZERO,
            rows: vec![],
            rejected: 0,
            stop: Stop::Limit,
        };
        let mut seen = HashSet::new();
        let mut pages = HashSet::new();
        let mut next = None;
        for _ in 0..10 {
            let read = match next {
                None => self.releases(aid, eid, req).await,
                Some(c) => self.next(c, req).await,
            };
            let page = match read {
                Ok(p) => {
                    if p.freshness == crate::Freshness::Stale {
                        result.freshness = p.freshness;
                    }
                    result.age = result.age.max(p.age);
                    p.value
                }
                Err(e) => {
                    result.stop = Stop::Failed(e);
                    break;
                }
            };
            let mut ids: Vec<_> = page.rows.iter().map(|r| r.id).collect();
            ids.sort_unstable();
            ids.dedup();
            if !pages.insert(ids) {
                result.stop = Stop::RepeatedPage;
                break;
            }
            result.rejected += page.rejected;
            result
                .rows
                .extend(page.rows.iter().filter(|r| seen.insert(r.id)).cloned());
            next = page.next;
            if next.is_none() {
                result.stop = Stop::End;
                break;
            }
        }
        result
    }
}
