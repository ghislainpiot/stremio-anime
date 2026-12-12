use std::{error::Error, future::Future};

use serde::Serialize;
use thiserror::Error;

use crate::{
    CacheHints, CatalogResponse, Manifest, ManifestResource, MetaResponse, Query, Request,
    Resource, Response, StreamResponse, SubtitlesResponse,
};

/// The application retains the cause. Only the category goes on the wire.
#[derive(Debug, Error)]
pub enum HandlerError<E> {
    #[error("bad request")]
    BadRequest,
    #[error("not found")]
    NotFound,
    #[error("handler failed")]
    Failed(#[from] E),
}

pub type HandlerResult<T, E> = Result<Response<T>, HandlerError<E>>;

/// Implement the handlers advertised by the manifest. Keep application state in `Self`.
pub trait Addon: Send + Sync {
    type Error: Error + Send + Sync + 'static;

    fn manifest(&self) -> &Manifest;

    fn catalog(
        &self,
        _request: Request,
    ) -> impl Future<Output = HandlerResult<CatalogResponse, Self::Error>> + Send {
        async { Err(HandlerError::NotFound) }
    }

    fn meta(
        &self,
        _request: Request,
    ) -> impl Future<Output = HandlerResult<MetaResponse, Self::Error>> + Send {
        async { Err(HandlerError::NotFound) }
    }

    fn stream(
        &self,
        _request: Request,
    ) -> impl Future<Output = HandlerResult<StreamResponse, Self::Error>> + Send {
        async { Err(HandlerError::NotFound) }
    }

    fn subtitles(
        &self,
        _request: Request,
    ) -> impl Future<Output = HandlerResult<SubtitlesResponse, Self::Error>> + Send {
        async { Err(HandlerError::NotFound) }
    }
}

/// The JSON representation has no extra envelope around the Stremio response.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Reply<'a> {
    Manifest(&'a Manifest),
    Catalog(Response<CatalogResponse>),
    Meta(Response<MetaResponse>),
    Stream(Response<StreamResponse>),
    Subtitles(Response<SubtitlesResponse>),
}

impl Reply<'_> {
    pub fn cache(&self) -> Option<&CacheHints> {
        match self {
            Self::Manifest(_) => None,
            Self::Catalog(response) => Some(&response.cache),
            Self::Meta(response) => Some(&response.cache),
            Self::Stream(response) => Some(&response.cache),
            Self::Subtitles(response) => Some(&response.cache),
        }
    }
}

impl Manifest {
    /// Catalog IDs identify lists. Item ID prefixes do not apply to them.
    pub fn supports(&self, resource: Resource, request: &Request) -> bool {
        if resource == Resource::Catalog {
            return self.catalogs.iter().any(|catalog| {
                catalog.content_type == request.content_type()
                    && catalog.id == request.id()
                    && request
                        .extras()
                        .all(|(key, _)| catalog.extra.iter().any(|extra| extra.name == key))
                    && catalog.extra.iter().all(|extra| {
                        extra.is_required != Some(true) || request.get(&extra.name).is_some()
                    })
            });
        }

        // Stremio uses the first declaration for each resource.
        let (types, prefixes) = match self.resources.iter().find(|item| item.name() == resource) {
            Some(ManifestResource::Short(_)) => (&self.types, &self.id_prefixes),
            Some(ManifestResource::Scoped {
                types, id_prefixes, ..
            }) => (types, id_prefixes),
            None => return false,
        };
        types.iter().any(|ty| ty == request.content_type())
            && prefixes
                .as_ref()
                .is_none_or(|ids| ids.iter().any(|prefix| request.id().starts_with(prefix)))
    }
}

/// Run a query in process with the same dispatch rules as the HTTP router.
///
/// # Errors
///
/// Returns [`HandlerError::NotFound`] if the manifest does not support the
/// request. Otherwise, returns any error from the handler.
pub async fn query<A: Addon>(addon: &A, query: Query) -> Result<Reply<'_>, HandlerError<A::Error>> {
    let manifest = addon.manifest();
    let Query::Resource(resource, request) = query else {
        return Ok(Reply::Manifest(manifest));
    };
    if !manifest.supports(resource, &request) {
        return Err(HandlerError::NotFound);
    }

    match resource {
        Resource::Catalog => addon.catalog(request).await.map(Reply::Catalog),
        Resource::Meta => addon.meta(request).await.map(Reply::Meta),
        Resource::Stream => addon.stream(request).await.map(Reply::Stream),
        Resource::Subtitles => addon.subtitles(request).await.map(Reply::Subtitles),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Catalog, CatalogExtra};
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn catalog_requires_search_and_accepts_only_declared_keys(
            keys in prop::collection::vec(prop::sample::select(vec!["search", "genre", "skip", "other"]), 0..8)
        ) {
            let mut manifest = Manifest::new("demo", "1.0.0", "Demo", "Description");
            let mut catalog = Catalog::new("movie", "demo", "Demo");
            let mut search = CatalogExtra::new("search");
            search.is_required = Some(true);
            catalog.extra = vec![search, CatalogExtra::new("genre"), CatalogExtra::new("skip")];
            manifest.catalogs.push(catalog);
            let mut request = Request::new("movie", "demo").unwrap();
            for key in &keys {
                request = request.with_extra(*key, "");
            }
            let expected = keys.contains(&"search") && !keys.contains(&"other");
            prop_assert_eq!(manifest.supports(Resource::Catalog, &request), expected);
        }
    }

    #[test]
    fn scoped_filters_replace_top_level_filters_and_catalogs_use_their_own_ids() {
        let mut manifest = Manifest::new("demo", "1.0.0", "Demo", "Description");
        manifest.types.push("movie".into());
        manifest.id_prefixes = Some(vec!["tt".into()]);
        manifest
            .catalogs
            .push(Catalog::new("movie", "demo", "Demo"));
        manifest.resources = vec![
            ManifestResource::Short(Resource::Meta),
            ManifestResource::Scoped {
                name: Resource::Stream,
                types: vec!["series".into()],
                id_prefixes: None,
            },
            ManifestResource::Short(Resource::Stream),
            ManifestResource::Scoped {
                name: Resource::Subtitles,
                types: vec!["movie".into()],
                id_prefixes: Some(vec![]),
            },
        ];
        for (resource, ty, id, expected) in [
            (Resource::Catalog, "movie", "demo", true),
            (Resource::Catalog, "movie", "tt42", false),
            (Resource::Catalog, "series", "demo", false),
            (Resource::Meta, "movie", "tt42", true),
            (Resource::Meta, "movie", "other", false),
            (Resource::Meta, "series", "tt42", false),
            (Resource::Stream, "series", "other", true),
            (Resource::Stream, "movie", "tt42", false),
            (Resource::Subtitles, "movie", "tt42", false),
        ] {
            let request = Request::new(ty, id).unwrap();
            assert_eq!(
                manifest.supports(resource, &request),
                expected,
                "{resource:?} {ty} {id}"
            );
        }
    }
}
