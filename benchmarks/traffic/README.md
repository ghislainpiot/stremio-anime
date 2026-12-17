# Observed episode requests

Use this development pack to check how an episode mapper handles requests
seen at one installation. The importer uses the guides available at
capture time. The logs do not contain a history of guide changes.

Each verified episode enters the pack once. Retries, repeated requests
on later days and additional catalog IDs for the same local episode
cannot give it more weight. The scorer uses the standard mapping metrics.
Run the curated mapping packs separately to test missing episodes and
difficult cases.

## Build a private pack

Run the commands from the workspace root in a development shell.
Keep the logs, cache, pack and reports private. The
inputs contain show names and episode numbers. Even the file names in
the cache can identify shows.

1. Create a private directory and get the two public files from the
   [grouping instructions](../grouping/README.md#rebuild-the-evaluation-packs).
   Put `db.jsonl` and `map.json` in that directory. The importer checks
   the pinned digests before it uses either file.

   ```bash
   umask 077
   mkdir -p target/anime-benchmark
   private=$(mktemp -d target/anime-benchmark/traffic.XXXXXXXX)
   ```

2. Select the same time range in both logs. Use the combined access log
   for the proxy that serves Streamline. Include each rotation once.
   The example uses Bash on a host with read access to the current log.
   Pass older rotations through `gzip -cdf` first if necessary.

   ```bash
   cargo build --locked -p benchmark-data
   target/debug/benchmark-data traffic \
     "$private/db.jsonl" "$private/map.json" "$private/cache" "$private/mapping-traffic" \
     --journal <(journalctl --no-pager -u stremio-streamline.service -o cat \
       --grep='stream_lookup_completed|playback_lookup_started|playback_ready') \
     --fetch < /var/log/nginx/access.log
   ```

   The default is offline. `--fetch` requests missing public series
   metadata from Cinemeta and AniZip by catalog ID. The sites can see the
   series IDs. No episode request, search text, playback link, viewer
   identifier or log record goes to either site. To rebuild offline, use
   the same logs and cache, omit `--fetch`, and choose a fresh output
   path with the same last directory name.

3. Check the import counts and exclusions in `audit.json` and the guide
   hashes in `sources.sha256`. The scorer reads only the manifest, inputs
   and judgments. Audit counts do not affect the pack fingerprint or scores.

   ```bash
   scripts/benchmark.sh --pack "$private/mapping-traffic"
   scripts/benchmark.sh --profile 20 --pack "$private/mapping-traffic" ./my-mapper
   ```

## Selection and evidence

The [log reader](../../crates/benchmark-data/src/traffic.rs) selects `GET /stream/series/<id>.json`
requests at the proxy. Require a service completion with the same decoded
video ID, UTC second and response status. This keeps direct calls out of
the sample. Empty responses and server errors remain eligible. Collapse
all requests for the same series, season and episode before lookup.
The audit includes separate counts for playback probes (`HEAD`) and
fetches (`GET`). These counts cannot establish viewer preferences.

The builder uses only IMDb series IDs with positive season
and episode numbers. Native requests already use local numbering.
Resolve the series through the pinned Fribb crosswalk. Exclude validation
and holdout works, their aliases and direct relations before fetching
guides. Use all numbered episodes from the linked TV and streaming guides
with a TVDB season. An announced guide can have no episodes.

Require the exact video ID and coordinates in Cinemeta. The TVDB episode
ID and the season and episode pair must each identify one AniZip entry.
Both must select the same entry. The sources can share upstream data.
Keep differing dates and local episode numbers. Reject unverified labels
instead of assuming the episode is absent. Streamline's own decisions
and response outcomes never determine the answer. If multiple IDs map
to the same local episode, keep the first in sorted catalog ID order.
