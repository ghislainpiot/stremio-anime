# Streamline search control

This regression pack retains all 143 queries and type filters from
Streamline's 20 curated franchises. The catalog contains 27 series and 14
movies. Each card exposes its display name. The judgment gives credit for
the card assigned to the original entry, including season and OVA aliases.
The `exact` tag means literal equality with the display name. Keep the
original capitalization, punctuation and repeated spelling variants.

## Check the scorer

Ignore the query. Return every catalog ID of the requested type in file
order. The file is sorted by display name, with case preserved. The result
limit of 50 admits the entire type.

| Measure | Expected |
| --- | ---: |
| Discovery anywhere | 143/143 |
| Hit@1 | 9/143 |
| Hit@3 | 26/143 |
| Mean reciprocal rank | 0.1943324889 |
| Absent queries | 0 |

Streamline replay with one accepted ID per card gave 143 discoveries and
41 observed single cards for this control. Compute the ranks above from
the positions of the expected IDs in the two ordered lists. Use query
counts for this comparison. A franchise average answers a different question.
This pack and the development search pack share titles. Neither is a holdout.

Run the control from the workspace root with jq and the benchmark binary.

```sh
bench=target/debug/anime-benchmark
"$bench" inputs benchmarks/streamline |
  jq -nc '
    input as $h |
    {fingerprint:$h.fingerprint, name:"alphabetical control"},
    (inputs | .type as $type |
      {id, ranked:[$h.catalog[] | select(.type==$type) | .id]})
  ' |
  "$bench" score benchmarks/streamline
```

## Reproduce the pack

The source is `benchmarks/catalog/golden.json` (schema 1, version 1,
curated 2026-10-10) at Streamline commit
`36a475e1584d2e66410e70d491216de5eb3422e8`. The [importer](../../crates/benchmark-data/src/streamline.rs)
checks both source digests and reproduces this pack and the
[grouping pack](../grouping/README.md). No sibling checkout is needed
to run the benchmark.

From the workspace root, write to a new directory and check the files.

```sh
out=$(mktemp -d)
cargo run --locked -p benchmark-data -- import-streamline ~/stremio-streamline/benchmarks/catalog "$out/replay"
for pack in streamline grouping; do
  for file in "$out/replay/$pack/"*; do
    cmp "benchmarks/$pack/${file##*/}" "$file" || exit 1
  done
done
```
