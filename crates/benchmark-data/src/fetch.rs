//! Network access is explicit. Rebuilds can instead read the original response bytes.
use crate::pack;
use anyhow::{Context, Result, ensure};
use reqwest::{StatusCode, blocking::Client, header, redirect::Policy};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::Path,
    thread,
    time::Duration,
};

pub(crate) struct Http {
    client: Client,
    delay: Duration,
    limit: u64,
}
impl Http {
    pub(crate) fn catalog() -> Result<Self> {
        Self::new(
            "Anime-search-dataset/1.0 (title audit)",
            2000,
            90,
            128,
            Policy::limited(8),
        )
    }
    pub(crate) fn inventory() -> Result<Self> {
        Self::new(
            "stremio-anime benchmark data collection",
            1500,
            35,
            8,
            Policy::none(),
        )
    }
    fn new(agent: &str, delay: u64, timeout: u64, limit_mb: u64, policy: Policy) -> Result<Self> {
        let client = Client::builder()
            .user_agent(agent)
            .https_only(true)
            .redirect(policy)
            .timeout(Duration::from_secs(timeout))
            .build()?;
        Ok(Self {
            client,
            delay: Duration::from_millis(delay),
            limit: limit_mb * 1024 * 1024,
        })
    }
    pub(crate) fn download(&self, url: &str, post: Option<&Value>) -> Result<Vec<u8>> {
        for attempt in 1..=3 {
            thread::sleep(self.delay);
            let request = match post {
                Some(body) => self
                    .client
                    .post(url)
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ACCEPT, "application/json")
                    .body(serde_json::to_vec(body)?),
                None => self.client.get(url),
            };
            let response = request.send()?;
            if response.status() == StatusCode::TOO_MANY_REQUESTS && attempt < 3 {
                let seconds = response
                    .headers()
                    .get(header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok()?.parse().ok())
                    .unwrap_or(10);
                thread::sleep(Duration::from_secs(seconds));
                continue;
            }
            ensure!(
                response.status().is_success(),
                "metadata request returned {}",
                response.status()
            );
            let mut bytes = Vec::new();
            response.take(self.limit + 1).read_to_end(&mut bytes)?;
            ensure!(
                u64::try_from(bytes.len())? <= self.limit,
                "capture exceeds size limit"
            );
            return Ok(bytes);
        }
        unreachable!("the final HTTP attempt returns a response or an error")
    }
}

pub(crate) struct Cache<'a> {
    root: &'a Path,
    http: Option<Http>,
    hashes: BTreeMap<String, String>,
}
impl<'a> Cache<'a> {
    pub(crate) fn new(root: &'a Path, fetch: bool) -> Result<Self> {
        let http = if fetch {
            if !root.exists() {
                pack::new_dir(root)?;
            }
            Some(Http::new(
                "stremio-anime benchmark data collection",
                1000,
                30,
                32,
                Policy::limited(8),
            )?)
        } else {
            None
        };
        Ok(Self {
            root,
            http,
            hashes: BTreeMap::new(),
        })
    }
    pub(crate) fn json<T: DeserializeOwned>(&mut self, name: &str, url: &str) -> Result<T> {
        let file = self.root.join(format!("{name}.json"));
        let (raw, downloaded) = match &self.http {
            Some(http) if !file.try_exists()? => (http.download(url, None)?, true),
            _ => (pack::read(&file)?, false),
        };
        let decoded =
            serde_json::from_slice(&raw).with_context(|| format!("decode {}", file.display()))?;
        if downloaded {
            // A cache path can identify a series from a private request.
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options.open(&file)?.write_all(&raw)?;
        }
        self.hashes.insert(url.to_owned(), pack::sha(&raw));
        Ok(decoded)
    }
    pub(crate) fn save(&self, dir: &Path) -> Result<()> {
        let rows: String = self
            .hashes
            .iter()
            .map(|(url, hash)| format!("{hash}  {url}\n"))
            .collect();
        fs::write(dir.join("sources.sha256"), rows)?;
        Ok(())
    }
}
