//! SubsPlease lists episodes and batches together, keyed by a numeric show ID.
use crate::{
    Error, Freshness, Read, Request, Result,
    cache::{Kind, Refreshes, Resource},
    http::{Transport, root},
    operation,
};
use debrid::Magnet;
use reqwest::Url;
use scraper::{Html, Selector};
use serde_json::Value;
use std::{collections::BTreeMap, num::NonZeroU64, str::FromStr, sync::Arc, time::Duration};

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Slug(Arc<str>);
impl Slug {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl FromStr for Slug {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        if s.is_empty()
            || s.len() > 255
            || matches!(s, "." | "..")
            || s.contains(['/', '\\', '?', '#', '%'])
            || s.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(Error::InvalidInput);
        }
        Ok(Self(s.into()))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Sid(pub NonZeroU64);
pub struct Series {
    pub slug: Slug,
    pub aliases: Vec<String>,
}
pub struct Show {
    pub sid: Sid,
    pub artwork: Option<Url>,
}
pub struct Inventory {
    pub releases: Vec<Release>,
    pub batches: Option<Vec<Batch>>,
    pub rejected: usize,
}
pub struct Release {
    pub label: String,
    pub title: String,
    pub downloads: Vec<Download>,
}
pub struct Batch {
    pub label: Option<String>,
    pub title: String,
    pub downloads: Vec<Download>,
}
pub struct Download {
    pub resolution: String,
    pub magnet: Magnet,
}

#[derive(Clone)]
pub struct Client(Arc<Inner>);

struct Inner {
    base: Url,
    http: Arc<Transport>,
    listing: Arc<Resource<(), Vec<Series>>>,
    shows: Arc<Resource<Slug, Show>>,
    inventories: Arc<Resource<Sid, Inventory>>,
    jobs: Refreshes,
}
impl Client {
    /// # Errors
    /// Returns a transport error if the HTTP pool cannot be built.
    pub fn new() -> Result<Self> {
        Self::with_origin(
            "https://subsplease.org/"
                .parse()
                .map_err(|_| Error::InvalidInput)?,
        )
    }
    /// # Errors
    /// Rejects invalid origins and HTTP configuration.
    pub fn with_origin(base: Url) -> Result<Self> {
        Ok(Self(Arc::new(Inner {
            base: root(base)?,
            http: Transport::new(4, Duration::ZERO)?,
            listing: Resource::new(Kind::Listing, 4, 900, 21600),
            shows: Resource::new(Kind::Show, 8, 21600, 86400),
            inventories: Resource::new(Kind::Inventory, 20, 120, 600),
            jobs: Refreshes::default(),
        })))
    }
    /// Cancel scheduled refreshes across all clones.
    pub async fn stop(&self) {
        self.0.jobs.stop().await
    }
    /// # Errors
    /// Fails on a deadline, network error or unrecognized listing.
    pub async fn series(&self, req: Request) -> Result<Read<Vec<Series>>> {
        let mut url = self.0.base.clone();
        url.set_path("/shows/");
        let http = self.0.http.clone();
        operation(
            "subsplease",
            "series",
            req,
            self.0.listing.read(
                (),
                req.policy,
                &self.0.jobs,
                async move { http.get(url, series).await },
                Vec::is_empty,
            ),
            |v| (v.len(), 0),
        )
        .await
    }
    async fn page(&self, slug: &Slug, req: Request) -> Result<Read<Show>> {
        let mut url = self.0.base.clone();
        let key = slug.clone();
        let http = self.0.http.clone();
        self.0
            .shows
            .read(
                slug.clone(),
                req.policy,
                &self.0.jobs,
                async move {
                    url.set_path(&format!("/shows/{}/", key.as_str()));
                    http.get(url, show).await
                },
                |_| false,
            )
            .await
    }
    /// # Errors
    /// Fails for missing or invalid shows and transport failures.
    pub async fn show(&self, slug: &Slug, req: Request) -> Result<Read<Show>> {
        operation("subsplease", "show", req, self.page(slug, req), |_| (1, 0)).await
    }
    /// # Errors
    /// Fails if the show or its episode list cannot be read before the deadline.
    pub async fn inventory(&self, slug: &Slug, req: Request) -> Result<Read<Inventory>> {
        operation(
            "subsplease",
            "inventory",
            req,
            async {
                let page = self.page(slug, req).await?;
                let sid = page.value.sid;
                let mut url = self.0.base.clone();

                let http = self.0.http.clone();
                let mut result = self
                    .0
                    .inventories
                    .read(
                        sid,
                        req.policy,
                        &self.0.jobs,
                        async move {
                            url.set_path("/api/");
                            url.set_query(Some(&format!("f=show&tz=UTC&sid={}", sid.0)));
                            http.get(url, inventory).await
                        },
                        |v| v.releases.is_empty() && v.batches.as_ref().is_none_or(Vec::is_empty),
                    )
                    .await?;
                result.age = result.age.max(page.age);
                if page.freshness == Freshness::Stale {
                    result.freshness = Freshness::Stale
                }
                Ok(result)
            },
            |v| (v.releases.len(), v.rejected),
        )
        .await
    }
}
fn selector(css: &str) -> Selector {
    Selector::parse(css).expect("static selector")
}
fn document(body: &[u8]) -> Result<Html> {
    Ok(Html::parse_document(
        str::from_utf8(body).map_err(|_| Error::InvalidResponse)?,
    ))
}
fn series(body: &[u8], origin: &Url) -> Result<Vec<Series>> {
    let mut groups = BTreeMap::<Slug, Vec<String>>::new();
    for link in document(body)?.select(&selector(".all-shows .all-shows-link a[href]")) {
        let url = origin
            .join(link.attr("href").unwrap_or_default())
            .map_err(|_| Error::InvalidResponse)?;
        if url.origin() != origin.origin() {
            continue;
        }
        let Some(path) = url.path().strip_prefix("/shows/") else {
            continue;
        };
        let slug = path
            .strip_suffix('/')
            .unwrap_or(path)
            .parse()
            .map_err(|_| Error::InvalidResponse)?;
        let alias = link
            .text()
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if alias.is_empty() {
            return Err(Error::InvalidResponse);
        }
        let names = groups.entry(slug).or_default();
        if !names.contains(&alias) {
            names.push(alias)
        }
    }
    if groups.is_empty() {
        return Err(Error::InvalidResponse);
    }
    let mut shows: Vec<_> = groups
        .into_iter()
        .map(|(slug, aliases)| Series { slug, aliases })
        .collect();
    // A stable sort preserves slug order for equal titles across catalog pages.
    shows.sort_by_cached_key(|show| show.aliases[0].to_lowercase());
    Ok(shows)
}
fn show(body: &[u8], url: &Url) -> Result<Show> {
    let html = document(body)?;
    let sid = html
        .select(&selector("table#show-release-table[sid]"))
        .next()
        .and_then(|el| el.attr("sid")?.parse().ok())
        .ok_or(Error::InvalidResponse)?;
    let artwork = html
        .select(&selector("#site-sidebar.image-sidebar img[src]"))
        .find_map(|img| {
            let src = img.attr("src")?.trim();
            let image = url.join(src).ok()?;
            (!src.is_empty() && matches!(image.scheme(), "http" | "https")).then_some(image)
        });
    Ok(Show {
        sid: Sid(sid),
        artwork,
    })
}
fn row(title: &str, value: &Value) -> Option<Batch> {
    let label = match value.get("episode") {
        None => None,
        Some(v) => Some(v.as_str()?.to_owned()),
    };
    let downloads: Vec<_> = value["downloads"]
        .as_array()?
        .iter()
        .filter_map(|download| {
            let resolution = download["res"].as_str()?.to_owned();
            let magnet = download["magnet"].as_str()?.parse().ok()?;
            Some(Download { resolution, magnet })
        })
        .collect();
    if downloads.is_empty() {
        return None;
    }
    Some(Batch {
        label,
        title: title.to_owned(),
        downloads,
    })
}

fn collection(value: &Value) -> Option<(Vec<Batch>, usize)> {
    if value.as_array().is_some_and(Vec::is_empty) {
        return Some((vec![], 0));
    }
    let map = value.as_object()?;
    Some((
        map.iter().filter_map(|(title, v)| row(title, v)).collect(),
        map.len(),
    ))
}

fn inventory(body: &[u8], _: &Url) -> Result<Inventory> {
    let v: Value = serde_json::from_slice(body).map_err(|_| Error::InvalidResponse)?;
    let (episodes, count) = collection(&v["episode"]).ok_or(Error::InvalidResponse)?;
    let releases: Vec<_> = episodes
        .into_iter()
        .filter_map(|row| {
            Some(Release {
                label: row.label?,
                title: row.title,
                downloads: row.downloads,
            })
        })
        .collect();
    if count > 0 && releases.is_empty() {
        return Err(Error::InvalidResponse);
    }
    let batches =
        collection(&v["batch"]).and_then(|(rows, total)| (rows.len() == total).then_some(rows));
    Ok(Inventory {
        rejected: count - releases.len(),
        releases,
        batches,
    })
}
