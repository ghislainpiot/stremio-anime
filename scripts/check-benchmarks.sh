#!/usr/bin/env bash
# Check the frozen evidence without running a candidate or fetching source data.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo test --locked -p anime-benchmark -p benchmark-data
exec cargo run --quiet --locked -p benchmark-data -- check
