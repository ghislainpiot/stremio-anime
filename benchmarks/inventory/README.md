# Review file inventories

The [validation](../files-validation/README.md) and
[holdout](../files-holdout/README.md) packs use real release metadata.
The requests are curated. We chose completed batches with distinct file
conventions, including partial volumes and multi-season collections.
The sets have separate franchises. They are not a random sample of viewers.

## Rebuild offline

Run these commands from the repository root in a development shell.
The tool rebuilds each pack in a temporary directory. It compares the
five generated files byte for byte. No model or service runs.

```sh
cargo run --locked -p benchmark-data -- files validation
cargo run --locked -p benchmark-data -- files holdout
cargo run --locked -p anime-benchmark -- validate \
  benchmarks/files benchmarks/files-validation benchmarks/files-holdout
```

[The builder](../../crates/benchmark-data/src/inventory/mod.rs) reads the
frozen inventories and source records. The [validation](validation.jsonl)
and [holdout](holdout.jsonl) reviews specify the target and evidence for
each decision. Each path fragment must identify
exactly one file. A pick needs one matching video. Ambiguity needs at
least two distinct videos. A known episode absence has a witness in a
second release of that franchise. Review the whole batch to rule out
other numbering or naming conventions before accepting an absence.

The 57 `title-check` requests also use the English episode title from
AniZip. After case folding and removal of non-alphanumeric characters,
one filename must contain that title. The label and guide must both
identify the same season 1 episode. The reviewed titles are in
`sources.json`. The file and request IDs follow the
[development pack rules](../files/README.md#evidence-and-reproduction).

## Check the original evidence

Each source record gives the Anime Tosho release ID, AniDB, AniList and
MyAnimeList IDs, capture date and SHA-256 digests. The IDs refer to the
work assigned to the batch by the feed. A batch can also contain sequels.
The [capture tool](../../crates/benchmark-data/src/inventory/capture.rs)
checks that the [AniZip guide](https://api.ani.zip/mappings?mal_id=47917)
and the [Anime Tosho detail](https://feed.animetosho.net/json?show=torrent&id=408442)
refer to the same AniDB ID. It accepts only public HTTPS metadata from
the Anime Tosho storage host.

For all 67 batches, the v1 metadata supplied the file paths. We also
verified these paths with the [provider client](../../crates/anime-providers/README.md).
The capture tool rejects changed bencoding, a different v1 info hash,
duplicate paths, inconsistent file counts, sizes or piece counts. It
checks all reported path and size pairs, with or without the common
root. The feed reported all files in 40 batches and none in 26.
Release 594808 reported 25 of 85 files. All 85 remain in the inventory.
Only metadata was accessed.

## Add a batch

1. Reserve the franchise across all tasks. Inspect the public feed for a
   complete inventory that tests a useful distinction. Keep a new release
   of an existing franchise in its assigned split.
2. Run the Rust capture tool. The example fetches one
   existing validation release by MyAnimeList ID and release ID. Use a
   new release ID for an addition. Run one capture process at a time.
   It spaces requests by at least 1.5 seconds. Keep the JSONL outside
   the repository while you review the paths and titles.

```sh
out=$(mktemp -d)
cargo run --locked -p benchmark-data -- capture --fetch 47917 408442 > "$out/captures.jsonl"
```

3. To check a local archive instead, replace `--fetch` with
   `--archive DIR`. The archive needs `guide-<mal>.json`,
   `release-<release>.json` and `meta-<release>.bencode`. Preserve the
   original UTC modification date of the detail file. Live feed fields
   can change. Inspect the differences before accepting a new digest.
4. Read every directory, sidecar and extra. Add one JSON line per release
   to the review file. Each row has a `release`, a franchise `group`,
   optional space-separated `tags` and a list of `requests`. Choose a
   `kind` for each request.

   - `episodes` uses `numbers`, optional `season`, `markers` and a `reason`.
     Use one marker for a pick and multiple distinct markers for ambiguity.
     The builder replaces `{n}` with the episode number and `{n:02}` with
     the same number padded to at least two digits.
   - `titles` checks the guide titles at `numbers` against the filenames.
     Use `label` to override the default `S01E{n:02}`.
   - `path` uses a unique `marker` to select the full path. Set `basename`
     to true to omit the folder.

   For an absent episode or path, set `source` to the release ID of a
   second batch in the same franchise that contains the requested file.
5. Write a new revision under the temporary directory. Compare the files
   with the previous revision. Check all splits together before replacing
   any pack. Keep raw responses, links and account data out of the pack.

```sh
cargo run --locked -p benchmark-data -- files validation --revision 2 \
  --captures "$out/captures.jsonl" --output "$out"
cargo run --locked -p anime-benchmark -- validate \
  benchmarks/files "$out/files-validation" benchmarks/files-holdout
```
