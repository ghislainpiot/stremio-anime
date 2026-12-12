use crate::{Error, Result};
use reqwest::{Url, header, redirect};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};
use tokio::task::spawn_blocking;
use tokio::{
    sync::Semaphore,
    time::{Instant, sleep_until, timeout},
};

pub(crate) fn root(mut url: Url) -> Result<Url> {
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(Error::InvalidInput);
    }
    url.set_path("/");
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

pub(crate) struct Transport {
    client: reqwest::Client,
    pending: Semaphore,
    active: Semaphore,
    interval: Duration,
    next: Mutex<Instant>,
}
impl Transport {
    pub(crate) fn new(limit: usize, interval: Duration) -> Result<Arc<Self>> {
        let client = reqwest::Client::builder()
            .redirect(redirect::Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .build()
            .map_err(|_| Error::Transport)?;
        Ok(Arc::new(Self {
            client,
            pending: Semaphore::new(32),
            active: Semaphore::new(limit),
            interval,
            next: Mutex::new(Instant::now()),
        }))
    }

    pub(crate) async fn get<T: Send + 'static>(
        &self,
        url: Url,
        parse: impl FnOnce(&[u8], &Url) -> Result<T> + Send + 'static,
    ) -> Result<(T, usize)> {
        self.fetch(url, false, parse).await
    }
    pub(crate) async fn fetch<T: Send + 'static>(
        &self,
        mut url: Url,
        metadata: bool,
        parse: impl FnOnce(&[u8], &Url) -> Result<T> + Send + 'static,
    ) -> Result<(T, usize)> {
        let _slot = self.pending.try_acquire().map_err(|_| Error::Busy)?;
        let start = Instant::now();
        let origin = url.origin();
        let limit = if metadata { 8 } else { 4 } * 1024 * 1024;
        let work = async {
            let mut redirects = 0;
            let bytes = loop {
                if url.origin() != origin || !url.username().is_empty() || url.password().is_some()
                {
                    return Err(Error::Origin);
                }
                let queued = Instant::now();
                let _permit = self.active.acquire().await.map_err(|_| Error::Busy)?;
                let admitted = Instant::now();
                let sending = loop {
                    let next = {
                        let mut gate = self.next.lock().expect("gate");
                        let now = Instant::now();
                        if *gate <= now {
                            *gate = now.checked_add(self.interval).ok_or(Error::InvalidInput)?;
                            break now;
                        }
                        *gate
                    };
                    if next - start >= Duration::from_secs(10) {
                        return Err(Error::RateLimited(
                            next.saturating_duration_since(Instant::now()),
                        ));
                    }
                    sleep_until(next).await;
                };
                let mut response = self
                    .client
                    .get(url.clone())
                    .send()
                    .await
                    .map_err(|_| Error::Transport)?;
                let status = response.status().as_u16();
                tracing::debug!(
                    event = "anime_provider.http",
                    status,
                    queue_ms = crate::ms(admitted - queued),
                    pace_ms = crate::ms(sending - admitted),
                    headers_ms = crate::ms(sending.elapsed())
                );
                match status {
                    404 | 410 => return Err(Error::Missing),
                    429 | 503 => {
                        let delay = response
                            .headers()
                            .get(header::RETRY_AFTER)
                            .and_then(|v| v.to_str().ok())
                            .and_then(retry_after)
                            .unwrap_or(Duration::from_secs(30));
                        tracing::debug!(
                            event = "anime_provider.backoff",
                            retry_after_ms = crate::ms(delay)
                        );
                        let mut next = self.next.lock().expect("gate");
                        *next = (*next).max(Instant::now().checked_add(delay).unwrap_or(*next));
                        return Err(Error::RateLimited(delay));
                    }
                    301 | 302 | 303 | 307 | 308 if redirects < 3 => {
                        redirects += 1;
                        url = response
                            .headers()
                            .get(header::LOCATION)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| url.join(v).ok())
                            .ok_or(Error::Origin)?;
                        continue;
                    }
                    200 => {}
                    _ => return Err(Error::Status(status)),
                }
                let mut body = Vec::new();
                while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
                    if chunk.len() > limit - body.len() {
                        return Err(Error::TooLarge);
                    }
                    body.extend_from_slice(&chunk);
                }
                tracing::debug!(
                    event = "anime_provider.body",
                    bytes = body.len(),
                    http_ms = crate::ms(sending.elapsed())
                );
                break body;
            };
            let size = bytes.len();
            let parsing = Instant::now();
            let result = if size >= 64 * 1024 || metadata {
                spawn_blocking(move || parse(&bytes, &url))
                    .await
                    .map_err(|_| Error::InvalidResponse)?
            } else {
                parse(&bytes, &url)
            };
            tracing::debug!(
                event = "anime_provider.parse",
                parse_ms = crate::ms(parsing.elapsed()),
                elapsed_ms = crate::ms(start.elapsed())
            );
            Ok((result?, size))
        };
        timeout(Duration::from_secs(10), work)
            .await
            .unwrap_or(Err(Error::Deadline))
    }
}

fn retry_after(value: &str) -> Option<Duration> {
    value.parse().ok().map(Duration::from_secs).or_else(|| {
        httpdate::parse_http_date(value)
            .ok()
            .map(|date| date.duration_since(SystemTime::now()).unwrap_or_default())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn overflow_is_rejected_before_io() {
        let http = Transport::new(1, Duration::ZERO).unwrap();
        let _full = http.pending.acquire_many(32).await.unwrap();
        let url = "http://127.0.0.1:1/".parse().unwrap();
        assert_eq!(http.get(url, |_, _| Ok(())).await, Err(Error::Busy));
    }
}
