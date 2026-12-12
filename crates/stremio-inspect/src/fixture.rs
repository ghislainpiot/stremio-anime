use std::convert::Infallible;

use stremio_sdk::{
    Addon, Catalog, CatalogExtra, CatalogResponse, HandlerError, HandlerResult, Manifest,
    ManifestResource, Meta, MetaResponse, Request, Resource, Response, Stream, StreamResponse,
    StreamSource, Subtitle, SubtitlesResponse, Video,
};

const ITEM: &str = "demo:1";
const VIDEO: &str = "demo:1:1:1";
const TITLE: &str = "Cloud Post Office";

struct Fixture(Manifest);

pub(super) fn fixture() -> impl Addon<Error = Infallible> {
    let mut catalog = Catalog::new("series", "demo", "Anime");
    catalog.extra = vec![CatalogExtra::new("search"), CatalogExtra::new("skip")];

    let mut manifest = Manifest::new(
        "invalid.example.anime",
        "1.0.0",
        "Anime Demo",
        "A fictional anime series for offline inspection.",
    );
    manifest.catalogs.push(catalog);
    manifest.types.push("series".into());
    manifest.id_prefixes = Some(vec!["demo:".into()]);
    manifest.resources = [
        Resource::Catalog,
        Resource::Meta,
        Resource::Stream,
        Resource::Subtitles,
    ]
    .into_iter()
    .map(ManifestResource::Short)
    .collect();
    Fixture(manifest)
}

fn series() -> Meta {
    let mut meta = Meta::new(ITEM, "series", TITLE);
    meta.genres.push("Anime".into());
    meta
}

impl Addon for Fixture {
    type Error = Infallible;

    fn manifest(&self) -> &Manifest {
        &self.0
    }

    async fn catalog(&self, request: Request) -> HandlerResult<CatalogResponse, Infallible> {
        let skip = request
            .get("skip")
            .unwrap_or("0")
            .parse::<u64>()
            .map_err(|_| HandlerError::BadRequest)?;
        let matches = request.get("search").is_none_or(|term| {
            TITLE
                .to_ascii_lowercase()
                .contains(&term.to_ascii_lowercase())
        });
        let metas = if skip == 0 && matches {
            vec![series()]
        } else {
            vec![]
        };
        let mut response = Response::new(CatalogResponse { metas });
        response.cache.cache_max_age = Some(0);
        Ok(response)
    }

    async fn meta(&self, request: Request) -> HandlerResult<MetaResponse, Infallible> {
        if request.id() != ITEM {
            return Err(HandlerError::NotFound);
        }
        let mut video = Video::new(VIDEO, "A Letter for the Rain");
        video.season = Some(1);
        video.episode = Some(1);
        let mut meta = series();
        meta.videos = Some(vec![video]);
        Ok(MetaResponse { meta }.into())
    }

    async fn stream(&self, request: Request) -> HandlerResult<StreamResponse, Infallible> {
        let mut body = StreamResponse::default();
        if request.id() == VIDEO {
            body.streams.push(Stream::new(StreamSource::Url {
                url: "https://example.invalid/episode.mp4".into(),
            }));
        }
        Ok(body.into())
    }

    async fn subtitles(&self, request: Request) -> HandlerResult<SubtitlesResponse, Infallible> {
        let mut body = SubtitlesResponse::default();
        if request.id() == VIDEO {
            body.subtitles.push(Subtitle {
                id: "demo:en".into(),
                lang: "eng".into(),
                label: Some("English".into()),
                url: "https://example.invalid/episode.en.vtt".into(),
            });
        }
        Ok(body.into())
    }
}
