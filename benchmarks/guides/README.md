# Curate episode mapping cases

The [validation](../mapping-validation/README.md) and
[holdout](../mapping-holdout/README.md) packs use public guide metadata.
The task maps one TVmaze season and episode to a local episode. The
number can restart in a new part or continue across multiple TV seasons.
The available guides define the scope of each request. A missing episode
can still exist in a different guide.

We selected these requests to test specific failure modes. Their relative
frequency does not estimate how often these problems occur in use.
All episodes, names and dates come from the sources. We choose which
complete guides to supply together. We do not delete individual candidates
to make an absence.

## Review a case

Use [validation.tsv](validation.tsv) or [holdout.tsv](holdout.tsv) for
review only. These files contain answer information. Give a matcher only
the public input stream from the scorer.

| Column | Meaning |
| --- | --- |
| `group` | Franchise. Keep all related shows and parts in one split. |
| `guides` | AniList IDs of the complete AniZip guides to supply. |
| `reference` | AniList ID of the guide that contains the requested episode. |
| `season`, `episodes` | TVmaze season and one or more episode numbers. |
| `offset` | Add this signed integer to the TVmaze number to get the reference guide number. |

1. Locate the TVmaze series with the TVDB show ID from the reference.
   Read both episode lists. Check the series, story arc and part boundaries.
   Record the offset by hand. Use another row when the offset changes.
2. Confirm the episode independently of its date and position. Require
   a unique match between the TVmaze title and the English AniZip title in
   the reference and supplied guides together. Apply Unicode NFKC, fold
   case and keep letters and digits. The TVmaze title must also be unique
   in the complete TVmaze episode list.
3. Confirm at least one adjacent episode in the same season and guide at
   the same offset. For this second check only, ignore a leading
   `The ` in either title. For example, the guides disagree on this article
   in the title before the Fate/Apocrypha finale. TVmaze and AniZip can
   share upstream data. The show ID alone cannot establish an episode match.
4. Check the public evidence. Omit a case if the title is the only way
   to identify the episode. Review release calendars when dates conflict.
   A shared date alone does not establish ambiguity. We found no verified
   cases with indistinguishable choices for these packs.
5. Supply all numbered episodes in each listed guide, including any recaps
   with a regular episode number. Exclude nonnumeric keys such as specials.
   Each guide must have the full sequence from 1 to `episodeCount` and
   an English title for each episode so the uniqueness check is complete.
   If the reference is outside the supplied set, the builder verifies that
   none of the supplied episodes has its title. This gives a `no_match`.
   Otherwise the unique reference item gives a `pick`.
6. Use each public show, season and episode number only once in a split.
   Repeating a request with fewer guides can reveal an absence to a batch
   matcher. The builder checks that each show and each set of supplied
   guides has both matches and absences. Compare the episode numbers and
   candidate counts across outcomes when you change the selection.

The request retains the TVmaze show name, season, episode number and
`airdate`. A candidate retains the AniZip English show name, or the Japanese
name if English is absent, and its local number. It uses the mapped
`airDate` field. An absent mapped date becomes JSON `null`. AniZip also
has a separate `airdate` field. Substitution would mix two schedules.
The public inputs omit episode titles and source IDs.

IDs use the first 12 lowercase hexadecimal digits of SHA-256 over UTF-8.
Use `anilist-{id}-local-{number}` for a candidate. Use
`tvmaze-episode-{episode_id}-guide-{ids}` for a request. Join the supplied
AniList IDs in ascending numeric order with hyphens. Write decimal numbers
without leading zeros. Sort requests and candidate lists by opaque ID.

## Rebuild a pack

Run the [builder](../../crates/benchmark-data/src/episodes.rs) from the
repository root. Select an empty output directory. To download
the public metadata, use a separate cache outside the repository.

```sh
cache=$(mktemp -d)
out=$(mktemp -d)
cargo run --locked -p benchmark-data -- guides validation "$cache" "$out" --fetch
cargo run --locked -p anime-benchmark -- validate "$out/mapping-validation"
```

Omit `--fetch` to rebuild from captured responses without network access.
The cache uses `anilist-{id}.json`, `lookup-{tvdb_id}.json` and
`episodes-{tvmaze_show_id}.json`. Only missing files trigger requests.
The builder pauses between requests and backs off on HTTP 429.
Use `holdout` for a separate integrity review of the reserved pack.

Compare `sources.sha256`, `manifest.json` and both JSON Lines files with
the frozen pack. Source hashes cover the original response bodies. The
public APIs can change. Exact reproduction requires the original bodies.
Keep the old pack for comparison. Review any source changes and pass a
new `--revision` when publishing a replacement. The builder requires
number offsets, missing candidate dates, confirmed matches with no date
within a day, and absences with a date within a day in each split.

## Sources

We captured [TVmaze](https://www.tvmaze.com/api#licensing) and
[AniZip](https://api.ani.zip/mappings?anilist_id=108631) on
14 December 2026 UTC. The selected and reformatted TVmaze data retain
the [CC BY-SA 4.0 license](https://creativecommons.org/licenses/by-sa/4.0/).
The ID after AniZip in a judgment is the AniList ID. Each pack includes
response hashes and source URLs. Raw API responses, images and summaries
stay outside the packs. Scoring requires no network access.
