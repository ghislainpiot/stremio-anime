use super::*;
use crate::Resource;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json, to_value};

fn wire<T: Serialize + DeserializeOwned>(model: &T, expected: Value) {
    let encoded = to_value(model).unwrap();
    assert_eq!(encoded, expected);
    let decoded: T = serde_json::from_value(expected).unwrap();
    assert_eq!(to_value(decoded).unwrap(), encoded);
}

#[test]
fn manifest_filters_and_catalog_options() {
    let mut manifest = Manifest::new("demo", "1.0.0", "Demo", "Description");
    wire(
        &manifest,
        json!({
            "id":"demo","version":"1.0.0","name":"Demo","description":"Description",
            "resources":[],"types":[],"catalogs":[]
        }),
    );
    manifest.id_prefixes = Some(vec![]);
    manifest.resources = vec![
        ManifestResource::Short(Resource::Stream),
        ManifestResource::Scoped {
            name: Resource::Meta,
            types: vec!["series".into()],
            id_prefixes: None,
        },
        ManifestResource::Scoped {
            name: Resource::Subtitles,
            types: vec![],
            id_prefixes: Some(vec![]),
        },
    ];
    let mut catalog = Catalog::new("movie", "demo", "Demo");
    wire(&catalog, json!({"type":"movie","id":"demo","name":"Demo"}));
    let mut extra = CatalogExtra::new("genre");
    extra.is_required = Some(false);
    extra.options = Some(vec![]);
    extra.options_limit = Some(0);
    catalog.extra.push(extra);
    manifest.catalogs.push(catalog);
    manifest.behavior_hints = Some(ManifestBehaviorHints {
        adult: Some(false),
        p2p: None,
    });
    wire(
        &manifest,
        json!({
            "id":"demo","version":"1.0.0","name":"Demo","description":"Description",
            "types":[],"idPrefixes":[],"behaviorHints":{"adult":false},
            "resources":["stream",{"name":"meta","types":["series"]},{"name":"subtitles","types":[],"idPrefixes":[]}],
            "catalogs":[{"type":"movie","id":"demo","name":"Demo",
                "extra":[{"name":"genre","isRequired":false,"options":[],"optionsLimit":0}]}]
        }),
    );
}

#[test]
fn explicit_empty_lists_survive_round_trip() {
    let mut meta = Meta::new("demo:1", "movie", "Demo");
    wire(
        &Response::new(MetaResponse { meta: meta.clone() }),
        json!({"meta":{"id":"demo:1","type":"movie","name":"Demo"}}),
    );
    meta.videos = Some(vec![]);
    wire(
        &meta,
        json!({"id":"demo:1","type":"movie","name":"Demo","videos":[]}),
    );
    let mut video = Video::new("demo:episode:12.5:v2", "Episode 12.5 v2");
    wire(
        &video,
        json!({"id":"demo:episode:12.5:v2","title":"Episode 12.5 v2"}),
    );
    video.streams = Some(vec![]);
    meta.content_type = "series".into();
    meta.videos = Some(vec![video]);
    wire(
        &meta,
        json!({"id":"demo:1","type":"series","name":"Demo",
        "videos":[{"id":"demo:episode:12.5:v2","title":"Episode 12.5 v2","streams":[]}]}),
    );
}

#[test]
fn flattened_sources_and_cache_hints() {
    let streams = vec![
        StreamSource::Url { url: "url".into() },
        StreamSource::Torrent {
            file_idx: Some(0),
            info_hash: "hash".into(),
            sources: vec![],
        },
        StreamSource::YouTube { yt_id: "yt".into() },
        StreamSource::External {
            external_url: "external".into(),
        },
    ]
    .into_iter()
    .map(Stream::new)
    .collect();
    let mut response = Response::from(StreamResponse { streams });
    response.cache = CacheHints {
        cache_max_age: Some(0),
        stale_error: Some(60),
        stale_revalidate: Some(0),
    };
    wire(
        &response,
        json!({"streams":[{"url":"url"},{"infoHash":"hash","fileIdx":0},{"ytId":"yt"},{"externalUrl":"external"}],
        "cacheMaxAge":0,"staleError":60,"staleRevalidate":0}),
    );
    wire(
        &Subtitle {
            id: "en".into(),
            label: None,
            lang: "eng".into(),
            url: "https://example.com/en.srt".into(),
        },
        json!({"id":"en","lang":"eng","url":"https://example.com/en.srt"}),
    );
}

#[test]
fn empty_results_keep_their_arrays() {
    wire(
        &Response::new(CatalogResponse::default()),
        json!({"metas":[]}),
    );
    wire(
        &Response::new(StreamResponse::default()),
        json!({"streams":[]}),
    );
    wire(
        &Response::new(SubtitlesResponse::default()),
        json!({"subtitles":[]}),
    );
}

#[test]
fn conflicting_stream_sources_are_rejected() {
    let stream = json!({"externalUrl": "external", "url": "direct"});
    assert!(serde_json::from_value::<Stream>(stream).is_err());
}
