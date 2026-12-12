//! Query an installed add-on over HTTP.

use reqwest::{StatusCode, Url};
use serde_json::Value;
use thiserror::Error;

use crate::Query;

const MAX_BODY: usize = 8 * 1024 * 1024;

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    manifest: Url,
}

// Transport and parser errors can include installation secrets or response data.
#[derive(Debug, Error)]
pub enum ClientError {
    #[error("invalid add-on manifest URL")]
    InvalidUrl,
    #[error("add-on request failed")]
    Transport,
    #[error("add-on returned HTTP {0}")]
    Status(StatusCode),
    #[error("add-on response exceeds 8 MiB")]
    TooLarge,
    #[error("expected a JSON object from the add-on")]
    InvalidResponse,
}

impl Client {
    /// Use the supplied timeout and redirect policy. Never send the installation
    /// URL as an automatic Referer header on redirects.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::InvalidUrl`] unless the URL uses HTTP or HTTPS,
    /// ends its path with `/manifest.json`, and has no credentials or fragment.
    /// Returns [`ClientError::Transport`] if the HTTP client cannot be built.
    pub fn new(http: reqwest::ClientBuilder, manifest_url: &str) -> Result<Self, ClientError> {
        let manifest = Url::parse(manifest_url).map_err(|_| ClientError::InvalidUrl)?;
        // URL parsing discards empty userinfo such as "https://@example.org".
        let (_, rest) = manifest_url
            .split_once("://")
            .ok_or(ClientError::InvalidUrl)?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if !matches!(manifest.scheme(), "http" | "https")
            || authority.is_empty()
            || authority.contains('@')
            || !manifest.username().is_empty()
            || manifest.password().is_some()
            || manifest.fragment().is_some()
            || !manifest.path().ends_with("/manifest.json")
        {
            return Err(ClientError::InvalidUrl);
        }
        let http = http
            .referer(false)
            .build()
            .map_err(|_| ClientError::Transport)?;
        Ok(Self { http, manifest })
    }

    fn url(&self, query: &Query) -> Result<Url, ClientError> {
        let path = query.path();
        let mut url = self
            .manifest
            .join(path.trim_start_matches('/'))
            .map_err(|_| ClientError::InvalidUrl)?;
        url.set_query(self.manifest.query());
        Ok(url)
    }

    /// Keep all fields in the response. Limit the decoded body to 8 MiB.
    ///
    /// # Errors
    ///
    /// Returns an error if the request URL is invalid, the transfer fails,
    /// or the HTTP status is outside the 2xx range. The response body must
    /// be a JSON object within the size limit.
    pub async fn query(&self, query: &Query) -> Result<Value, ClientError> {
        let mut response = self
            .http
            .get(self.url(query)?)
            .send()
            .await
            .map_err(|_| ClientError::Transport)?;
        if !response.status().is_success() {
            return Err(ClientError::Status(response.status()));
        }

        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| ClientError::Transport)? {
            if chunk.len() > MAX_BODY - body.len() {
                return Err(ClientError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body)
            .map(Value::Object)
            .map_err(|_| ClientError::InvalidResponse)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserve_installation_path_and_parameters() {
        let manifest = "https://example.org/a%2Fb/c%2520/manifest.json?k=a%26b&k=+";
        let client = Client::new(reqwest::Client::builder(), manifest).unwrap();
        assert_eq!(client.url(&Query::Manifest).unwrap().as_str(), manifest);
        let query = "/catalog/movie/a%2Fb/search=C%2B%2B.json".parse().unwrap();
        assert_eq!(
            client.url(&query).unwrap().as_str(),
            "https://example.org/a%2Fb/c%2520/catalog/movie/a%2Fb/search=C%2B%2B.json?k=a%26b&k=+"
        );
    }

    #[test]
    fn reject_invalid_installations() {
        for url in [
            "/manifest.json",
            "ftp://example.org/manifest.json",
            "https://example.org/not-manifest.json",
            "https://example.org/manifest.json#",
            "https://@example.org/manifest.json",
            "https://user@example.org/manifest.json",
            "https://:password@example.org/manifest.json",
        ] {
            assert!(matches!(
                Client::new(reqwest::Client::builder(), url),
                Err(ClientError::InvalidUrl)
            ));
        }
    }
}
