#!/usr/bin/env bash
# Check the frozen evidence without running a candidate or fetching source data.
set -euo pipefail
cd "$(dirname "$0")/.."

python3 -B -m unittest discover -s benchmarks
python3 -B benchmarks/check_sources.py

out=$(mktemp -d)
trap 'rm -rf -- "$out"' EXIT
python3 -B benchmarks/catalogue/search.py "$out"
python3 -B benchmarks/inventory/ranking.py "$out"
for split in validation holdout; do
    # The file inventory builder compares all five files itself.
    python3 -B benchmarks/inventory/build.py "$split"
    for pack in "search-$split" "ranking-$split"; do
        for file in inputs.jsonl judgments.jsonl manifest.json; do
            cmp "benchmarks/$pack/$file" "$out/$pack/$file"
        done
    done
done
