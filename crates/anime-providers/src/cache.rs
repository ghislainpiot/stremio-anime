//! Moka handles eviction and synchronization. Only resources with a stale
//! window need a conditional replacement while the old value remains readable.
use crate::{Error, Freshness, Policy, Read, Result, id};
use moka::{Expiry, future::Cache, ops::compute::Op};
use std::mem;
use std::{
    hash::Hash,
    sync::{Arc, Mutex},
    time::{Duration, Instant as StdInstant},
};
use tokio::{task::JoinSet, time::Instant};
use tracing::Instrument;

const SHORT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(crate) struct Refreshes(Mutex<JoinSet<()>>);
impl Refreshes {
    fn schedule(&self, task: impl Future<Output = ()> + Send + 'static) {
        let mut jobs = self.0.lock().expect("refresh tasks");
        while jobs.try_join_next().is_some() {}
        if jobs.len() < 4 {
            jobs.spawn(task.in_current_span());
            crate::record(|a| a.refreshes += 1);
        }
    }
    pub(crate) async fn stop(&self) {
        let mut jobs = mem::take(&mut *self.0.lock().expect("refresh tasks"));
        jobs.shutdown().await;
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Kind {
    Listing,
    Show,
    Inventory,
    Series,
    Page,
    Detail,
    Verified,
}

struct Loaded<V> {
    value: Result<Arc<V>>,
    fetched: Instant,
    ttl: Duration,
    weight: u32,
    fetch_id: u64,
}
struct Lifetime;
impl<K, V> Expiry<K, Arc<Loaded<V>>> for Lifetime {
    fn expire_after_create(&self, _: &K, v: &Arc<Loaded<V>>, _: StdInstant) -> Option<Duration> {
        Some(v.ttl)
    }
    fn expire_after_update(
        &self,
        _: &K,
        v: &Arc<Loaded<V>>,
        _: StdInstant,
        _: Option<Duration>,
    ) -> Option<Duration> {
        Some(v.ttl)
    }
}

pub(crate) struct Resource<K, V> {
    name: Kind,
    values: Cache<K, Arc<Loaded<V>>>,
    cooldown: Cache<K, Error>,
    fresh: Duration,
    hard: Duration,
}

impl<K: Hash + Eq + Clone + Send + Sync + 'static, V: Send + Sync + 'static> Resource<K, V> {
    pub(crate) fn new(name: Kind, mib: u64, fresh: u64, hard: u64) -> Arc<Self> {
        let values = Cache::builder()
            .max_capacity(mib * 1024 * 1024)
            .weigher(|_: &K, v: &Arc<Loaded<V>>| v.weight)
            .expire_after(Lifetime)
            .eviction_listener(move |_, _, cause| {
                tracing::trace!(event = "anime_provider.eviction", resource = ?name, ?cause)
            })
            .build();
        Arc::new(Self {
            name,
            values,
            cooldown: Cache::builder()
                .max_capacity(256)
                .time_to_live(SHORT)
                .build(),
            fresh: Duration::from_secs(fresh),
            hard: Duration::from_secs(hard),
        })
    }

    pub(crate) async fn peek(&self, key: &K) -> Option<Read<V>> {
        let v = self.values.get(key).await?;
        self.read_value(&v, Instant::now()).ok()
    }
    pub(crate) async fn read<F>(
        self: &Arc<Self>,
        key: K,
        policy: Policy,
        jobs: &Refreshes,
        load: F,
        empty: fn(&V) -> bool,
    ) -> Result<Read<V>>
    where
        F: Future<Output = Result<(V, usize)>> + Send + 'static,
    {
        let started = Instant::now();
        if let Some(v) = self.values.get(&key).await {
            let age = v.fetched.elapsed();
            if age < v.ttl {
                if age < self.fresh {
                    crate::record(|a| a.hits += 1);
                    return self.read_value(&v, started);
                }
                if policy == Policy::AllowStale {
                    crate::record(|a| a.stale += 1);
                    let resource = Arc::clone(self);
                    jobs.schedule(async move {
                        let _ = Box::pin(resource.replace(key, load, empty)).await;
                    });
                    return self.read_value(&v, started);
                }
            }
        }
        let loaded = if self.fresh == self.hard {
            Box::pin(self.values.try_get_with(key, self.fetch(load, empty)))
                .await
                .map_err(|e| *e)?
        } else {
            Box::pin(self.replace(key, load, empty)).await?
        };
        self.read_value(&loaded, started)
    }
    fn read_value(&self, v: &Loaded<V>, start: Instant) -> Result<Read<V>> {
        let age = v.fetched.elapsed();
        let freshness = if age < self.fresh {
            Freshness::Fresh
        } else {
            Freshness::Stale
        };
        tracing::debug!(
            event = "anime_provider.read",
            resource = ?self.name,
            fetch_id = v.fetch_id,
            ?freshness,
            age_ms = crate::ms(age),
            read_ms = crate::ms(start.elapsed())
        );
        if age >= v.ttl {
            return Err(Error::Deadline);
        }
        Ok(Read {
            value: v.value.clone()?,
            age,
            freshness,
        })
    }

    async fn replace(
        &self,
        key: K,
        load: impl Future<Output = Result<(V, usize)>>,
        empty: fn(&V) -> bool,
    ) -> Result<Arc<Loaded<V>>> {
        let result = self
            .values
            .entry(key.clone())
            .and_try_compute_with(|current| async move {
                if current
                    .is_some_and(|e| e.value().fetched.elapsed() < self.fresh.min(e.value().ttl))
                {
                    return Ok(Op::Nop);
                }
                if let Some(error) = self.cooldown.get(&key).await {
                    return Err(error);
                }
                match self.fetch(load, empty).await {
                    Ok(value) => Ok(Op::Put(value)),
                    Err(error) => {
                        if error != Error::Busy {
                            self.cooldown.insert(key, error).await;
                        }
                        Err(error)
                    }
                }
            })
            .await?;
        Ok(result.into_entry().expect("put or retain").into_value())
    }

    async fn fetch(
        &self,
        load: impl Future<Output = Result<(V, usize)>>,
        empty: fn(&V) -> bool,
    ) -> Result<Arc<Loaded<V>>> {
        crate::record(|a| a.loads += 1);
        let fetch_id = id();
        let result = load
            .instrument(tracing::debug_span!(
                "fetch",
                resource = ?self.name,
                fetch_id
            ))
            .await;
        let (value, size, ttl) = match result {
            Ok((data, size)) => {
                let ttl = if empty(&data) { SHORT } else { self.hard };
                (Ok(Arc::new(data)), size, ttl)
            }
            Err(Error::Missing)
                if matches!(self.name, Kind::Show | Kind::Detail | Kind::Series) =>
            {
                (Err(Error::Missing), 0, SHORT)
            }
            Err(error) => {
                tracing::warn!(
                    event = "anime_provider.failed",
                    resource = ?self.name,
                    fetch_id,
                    ?error
                );
                return Err(error);
            }
        };
        // Decoded response size approximates heap use. Charge small keys a minimum.
        let weight = u32::try_from(size.max(1024)).unwrap_or(u32::MAX);
        Ok(Arc::new(Loaded {
            value,
            fetched: Instant::now(),
            ttl,
            weight,
            fetch_id,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future,
        sync::atomic::{AtomicUsize, Ordering},
    };
    use tokio::{
        sync::oneshot,
        time::{advance, timeout},
    };

    #[tokio::test(start_paused = true)]
    async fn stale_refresh_is_shared_and_a_failure_cannot_extend_the_hard_age() {
        let cache = Resource::new(Kind::Inventory, 1, 120, 600);
        let jobs = Refreshes::default();
        cache
            .read(1, Policy::AllowStale, &jobs, async { Ok((1, 20)) }, |_| {
                false
            })
            .await
            .unwrap();
        advance(Duration::from_secs(121)).await;
        let (started, wait) = oneshot::channel();
        let (release, go) = oneshot::channel();
        let stale = cache
            .read(
                1,
                Policy::AllowStale,
                &jobs,
                async move {
                    started.send(()).unwrap();
                    go.await.unwrap();
                    Err(Error::Transport)
                },
                |_| false,
            )
            .await
            .unwrap();
        assert_eq!(stale.freshness, Freshness::Stale);
        wait.await.unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        for _ in 0..32 {
            let n = calls.clone();
            let result = cache
                .read(
                    1,
                    Policy::AllowStale,
                    &jobs,
                    async move {
                        n.fetch_add(1, Ordering::Relaxed);
                        Ok((2, 20))
                    },
                    |_| false,
                )
                .await
                .unwrap();
            assert_eq!(*result.value, 1);
        }
        release.send(()).unwrap();
        let fresh = cache
            .read(
                1,
                Policy::RequireFresh,
                &jobs,
                async { Ok((3, 20)) },
                |_| false,
            )
            .await;
        assert!(matches!(fresh, Err(Error::Transport)));
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        assert_eq!(cache.peek(&1).await.unwrap().age, Duration::from_secs(121));
        advance(Duration::from_secs(479)).await;
        assert!(cache.peek(&1).await.is_none());
        // Moka has its own clock. Explicitly expire the cooldown.
        cache.cooldown.invalidate(&1).await;
        let latest = cache
            .read(
                1,
                Policy::RequireFresh,
                &jobs,
                async { Ok((4, 20)) },
                |_| false,
            )
            .await
            .unwrap();
        assert_eq!(*latest.value, 4);
        jobs.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn caller_timeout_releases_the_key_and_leaves_other_keys_readable() {
        let cache = Resource::new(Kind::Page, 1, 120, 600);
        let jobs = Refreshes::default();
        cache
            .read(2, Policy::AllowStale, &jobs, async { Ok((22, 20)) }, |_| {
                false
            })
            .await
            .unwrap();
        let (tx, rx) = oneshot::channel();
        let slow = cache.read(
            1,
            Policy::AllowStale,
            &jobs,
            async move {
                tx.send(()).unwrap();
                future::pending().await
            },
            |_| false,
        );
        let other = async {
            rx.await.unwrap();
            assert_eq!(*cache.peek(&2).await.unwrap().value, 22);
            cache
                .read(
                    1,
                    Policy::RequireFresh,
                    &jobs,
                    async { Ok((11, 20)) },
                    |_| false,
                )
                .await
                .unwrap()
        };
        let start = Instant::now();
        let (expired, read) = tokio::join!(timeout(Duration::from_millis(100), slow), other);
        assert!(expired.is_err());
        assert_eq!(start.elapsed(), Duration::from_millis(100));
        assert_eq!(*read.value, 11);
    }

    #[tokio::test]
    async fn settled_cache_respects_weight_not_only_entry_count() {
        let resource = Resource::new(Kind::Inventory, 1, 120, 600);
        let jobs = Refreshes::default();
        for key in 0..32 {
            resource
                .read(
                    key,
                    Policy::AllowStale,
                    &jobs,
                    async { Ok((1, 65536)) },
                    |_| false,
                )
                .await
                .unwrap();
        }
        resource.values.run_pending_tasks().await;
        assert!((1..=16).contains(&resource.values.entry_count()));
        assert!(resource.values.weighted_size() <= 1024 * 1024);
    }
}
