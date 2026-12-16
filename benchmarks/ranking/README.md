# Release ranking

Rank four to six releases of the same episode. The 40 development cases
use 72 distinct video files from 39 real batches. The byte counts and
track evidence come from source metadata. We chose the policies to test
trade-offs. They do not describe user behavior or live availability.

## Policy

1. Exclude any file larger than `max_bytes`. The cap includes equality.
2. If `audio` is set, require a confirmed track in that language. A null
   audio list cannot meet a language requirement. Without a requirement,
   an unknown language does not disqualify a file.
3. For `prefer: size`, rank smaller files first. For
   `prefer: resolution`, rank larger measured video heights first. Put
   unknown heights after all known heights. When every eligible height
   is unknown, all eligible files tie.
4. Return all eligible IDs in preference order. Return an empty list
   when no file qualifies. Do not repeat an ID.

Revision 2 keeps the same [inputs](inputs.jsonl) and winners. Each
[judgment](judgments.jsonl) lists all eligible IDs in `tiers`, best first.
IDs in one tier tie. An ID in `forbidden` is a violation anywhere in the
list. Six cases have no eligible file. Of the remaining 34 cases, 11
have multiple best answers. There are 89 eligible positions and 70
strictly ordered pairs across the pack. A missing ID loses credit for
every pair that requires it. A reversed tie costs nothing.

## Sample

Each franchise has five cases over two episodes. Reuse the same candidates
across policies for each episode. Candidate order varies by case. Keep the
franchise together when splitting the data.

| Franchise | Episodes | Candidates per episode |
| --- | --- | --- |
| Blue Exorcist | S1 E1, 13 | 5, 4 |
| Bungo Stray Dogs | S1 E2, 12 | 5, 5 |
| Demon Slayer | S1 E1, 26 | 4, 4 |
| Frieren | S1 E2, 9 | 5, 5 |
| Fruits Basket (2019) | S1 E1, 25 | 5, 6 |
| Mushi-Shi | S1 E1, 26 | 4, 4 |
| Natsume's Book of Friends | S1 E1, 9 | 4, 4 |
| Re:Zero | S2 E1, 14 | 4, 4 |

These are fixed selections from a larger release catalog. For example,
the Fruits Basket premiere uses five files with no measured heights. Blue
Exorcist E13 and Natsume E9 have complete observations. Two cases use an
exact file size as the cap to test the inclusive boundary.

## Evidence

[sources.json](sources.json) links each candidate ID to its original path
and public Anime Tosho release ID. It includes the SHA-256 digests of the
detail and v1 metadata captures. We collected the v1 metadata on 2026-12-14.
The scoring inputs omit source names, links and file paths.

1. Check the release ID in the [Anime Tosho detail endpoint](https://feed.animetosho.net/json?show=torrent&id=687355).
   Use the [provider client](../../crates/anime-providers/README.md) to
   verify the v1 info dictionary against the release hash. Read the
   original `length` in bytes at the given file path. Check the season
   directory, episode label and neighboring entries to confirm the target.
2. Match the exact path in the file report, allowing the report to omit
   the torrent root. Check that the file size agrees. A null
   `source_file_id` means there was no matching detail row. Keep the
   verified byte count and mark the height and audio as unknown.
3. Use only the matched file's MediaInfo. Read the video `Height` in pixels
   and the language labels of non-commentary audio tracks. Deduplicate and
   sort the language codes. English, French and Japanese use `en`, `fr`
   and `ja`. Keep unknown observations null, even when a filename claims
   a resolution or language. Of 72 files, 43 have measured heights and
   42 have explicit audio language evidence.

To reproduce an ID, join the following fields with a NUL byte in UTF-8.
Take the first 16 lowercase hexadecimal digits of SHA-256. Use decimal
numbers without leading zeros.

- For a candidate, use the release ID and complete path.
- For a case, use the franchise key in `group`, season, episode and compact
  policy JSON with sorted keys.
- Sort the candidates by the digest of the case ID and candidate ID.
  Sort the JSONL records by case ID.

## New evaluation cases

The new packs use the same policy and complete-list scoring as revision 2.
The [validation set](../ranking-validation) covers 131 episodes from
eight franchises. The [holdout](../ranking-holdout) covers 132 episodes
from eight other franchises. Each episode has three to five candidate
files and two policies. Reports count the policies as separate cases.
They share evidence. They cannot count as independent viewers or episodes.

| Split | Batches | Files | Known height | Known audio | Requests |
| --- | ---: | ---: | ---: | ---: | ---: |
| Validation | 38 | 606 | 271 | 247 | 262 |
| Holdout | 32 | 510 | 353 | 313 | 264 |

We used the first season or first part of a series. We chose batches
with common episodes, different file sizes and different levels of track
evidence. One policy sets a 2 GB cap and alternates size and resolution.
The second rotates among five conditions. These include Japanese or
English track requirements, a lower cap and an exact byte boundary.
Caps are in decimal bytes. The [builder](../inventory/ranking.py) specifies
the rotation. The rules are fixed before testing any program.

These scores measure compliance with a declared preference policy.
A perfect score cannot establish what a viewer prefers. The data contain
no account state, cache status or playback observations.

## Rebuild the evaluation packs

Use the checked-in [validation](../ranking-validation/sources.jsonl) and
[holdout](../ranking-holdout/sources.jsonl) observations for offline replay.

```sh
out=$(mktemp -d)
python3 -B benchmarks/inventory/ranking.py "$out"
for pack in ranking-validation ranking-holdout
do
    for file in inputs.jsonl judgments.jsonl manifest.json
    do
        cmp "$out/$pack/$file" "benchmarks/$pack/$file"
    done
done
```

We captured batch metadata on 14 December 2026 UTC. Each source row
includes the release ID, a reviewed episode marker and range, the two
capture digests and the original file paths. The marker must select one
file per episode. Check the folder and the neighboring titles when you add
a marker. The builder verifies the byte lengths and uses only the matched
file's MediaInfo for height and audio. It ignores commentary tracks.
German, Spanish and Portuguese use `de`, `es` and `pt`.

For a source audit, install the [capture dependencies](../inventory/README.md#add-a-batch)
and add `--archive DIR` to the command. Use `release-<id>.json` and
`meta-<id>.bencode` for each batch. Use `--fetch` to check the live
metadata instead. A changed upstream response fails the digest check.
Inspect the differences before updating a pack. No media is required.
