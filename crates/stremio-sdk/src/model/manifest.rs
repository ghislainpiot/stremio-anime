use serde::{Deserialize, Serialize};

use crate::Resource;

/// A catalog has its own ID, independent of item ID-prefix filters.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    #[serde(rename = "type")]
    pub content_type: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra: Vec<CatalogExtra>,
    pub id: String,
    pub name: String,
}

impl Catalog {
    pub fn new(
        content_type: impl Into<String>,
        id: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        Self {
            content_type: content_type.into(),
            extra: Vec::new(),
            id: id.into(),
            name: name.into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogExtra {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_required: Option<bool>,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options_limit: Option<u32>,
}

impl CatalogExtra {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            is_required: None,
            name: name.into(),
            options: None,
            options_limit: None,
        }
    }
}

/// The add-on declares its capabilities and metadata here.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behavior_hints: Option<ManifestBehaviorHints>,
    pub catalogs: Vec<Catalog>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contact_email: Option<String>,
    pub description: String,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id_prefixes: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
    pub name: String,
    pub resources: Vec<ManifestResource>,
    pub types: Vec<String>,
    pub version: String,
}

impl Manifest {
    pub fn new(
        id: impl Into<String>,
        version: impl Into<String>,
        name: impl Into<String>,
        description: impl Into<String>,
    ) -> Self {
        Self {
            background: None,
            behavior_hints: None,
            catalogs: Vec::new(),
            contact_email: None,
            description: description.into(),
            id: id.into(),
            id_prefixes: None,
            logo: None,
            name: name.into(),
            resources: Vec::new(),
            types: Vec::new(),
            version: version.into(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestBehaviorHints {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adult: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub p2p: Option<bool>,
}

/// Short descriptors use the manifest's top-level filters.
/// Scoped descriptors use their own filters. Omit the prefixes to allow all IDs.
/// An empty prefix list allows none. Catalog IDs are separate.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum ManifestResource {
    Scoped {
        #[serde(skip_serializing_if = "Option::is_none")]
        id_prefixes: Option<Vec<String>>,
        name: Resource,
        types: Vec<String>,
    },
    Short(Resource),
}

impl ManifestResource {
    pub fn name(&self) -> Resource {
        match self {
            Self::Short(name) | Self::Scoped { name, .. } => *name,
        }
    }
}
