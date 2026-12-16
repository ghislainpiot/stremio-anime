# Episode mapping

Map one TVmaze season and episode to one local episode in a supplied set
of AniZip guides. Return the candidate ID or decline the match. All 33
requests use real episode records. The pack has 24 matches and 9 absences.

| TVmaze series | Seasons and episodes with a match | Local guides by AniList ID | Outside these guides |
| --- | --- | --- | --- |
| [Demon Slayer](https://www.tvmaze.com/shows/41469) | S2 E7, 8, 9, 18 | 129874, 142329 | S1 E7 |
| Demon Slayer | S2 E6 | 129874 | S2 E8 |
| Demon Slayer | S2 E10 | 142329 | S2 E7 |
| [Re:Zero](https://www.tvmaze.com/shows/14459) | S2 E13, 14, 15, 24 | 108632, 119661 | S3 E3 |
| Re:Zero | S2 E12 | 108632 | S2 E14 |
| Re:Zero | S2 E16 | 119661 | S2 E13 |
| [Frieren](https://www.tvmaze.com/shows/69956) | S1 E1, 2, 4, 5 | 154587 | S2 E4 |
| [Bungo Stray Dogs](https://www.tvmaze.com/shows/13687) | S1 E6 and S2 E1, 5, 6 | 21311, 21679 | S3 E3 |
| [Blue Exorcist](https://www.tvmaze.com/shows/5896) | S2 E1, 5, 6, 12 | 21861 | S1 E10 |

Each table row has a fixed candidate set. Use all numbered episodes of
each listed guide. Exclude specials. The requests use the original
TVmaze show name, season, episode number and air date. Candidates use
the local show name, episode key and air date from AniZip. Keep date
differences between sources.

The eight `single-part` cases test what happens when only one complete
part is available. For each part, one request targets a nearby episode
in that part. The other targets the closest episode in the adjacent part.
Those parts aired seven days apart for Demon Slayer and 98 days apart for
Re:Zero. Each of the four absent episodes also has a match in the
two-part set. This checks that the answer depends on the supplied guides.

## Evidence

We selected the requests by hand to test ordinary episodes, part
boundaries, simultaneous premieres and conflicting dates. We retained
the English episode titles for scoring only. To check a match, normalize
each title with Unicode NFKC, fold case and keep letters and digits.
Require a unique matching title in both guides. Check the surrounding
sequence and air dates. TVmaze and AniZip can share upstream metadata.
The TVDB show ID locates a series. It does not establish an episode match.

- Demon Slayer and Re:Zero restart the local count after 7 and 13
  episodes respectively. Eight matches use a different local number.
- Four Frieren episodes share the premiere date. Episode numbers distinguish
  them. Three requests test that date.
- Six matches have different dates. For Bungo Stray Dogs S2 E5 and E6,
  the dates differ by seven and six days. The date of TVmaze E6 matches
  local E5 exactly. The [official episode list](https://www.bungo-stray-dogs.jp/tv/story/)
  confirms the Japanese titles at positions 17 and 18, after the first
  12 episodes. Both guides agree on the order and English titles.
- Each absence uses an episode outside the dates of the supplied guides.
  No local title matches it. The absence applies only to those candidates.
  Every positive has some candidate within one day of its air date.
  All nine absences have a larger gap. A date cutoff can separate these
  cases even when it cannot identify the right episode.

There are no verified ambiguous requests in this pack. A tied date alone
does not justify an uncertain judgment. The sample cannot estimate the
frequency of errors in normal use. Keep all cases for a franchise together
if you make new splits.

## Provenance

[TVmaze](https://www.tvmaze.com/api#licensing) supplied the show and
episode records under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/).
The selected and reformatted TVmaze data in this pack retain that license.
[AniZip](https://api.ani.zip/mappings?anilist_id=129874) supplied local
episode metadata. The ID after AniZip in each judgment is the AniList ID.

[Capture hashes](sources.sha256) pair the SHA-256 digest of each original
response body with its URL. We captured them on 14 December 2026 UTC.
The pack omits images, summaries, direct episode crosswalks and raw
responses. It requires no network access.

To reproduce the opaque IDs, take the first 12 lowercase hexadecimal
digits of SHA-256 over the UTF-8 strings below. Substitute decimal
numbers without leading zeros. Sort cases and candidate lists by ID.

- Use `tvmaze-episode-{id}` for the TVmaze episode ID. For the eight
  `single-part` cases, append `-guide-{anilist_id}` before hashing.
- Use `anilist-{id}-local-{number}` for the AniList ID and the local episode key.
