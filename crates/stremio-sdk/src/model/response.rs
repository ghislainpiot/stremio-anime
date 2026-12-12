use serde::{Deserialize, Serialize};

use super::{Meta, Stream, Subtitle};

/// Optional cache lifetimes in seconds. Zero is preserved.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheHints {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_max_age: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stale_error: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stale_revalidate: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct CatalogResponse {
    pub metas: Vec<Meta>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MetaResponse {
    pub meta: Meta,
}

/// A protocol response with cache hints flattened alongside its body.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Response<T> {
    #[serde(flatten)]
    pub body: T,
    #[serde(flatten)]
    pub cache: CacheHints,
}

impl<T> Response<T> {
    pub fn new(body: T) -> Self {
        Self {
            body,
            cache: CacheHints::default(),
        }
    }
}

impl<T> From<T> for Response<T> {
    fn from(body: T) -> Self {
        Self::new(body)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct StreamResponse {
    pub streams: Vec<Stream>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct SubtitlesResponse {
    pub subtitles: Vec<Subtitle>,
}
