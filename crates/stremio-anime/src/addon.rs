use crate::{
    episode::{self, Episode},
    play::{Choice, Tickets},
};
use anime_providers::{
    Error, Request as Budget,
    subsplease::{Client, Series, Slug},
};
use axum::{
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Redirect, Response as HttpResponse},
};
use data_encoding::BASE64URL_NOPAD;
use std::{sync::Arc, time::Duration};
use stremio_sdk::{
    Addon, Catalog, CatalogExtra, CatalogResponse, HandlerError, HandlerResult, Manifest,
    ManifestResource, Meta, MetaResponse, Request, Resource, Response, Stream, StreamResponse,
    StreamSource, Video,
};
use tokio::sync::Semaphore;
use tokio::time::timeout_at;
use url::Url;

#[derive(Clone)]
pub(crate) struct Browse {
    base: Url,
    manifest: Manifest,
    subs: Client,
    tickets: Tickets,
    posters: Arc<Semaphore>,
}
fn failure(error: Error) -> HandlerError<Error> {
    match error {
        Error::Missing => HandlerError::NotFound,
        _ => HandlerError::Failed(error),
    }
}
impl Browse {
    pub(crate) fn new(base: Url, subs: Client, tickets: Tickets) -> Self {
        let mut catalog = Catalog::new("series", "subsplease", "SubsPlease");
        catalog.extra = vec![CatalogExtra::new("search"), CatalogExtra::new("skip")];
        let mut manifest = Manifest::new(
            "io.github.ghislainpiot.stremio.anime",
            env!("CARGO_PKG_VERSION"),
            "Stremio Anime",
            "Numbered SubsPlease episodes through a private debrid account.",
        );
        manifest.catalogs.push(catalog);
        manifest.types.push("series".into());
        manifest.id_prefixes = Some(vec!["sp:".into()]);
        manifest.resources = [Resource::Catalog, Resource::Meta, Resource::Stream]
            .into_iter()
            .map(ManifestResource::Short)
            .collect();
        Self {
            base,
            subs,
            tickets,
            manifest,
            posters: Arc::new(Semaphore::new(3)),
        }
    }
    async fn issue(&self, choice: Arc<Choice>) -> Result<String, Error> {
        loop {
            let mut random = [0u8; 24];
            getrandom::fill(&mut random).map_err(|_| Error::Busy)?;
            let key = BASE64URL_NOPAD.encode(&random);
            if self
                .tickets
                .entry(key.clone())
                .or_insert(choice.clone())
                .await
                .is_fresh()
            {
                return Ok(key);
            }
        }
    }

    fn card(&self, show: &Series) -> Meta {
        let key = episode::encode(&show.slug);
        let mut meta = Meta::new(format!("sp:{key}"), "series", &show.aliases[0]);
        meta.poster = Some(format!("{}poster/{key}", self.base));
        meta
    }
    async fn known(&self, slug: &Slug, budget: Budget) -> Result<Meta, HandlerError<Error>> {
        let list = self.subs.series(budget).await.map_err(failure)?;
        list.value
            .iter()
            .find(|s| s.slug == *slug)
            .map(|s| self.card(s))
            .ok_or(HandlerError::NotFound)
    }
}
impl Addon for Browse {
    type Error = Error;
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    async fn catalog(&self, r: Request) -> HandlerResult<CatalogResponse, Error> {
        let mut search = None;
        let mut skip = None;
        for (k, v) in r.extras() {
            match k {
                "search" if search.is_none() => search = Some(v.trim().to_lowercase()),
                "skip" if skip.is_none() => {
                    skip = Some(v.parse::<usize>().map_err(|_| HandlerError::BadRequest)?)
                }
                _ => return Err(HandlerError::BadRequest),
            }
        }
        let list = self
            .subs
            .series(Budget::new(Duration::from_secs(5)))
            .await
            .map_err(failure)?;
        let metas = list
            .value
            .iter()
            .filter(|s| {
                search
                    .as_ref()
                    .is_none_or(|q| s.aliases.iter().any(|a| a.to_lowercase().contains(q)))
            })
            .skip(skip.unwrap_or(0))
            .take(50)
            .map(|s| self.card(s))
            .collect();
        Ok(CatalogResponse { metas }.into())
    }
    async fn meta(&self, r: Request) -> HandlerResult<MetaResponse, Error> {
        let slug = r
            .id()
            .strip_prefix("sp:")
            .and_then(episode::decode)
            .ok_or(HandlerError::BadRequest)?;
        let budget = Budget::new(Duration::from_secs(8));
        let mut meta = self.known(&slug, budget).await?;
        let inventory = self.subs.inventory(&slug, budget).await.map_err(failure)?;
        meta.videos = Some(
            episode::numbers(&inventory.value)
                .into_iter()
                .map(|n| {
                    let mut video = Video::new(format!("{}:{n}", meta.id), format!("Episode {n}"));
                    video.season = Some(1);
                    video.episode = Some(n.get());
                    video
                })
                .collect(),
        );
        Ok(MetaResponse { meta }.into())
    }
    async fn stream(&self, r: Request) -> HandlerResult<StreamResponse, Error> {
        let episode = Episode::parse(r.id()).ok_or(HandlerError::BadRequest)?;
        let budget = Budget::new(Duration::from_secs(8));
        self.known(&episode.slug, budget).await?;
        let inventory = self
            .subs
            .inventory(&episode.slug, budget)
            .await
            .map_err(failure)?;
        let mut streams = vec![];
        for (title, download) in episode.choices(&inventory.value) {
            let choice = Arc::new(Choice {
                episode: episode.clone(),
                resolution: download.resolution.clone(),
                hash: download.magnet.hash(),
            });
            let key = self.issue(choice).await?;
            let mut stream = Stream::new(StreamSource::Url {
                url: format!("{}play/{key}", self.base),
            });
            let suffix = if download.resolution.parse::<u32>().is_ok() {
                "p"
            } else {
                ""
            };
            stream.name = Some(format!("SubsPlease · {}{suffix}", download.resolution));
            stream.title = Some(title.to_owned());
            streams.push(stream);
        }
        let mut response = Response::new(StreamResponse { streams });
        response.cache.cache_max_age = Some(0);
        Ok(response)
    }
}

pub(crate) async fn poster(State(app): State<Browse>, Path(id): Path<String>) -> HttpResponse {
    let Some(slug) = episode::decode(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let budget = Budget::new(Duration::from_secs(6));
    match app.known(&slug, budget).await {
        Ok(_) => {}
        Err(HandlerError::NotFound) => return StatusCode::NOT_FOUND.into_response(),
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
    let Ok(Ok(_permit)) = timeout_at(budget.deadline, app.posters.acquire()).await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    if let Ok(show) = app.subs.show(&slug, budget).await
        && let Some(url) = &show.value.artwork
        && url.scheme() == "https"
        && url.host_str() == Some("subsplease.org")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
    {
        return Redirect::temporary(url.as_str()).into_response();
    }
    ([(header::CONTENT_TYPE,"image/svg+xml")],r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 300"><rect width="200" height="300" fill="midnightblue"/><text x="100" y="150" text-anchor="middle" fill="white">SubsPlease</text></svg>"#).into_response()
}
