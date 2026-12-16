//! Public JSON Lines protocol. The scorer keeps judgments out of this interface.

use serde::{Deserialize, Serialize};
use std::{
    num::{NonZeroU32, NonZeroU64},
    sync::Arc,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Task {
    Search,
    Files,
    Grouping,
    Mapping,
    Ranking,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestHeader {
    pub fingerprint: String,
    pub task: Task,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribution: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub catalog: Vec<Title>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResponseHeader {
    pub fingerprint: String,
    pub name: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Title {
    pub id: String,
    pub titles: Vec<String>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Row<T> {
    pub id: String,
    #[serde(flatten)]
    pub data: T,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Input {
    Search {
        query: String,
        #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
        media_type: Option<String>,
    },
    Files {
        inventory: String,
        target: Target,
        #[serde(default)]
        files: Arc<[File]>,
    },
    Grouping {
        entries: Vec<Entry>,
    },
    Mapping {
        episode: Episode,
        candidates: Vec<Candidate>,
    },
    Ranking {
        policy: Policy,
        releases: Vec<Release>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Target {
    Path {
        path: String,
    },
    Episode {
        #[serde(skip_serializing_if = "Option::is_none")]
        season: Option<NonZeroU32>,
        episode: NonZeroU32,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    pub id: String,
    pub path: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub year: u16,
    pub format: String,
    pub relations: Vec<Relation>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Relation {
    pub id: String,
    pub kind: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Episode {
    pub show: String,
    pub season: NonZeroU32,
    pub number: NonZeroU32,
    pub air_date: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub id: String,
    pub show: String,
    pub number: NonZeroU32,
    pub air_date: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub max_bytes: NonZeroU64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<String>,
    pub prefer: Preference,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preference {
    Size,
    Resolution,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub id: String,
    pub bytes: NonZeroU64,
    pub height: Option<NonZeroU32>,
    pub audio: Option<Vec<String>>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Answer {
    Ranked { ranked: Vec<String> },
    Decision(Decision),
    Groups { groups: Vec<Vec<String>> },
    Error { error: String },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub enum Decision {
    Pick { item: String },
    NoMatch {},
    Uncertain {},
}
