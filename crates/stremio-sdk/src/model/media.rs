use serde::{Deserialize, Serialize};

/// Metadata shared by catalog previews and detail responses.
/// Providing a poster is recommended for catalog previews.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Meta {
    #[serde(rename = "type")]
    pub content_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub genres: Vec<String>,
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poster: Option<String>,
    /// Omit this field to allow implicit single-video behavior. An empty list means no videos.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub videos: Option<Vec<Video>>,
}

impl Meta {
    pub fn new(
        id: impl Into<String>,
        content_type: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        Self {
            content_type: content_type.into(),
            description: None,
            genres: Vec::new(),
            id: id.into(),
            name: name.into(),
            poster: None,
            videos: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stream {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(flatten)]
    pub source: StreamSource,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtitles: Vec<Subtitle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

impl Stream {
    pub fn new(source: StreamSource) -> Self {
        Self {
            description: None,
            name: None,
            source,
            subtitles: Vec::new(),
            title: None,
        }
    }
}

/// Exactly one primary source, serialized directly into its stream object.
/// Reject unknown fields so a second source cannot disappear during decoding.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields, rename_all_fields = "camelCase")]
pub enum StreamSource {
    External {
        external_url: String,
    },
    Torrent {
        #[serde(skip_serializing_if = "Option::is_none")]
        file_idx: Option<u32>,
        info_hash: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sources: Vec<String>,
    },
    Url {
        url: String,
    },
    YouTube {
        yt_id: String,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Subtitle {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub lang: String,
    pub url: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Video {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode: Option<u32>,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub released: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub season: Option<u32>,
    /// Presence can make these streams exclusive, even for an empty list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub streams: Option<Vec<Stream>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    pub title: String,
}

impl Video {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            available: None,
            episode: None,
            id: id.into(),
            overview: None,
            released: None,
            season: None,
            streams: None,
            thumbnail: None,
            title: title.into(),
        }
    }
}
