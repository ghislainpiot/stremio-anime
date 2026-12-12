# anime-providers

Create one client per source in Tokio and clone it across requests. Clones share
the connection pool, request limits and Moka caches. Each call takes a
`Request` with an absolute deadline. Reuse the request across steps to limit
their total time.

## Read releases

The [example](examples/releases.rs) reads the same resource twice. It prints
counts and age to stdout and JSON events to stderr. These commands contact
the public providers. They do not submit transfers.

```sh
devenv shell -- cargo run -p anime-providers --example releases -- subsplease sousou-no-frieren
devenv shell -- cargo run -p anime-providers --example releases -- animetosho 17617
```

- **SubsPlease** — Use `series` to get aliases by slug. Parse a known slug
  with `str::parse`. Both `show` and `inventory` use the same show page.
  Select a download from an episode or batch. Keep labels such as `12.5`
  intact. `batches: None` means batch data was absent or unusable.
- **Anime Tosho** — Give `releases` an AniDB anime ID and an optional AniDB
  episode ID. Check each row for missing IDs. Use `next` for another page or
  `scan` to deduplicate up to ten pages. Restart on `ExpiredCursor`. Check
  `Stop` and `rejected` before interpreting coverage. An exact query can
  omit season batches.
- Call `detail` with a feed row to check its identity. Use `verified_files`
  for the complete v1 torrent paths. `Verified::evidence` associates language
  information by unique exact path. If the feed omits the torrent root,
  every relative path must match exactly once.
- Clone the selected magnet for [debrid](../debrid/README.md). Use
  [anime-playback](../anime-playback/README.md) with the account's file IDs.
  A verified path alone does not imply that a file is available.

## Freshness and recovery

A read returns an immutable shared value, its age and freshness. Stale listings
can return immediately while a bounded refresh runs. Use `request.fresh()`
before selection to require current data. Call `stop` to cancel scheduled
refreshes across clones. The caller owns explicit archive loads and crawls.

| Resource | Fresh for | Expires after |
| --- | ---: | ---: |
| SubsPlease listing | 15 min | 6 h |
| Show page or direct Anime Tosho series | 6 h | 24 h |
| Inventory or feed page | 2 min | 10 min |
| Torrent detail | 1 h | 1 h |
| Verified paths | 24 h | 24 h |
| Anime Tosho archive | 24 h | 7 days |

Valid empty release lists and confirmed missing shows or details expire after
30 seconds. A failed refresh preserves the last success time. Moka estimates
weight from decoded response size with a 1 KiB minimum. The combined target
is 32 MiB per provider, separate from active requests and archive memory.

For an optional local series index, call `load_archive(path)` at startup.
Schedule `refresh_archive(path)` daily in a separate task. Use a writable
directory. A failed crawl leaves the old snapshot intact. A write failure
returns a storage error but keeps the completed in-memory snapshot.
Direct reads work without an archive.

## Diagnostics

Enable INFO for `anime_providers`. Each lookup emits `anime_provider.operation`
with counts, age, elapsed time, cache hits, loads and stale reads. A scan emits
one lookup per requested page. Use DEBUG to link a read to its original
`fetch_id` and distinguish queue, pacing, HTTP and parse time. TRACE adds
eviction reasons. Limit verbose logging to this crate to avoid third-party
request logs. Tests use local fixtures and loopback servers.
