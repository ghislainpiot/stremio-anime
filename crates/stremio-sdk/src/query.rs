use std::str::FromStr;

use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Read-only resources supported by the SDK.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Resource {
    Catalog,
    Meta,
    Stream,
    Subtitles,
}

impl Resource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Catalog => "catalog",
            Self::Meta => "meta",
            Self::Stream => "stream",
            Self::Subtitles => "subtitles",
        }
    }
}

/// A direct query and its HTTP path carry the same inputs.
///
/// ```
/// use stremio_sdk::{Query, Request, Resource};
///
/// let request = Request::new("series", "demo")?.with_extra("search", "A&B / 青+");
/// let query = Query::Resource(Resource::Catalog, request);
/// assert_eq!(query.path(), "/catalog/series/demo/search=A%26B+%2F+%E9%9D%92%2B.json");
/// # Ok::<(), stremio_sdk::PathError>(())
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Query {
    Manifest,
    Resource(Resource, Request),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Request {
    pub(crate) head: bool,
    content_type: String,
    id: String,
    extras: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum PathError {
    #[error("unknown add-on path")]
    NotFound,
    #[error("invalid add-on request")]
    BadRequest,
}

impl Request {
    /// URL parsers normalize dot segments even when the dots are percent-encoded.
    ///
    /// # Errors
    ///
    /// Returns [`PathError::BadRequest`] if the content type or ID is empty,
    /// `.`, or `..`.
    pub fn new(content_type: impl Into<String>, id: impl Into<String>) -> Result<Self, PathError> {
        let content_type = content_type.into();
        let id = id.into();
        if [&content_type, &id]
            .iter()
            .any(|s| matches!(s.as_str(), "" | "." | ".."))
        {
            return Err(PathError::BadRequest);
        }
        Ok(Self {
            head: false,
            content_type,
            id,
            extras: Vec::new(),
        })
    }

    /// True when the HTTP adapter only needs response headers.
    pub fn is_head(&self) -> bool {
        self.head
    }

    pub fn content_type(&self) -> &str {
        &self.content_type
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    #[must_use]
    pub fn with_extra(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.extras.push((key.into(), value.into()));
        self
    }

    /// Read all pairs in request order, including repeated keys and empty values.
    pub fn extras(&self) -> impl Iterator<Item = (&str, &str)> {
        self.extras.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// Return the first value for the key.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.extras().find(|(k, _)| *k == key).map(|(_, v)| v)
    }
}

impl FromStr for Resource {
    type Err = PathError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "catalog" => Ok(Self::Catalog),
            "meta" => Ok(Self::Meta),
            "stream" => Ok(Self::Stream),
            "subtitles" => Ok(Self::Subtitles),
            _ => Err(PathError::NotFound),
        }
    }
}

impl Query {
    pub fn path(&self) -> String {
        let Self::Resource(resource, request) = self else {
            return "/manifest.json".into();
        };
        const SEGMENT: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
            .remove(b'-')
            .remove(b'_')
            .remove(b'.')
            .remove(b'~');
        let mut path = format!(
            "/{}/{}/{}",
            resource.as_str(),
            utf8_percent_encode(request.content_type(), SEGMENT),
            utf8_percent_encode(request.id(), SEGMENT)
        );
        if !request.extras.is_empty() {
            path.push('/');
            let start = path.len();
            form_urlencoded::Serializer::for_suffix(&mut path, start)
                .extend_pairs(request.extras())
                .finish();
        }
        path.push_str(".json");
        path
    }
}

impl FromStr for Query {
    type Err = PathError;

    fn from_str(path: &str) -> Result<Self, Self::Err> {
        if path == "/manifest.json" {
            return Ok(Self::Manifest);
        }
        let path = path
            .strip_prefix('/')
            .and_then(|p| p.strip_suffix(".json"))
            .ok_or(PathError::NotFound)?;
        let mut parts = path.split('/');
        let mut next = || {
            parts
                .next()
                .filter(|s| !s.is_empty())
                .ok_or(PathError::NotFound)
        };
        let resource = next()?;
        let content_type = next()?;
        let id = next()?;
        let extras = parts.next();
        if extras == Some("") || parts.next().is_some() {
            return Err(PathError::NotFound);
        }
        let resource = decode(resource)?.parse()?;
        let mut request = Request::new(decode(content_type)?, decode(id)?)?;
        if let Some(raw) = extras {
            // The form parser replaces invalid UTF-8. Decode each field strictly instead.
            for pair in raw.split('&').filter(|pair| !pair.is_empty()) {
                let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                request = request.with_extra(
                    decode(&key.replace('+', " "))?,
                    decode(&value.replace('+', " "))?,
                );
            }
        }
        Ok(Self::Resource(resource, request))
    }
}

fn decode(raw: &str) -> Result<String, PathError> {
    for (index, _) in raw.match_indices('%') {
        if !raw
            .as_bytes()
            .get(index + 1..index + 3)
            .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
        {
            return Err(PathError::BadRequest);
        }
    }
    percent_decode_str(raw)
        .decode_utf8()
        .map(|s| s.into_owned())
        .map_err(|_| PathError::BadRequest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn segments_decode_once_and_preserve_plus() {
        assert_eq!("/manifest.json".parse(), Ok(Query::Manifest));
        for (path, resource, content_type, id) in [
            (
                "/catalog/movie/demo.json",
                Resource::Catalog,
                "movie",
                "demo",
            ),
            (
                "/meta/movie/tt0108778%3A1%3A2.json",
                Resource::Meta,
                "movie",
                "tt0108778:1:2",
            ),
            (
                "/stream/movie/demo%2Fpart.json",
                Resource::Stream,
                "movie",
                "demo/part",
            ),
            (
                "/stream/movie/demo%252Fpart.json",
                Resource::Stream,
                "movie",
                "demo%2Fpart",
            ),
            (
                "/subtitles/custom+type/id+name.json",
                Resource::Subtitles,
                "custom+type",
                "id+name",
            ),
            (
                "/m%65ta/mov%69e/caf%C3%A9.json",
                Resource::Meta,
                "movie",
                "café",
            ),
            (
                "/meta/movie/name.json.json",
                Resource::Meta,
                "movie",
                "name.json",
            ),
        ] {
            assert_eq!(
                path.parse(),
                Ok(Query::Resource(
                    resource,
                    Request::new(content_type, id).unwrap()
                )),
                "{path}"
            );
        }
    }

    #[test]
    fn extras_split_before_decoding_and_keep_all_values() {
        let path = "/catalog/movie/demo/genre=Drama&search=C%2B%2B+guide&genre=Comedy&a%3Db=x%3Dy%2Fz&unknown=&bare&search=%2526%253D.json";
        let Query::Resource(_, request) = path.parse().unwrap() else {
            panic!()
        };
        assert_eq!(request.get("genre"), Some("Drama"));
        assert_eq!(
            request.extras().collect::<Vec<_>>(),
            [
                ("genre", "Drama"),
                ("search", "C++ guide"),
                ("genre", "Comedy"),
                ("a=b", "x=y/z"),
                ("unknown", ""),
                ("bare", ""),
                ("search", "%26%3D")
            ]
        );
    }

    #[test]
    fn distinguish_unknown_paths_from_invalid_input() {
        for path in [
            "stream/movie/id.json",
            "/stream/movie/id%2Ejson",
            "/stream/movie/.json",
            "/stream/movie/id/.json",
            "/stream//id.json",
            "/stream/movie//x.json",
            "/stream/movie/id/x/y.json",
            "/unknown/movie/id.json",
        ] {
            assert_eq!(path.parse::<Query>(), Err(PathError::NotFound), "{path}");
        }
        for path in [
            "/%FF/movie/id.json",
            "/stream/%FF/id.json",
            "/stream/movie/%FF.json",
            "/stream/movie/%ZZ.json",
            "/stream/movie/%2.json",
            "/stream/movie/id/search=%FF.json",
            "/stream/movie/id/%=a.json",
            "/stream/%2e/id.json",
            "/stream/movie/../skip=0.json",
        ] {
            assert_eq!(path.parse::<Query>(), Err(PathError::BadRequest), "{path}");
        }
    }

    proptest! {
        #[test]
        fn round_trip(
            resource in prop::sample::select(vec![Resource::Catalog, Resource::Meta, Resource::Stream, Resource::Subtitles]),
            content_type in ".{1,16}",
            id in ".{1,32}",
            extras in prop::collection::vec((".{0,8}", ".{0,16}"), 0..6),
        ) {
            prop_assume!(!matches!(content_type.as_str(), "." | ".."));
            prop_assume!(!matches!(id.as_str(), "." | ".."));
            let mut request = Request::new(content_type, id).unwrap();
            for (key, value) in extras {
                request = request.with_extra(key, value);
            }
            let query = Query::Resource(resource, request);
            prop_assert_eq!(query.path().parse::<Query>(), Ok(query));
        }
    }
}
