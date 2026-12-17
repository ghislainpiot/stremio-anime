# Catalog grouping

Partition the supplied records into works. Each of the 20 cases contains
one curated franchise. Together they cover 74 AniList entries in 41
reference groups. This regression pack uses the same snapshot as the
[Streamline search control](../streamline/README.md#reproduce-the-pack).

## Policy

Group TV seasons, split parts, specials and OVAs with their series.
Give each movie its own group, including a compilation film or a movie
that covers the same story as a TV season. Keep distinct spin-offs and
remakes separate. For example, both Fullmetal Alchemist adaptations have
their own bonus episodes. The two adaptations must stay separate.

## Evidence

The public input gives the romanized title, release year, format and
directed AniList relations between the supplied entries. A relation can
cross a group boundary. We omit links to records outside a case. We
also omit the original card IDs, list order and IMDb crosswalks.

The judgments reproduce the hand-curated memberships in Streamline's
`golden.json`, with a note for each franchise. The metadata comes from
its `evidence.json`. Use the [importer](../../crates/benchmark-data/src/streamline.rs) to
verify both sources. This task tests grouping within curated sets.
It does not measure whether a system can retrieve the right set from a
complete catalog.

## New evaluation cases

The [validation pack](../grouping-validation) has 90 cases with 264 entries
in 150 groups. The [holdout](../grouping-holdout) has 45 cases with 129
entries in 81 groups. Reserve the latter for a frozen implementation.

Use the same grouping policy. The new data come from
[Anime Offline Database 2026-27](https://github.com/manami-project/anime-offline-database/releases/tag/2026-27).
Use its primary titles and release years. Its links say only that two
entries are related. Keep these links as `RELATED`. The links can cross
a series boundary. The old pack retains its more specific relation types.
Compare programs within a pack.

The [reviewed memberships](../catalogue/groups.tsv) use AniList IDs.
Commas join members. Spaces separate groups. For each nonmovie pair,
the TVDB and TMDB series fields in the pinned
[Fribb crosswalk](https://github.com/Fribb/anime-lists/tree/aeaaf9b5b1647be4aa20541b669c017d127d22a8)
must both agree with the review. They come from one crosswalk. A film
always has a separate group. For example, keep the second season of
White Album with the first. Give White Album 2 a separate group.
The builder removes all source IDs from the exported entries.

We selected finished works with known years and at least one TV entry.
The sample has 60 cases with one series, 24 with films and 51 with
multiple series. All records in a case belong to one connected component
in the source database. We sorted each set by SHA-256 of `grouping-v1/`
and the decimal component ID. We reserved every third case. Keep the
split assignments fixed for this revision.

## Rebuild the evaluation packs

The [Rust builder](../../crates/benchmark-data/src/catalog.rs) checks
both file digests, the memberships and the component boundaries. The
commands below also check source identities across all tasks.

```sh
out=$(mktemp -d)
curl -fL https://github.com/manami-project/anime-offline-database/releases/download/2026-27/anime-offline-database.jsonl -o "$out/db.jsonl"
curl -fL https://raw.githubusercontent.com/Fribb/anime-lists/aeaaf9b5b1647be4aa20541b669c017d127d22a8/anime-list-full.json -o "$out/map.json"
cargo run --locked -p benchmark-data -- grouping "$out/db.jsonl" "$out/map.json" "$out"
cargo run --locked -p benchmark-data -- check --database "$out/db.jsonl" --mapping "$out/map.json"
```

The adapted database is available under
[ODbL 1.0 and DbCL 1.0](https://github.com/manami-project/anime-offline-database/blob/2026-27/LICENSE).
