# Build the search packs

[Validation](../search-validation/README.md) and
[holdout](../search-holdout/README.md) share the complete
[SubsPlease index](../search/README.md). Each input is a real title from
the [AniList API](https://graphql.anilist.co/). The task measures page
lookup. A correct page does not guarantee that a specific file is available.
The source has no user search logs.

## Rebuild offline

Run from the project root. [The builder](../../crates/benchmark-data/src/search/mod.rs)
reads [the reviewed works](works.jsonl)
and the frozen index. It writes two new directories. Keep the answers
and review files out of the candidate input.

The [related page list](related.tsv) groups reviewed SubsPlease slugs
by franchise. We screened normalized label prefixes, common title stems
and other installments. We removed false matches such as Revenger and
Tokyo Revengers. A related page can follow a direct hit. See the
[page lookup policy](../search/README.md#evidence). The historical
Streamline control retains its original card assignments.

```sh
out=$(mktemp -d)
cargo run --locked -p benchmark-data -- search "$out"
for pack in search-validation search-holdout
do
    for file in inputs.jsonl judgments.jsonl manifest.json
    do
        cmp "$out/$pack/$file" "benchmarks/$pack/$file"
    done
done
```

The catalog stays in `benchmarks/search`. Each manifest includes its
SHA-256 digest. Every query ID uses the first 14 hexadecimal digits of
SHA-256 over the UTF-8 bytes of `search`, a line feed and the query.

## Select the works

1. Load [Anime Offline Database 2026-27](https://github.com/manami-project/anime-offline-database/releases/tag/2026-27)
   with the [database reader](../../crates/benchmark-data/src/catalog.rs).
   Connect each `relatedAnime` URL to its record in
   either direction. Keep paths through records without AniList IDs.
   The lowest AniList ID identifies each connected component. This
   conservative rule can put unrelated works in the same component.
2. Exclude the components in [the sampling record](sampling.json). They
   cover previous packs and reservations for other tasks. Also check
   franchise names, including legacy listings without an AniList ID.
   Reserve 27 manually selected edition challenges before the draw.
3. Take completed TV, streaming or movie entries from 2000 through 2026
   with at least one episode, six sources and both AniList and MyAnimeList
   IDs. Exclude the database's `hentai` tag. Compare names with Unicode
   NFKC and case folding. Keep only letters and numbers for this check.
4. Draw 195 works with a provider page. Require a single catalog label,
   a matching name or slug, a matching poster number and compatible
   dates. Draw 36 apparent absences from 2020 onward and 36 from earlier
   years. Exclude components with a catalog name or poster match. Check
   every known spelling against all labels and slugs. The [audit](../../crates/benchmark-data/src/search/audit.rs)
   gives the exact filters for duration, script, names and dates.
5. Within each draw, sort by SHA-256 of `search-2026-v1`, a line feed and
   the decimal AniList ID. Keep the first work per unused component.
   Review the results before assigning splits. Record exclusions without
   replacing them. Six records failed review. Add 14 confirmed related
   works to the surviving edition cases.
6. Sort the surviving anchors in each cohort with the same procedure and
   the prefix `search-split-2026-v1`. Put every third anchor in holdout.
   Its other editions and spellings follow it. The result covers 288
   independent groups and 302 works.

The known dates, poster requirement and metadata coverage favor
well-documented shows. The absence checks favor longer works with
distinctive names. The edition cases deliberately include close
alternatives. These proportions are unsuitable for estimating traffic.

## Check a judgment

- Use the AniList ID in `works.jsonl` to locate the original title, format,
  release date and MyAnimeList ID. Require the same pair of IDs in the
  pinned database. Use the first title per case-folded spelling in
  romanized, English and native field order. Retain all matching field
  tags. The extra synonyms are a reviewed selection of attested short
  forms, alternate spellings and translations. Use the same query rules
  on both sides of the presence decision. Never insert a catalog label
  just to create an exact match.
- For 208 works, compare the label or slug and the provider's featured
  image filename stem with the external record. Provider pages can reuse
  a poster. Check both the name and date. Each series page was created
  within 14 days of its premiere. Each movie page was created no later
  than two years after release. For one further work, the series page
  explicitly names the film in its release list.
- For 69 sampled absences, no normalized title or synonym from either
  source occurs inside any label or slug. Inspect abbreviations and close
  names to find hidden matches. A season number can be written as `S2`
  even when the source uses a subtitle.
- For the 24 absent editions, inspect the other seasons, films and
  adaptations. [Release checks](editions.jsonl) cover 38 neighboring
  pages. The public response keys give the episode and batch counts.
  Retain labels outside the usual numbered episode pattern to check
  whether a page also carries a different work. Record the reason for
  each exclusion. A failed request cannot establish absence.

`exact` requires identical text, including case and punctuation.
`alternate` covers other spellings of a present work. `absent` requires
an empty result. `near-miss` identifies absent editions with related
pages. `shared` marks a page used by two works. `short` marks selected
synonyms with at most ten letters and numbers.

## Audit the source capture

[Request records](search-sources.jsonl) contain the public URLs,
GraphQL bodies, observation times and SHA-256 digests for 35 files.
The WordPress requests read page dates and featured image references.
They do not fetch the images. To inspect a release check, read the
`sid` attribute of the release table at
`https://subsplease.org/shows/{slug}/`. Request
`https://subsplease.org/api/?f=show&tz=UTC&sid={sid}` and compare the
response digest and labels. Keep raw captures outside the repository.

Run this command with a private capture directory to check the hashes,
draw, group assignments, titles, IDs and page evidence.

```sh
cargo run --locked -p benchmark-data -- audit-search "$capture"
```

For a new review, [capture-search](../../crates/benchmark-data/src/search/capture.rs) repeats the
35 recorded requests and the 38 release metadata checks at two-second
intervals. It writes to a new directory and discards download metadata.

```sh
capture=$(mktemp -d)/sources
cargo run --locked -p benchmark-data -- capture-search "$capture"
```

Live responses can change. The audit rejects changed captures. Recheck
the index, linked records and exclusions before publishing a new revision.
The checked-in works suffice to rebuild this revision after an upstream
change.

The data uses [AniList](https://anilist.co/), [SubsPlease](https://subsplease.org/shows/)
and an adaptation of the manami-project Anime Offline Database under
[ODbL 1.0 and DbCL 1.0](https://github.com/manami-project/anime-offline-database/blob/2026-27/LICENSE).
