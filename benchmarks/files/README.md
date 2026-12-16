# File matching

Choose one video in the supplied inventory. This development pack has 174
requests for 22 real batches across 10 franchises. The inventories contain
993 paths. We constructed the requests from release labels, file paths and
episode guides. They do not measure the frequency of viewer requests.

| Expected answer | Cases | Rule |
| --- | ---: | --- |
| `pick` | 120 | One video fits the target. Return its ID from this inventory. |
| `no_match` | 23 | The supplied inventory rules out a match. |
| `uncertain` | 31 | Multiple videos fit and the target lacks information to choose one. |

## Target rules

- **Path.** Prefer the exact path. A basename can identify a unique video.
  Do not switch to an equivalent file from another release. An NFO file
  cannot satisfy a video request.
- **Episode.** Use the numbering in this release. Keep an explicit season
  constraint. With no season, consider all matching episode labels. One
  Piece uses four-digit absolute numbers. SubsPlease uses suffixes such as
  `v3` for revisions. Resolution, checksum, opening and ending credits
  cannot identify an episode on their own.
- **Ambiguity.** Different seasons, works and cuts can share an episode
  number. Re:Zero release 337183 even has two versions of S01E11 and a
  separate S01E11.5. The season and integer episode alone cannot identify
  the cut. The exact path can.

The task starts after any external episode mapping. For example, Bungo
Stray Dogs release 570501 restarts numbering at each season. Use its
`S02E01` label even if another guide calls this episode 13 of season 1.

Release [420614](https://feed.animetosho.net/json?show=torrent&id=420614)
has three `ED.mkv` files and two `OP Episode 02.mkv` files in different
season folders. The `duplicate-basename` cases ask for these credit videos
with and without the directory. The separate S2E2 request targets the
full episode. MediaInfo lists 24 min 11 s for the episode and 1 min 32 s
for the opening.

## Evidence and reproduction

[sources.json](sources.json) maps opaque inventory IDs to Anime Tosho
release IDs. It records capture dates and SHA-256 digests of source
responses. We captured the v1 metadata on 2026-12-14. To review a case,
join [inputs.jsonl](inputs.jsonl) to [judgments.jsonl](judgments.jsonl)
by case ID and to [inventories.jsonl](inventories.jsonl) by inventory ID.
Each judgment gives a reason. Keep judgments and source records separate
from the program under test.

1. Use the release ID in the [Anime Tosho detail endpoint](https://feed.animetosho.net/json?show=torrent&id=687355).
   Check the release identity, file count and deletion status. Preserve the
   complete inventory, including directories, sidecars and extras.
2. For 21 batches, the [provider client](../../crates/anime-providers/README.md)
   checked the original v1 info dictionary against the release hash with
   `verified_files`. The `verified` cases use those complete paths. Six
   detail responses had empty file lists despite having valid v1 metadata.
   Where the detail listed files, every relative path matched the metadata.
3. Frieren release 609815 had no metadata URL. Its five `reported` cases
   use all 28 names reported by Anime Tosho. The null metadata digest
   identifies this exception. No media or account data was accessed.
4. Check guide references with the AniList ID in the
   [AniZip mapping endpoint](https://api.ani.zip/mappings?anilist_id=154587).
   For the 50 `title-check` cases, compare the title in the filename
   with the English guide title after folding case and keeping letters and
   digits. Require one match before checking the season and episode.
   For other cases, inspect the folder, file label and neighboring paths.
   Absences include real episodes outside partial batches and paths from
   other releases of the same work. These judgments describe metadata.
   They cannot establish the contents of a video.
5. To reproduce IDs, join the fields below with a NUL byte, encode as
   UTF-8 and keep the first 16 lowercase hex digits of SHA-256. Sort each
   JSONL file and the files within each inventory by ID. Use compact UTF-8
   JSON and LF endings. Recheck the labels and increment the revision if
   the evidence changes.

| ID | Fields in order |
| --- | --- |
| Inventory | Literal `inventory`, decimal release ID |
| File | Inventory ID, original path |
| Case | Inventory ID, compact target JSON with keys sorted |

All pilot Frieren episodes remain in the sample. Cases from one batch are
correlated. Report results by franchise as well as by case. Keep the same
franchise in one split when expanding the pack.
