#!/usr/bin/env bash
# Compare two programs on exactly the same exported inputs.
set -euo pipefail
cd "$(dirname "$0")/.."

usage() {
    echo 'Usage: scripts/benchmark.sh [--validation | --holdout] [--profile RUNS] [--output DIR] [TASK [PROGRAM [ARG ...]]]' >&2
    echo '       scripts/benchmark.sh [--profile RUNS] [--output DIR] --pack DIRECTORY [PROGRAM [ARG ...]]' >&2
    exit 2
}

split=
directory=
out=
build=()
mode=debug
repeats=
while (( $# )); do
    case "$1" in
        --validation|--holdout)
            [[ -z "$split$directory" ]] || usage
            split="-${1#--}"
            shift ;;
        --pack)
            [[ -z "$split$directory" && -n ${2:-} ]] || usage
            directory=$2
            shift 2 ;;
        --output)
            [[ -z "$out" && -n ${2:-} ]] || usage
            out=$2
            shift 2 ;;
        --profile)
            [[ ${2:-} =~ ^[1-9][0-9]*$ ]] || usage
            repeats="$2"
            build=(--release)
            mode=release
            shift 2 ;;
        *) break ;;
    esac
done

tasks=(search files grouping mapping ranking)
if [[ -z "$split" ]]; then
    tasks+=(streamline)
fi
if [[ -n "$directory" ]]; then
    tasks=(custom)
elif (( $# )); then
    case "$1" in
        search|files|grouping|mapping|ranking) tasks=("$1") ;;
        streamline) [[ -z "$split" ]] || usage; tasks=("$1") ;;
        *) usage ;;
    esac
    shift
fi

cargo build --locked "${build[@]}" -p anime-benchmark --bin anime-benchmark --example baseline
target=${CARGO_TARGET_DIR:-target}
bench="$target/$mode/anime-benchmark"
example="$target/$mode/examples/baseline"
# Keep prior runs available for comparison if a new program exits early.
if [[ -n "$out" ]]; then
    mkdir -m 700 -- "$out"
else
    mkdir -p "$target/anime-benchmark"
    out=$(mktemp -d "$target/anime-benchmark/run.XXXXXXXX")
fi
echo "Saving predictions and reports in $out" >&2
reports=()
for task in "${tasks[@]}"; do
    pack="$task$split"
    source_dir=${directory:-benchmarks/$pack}
    prefix="$out/$pack"
    reference=("$example")
    candidate=("$@")
    if (( $# == 0 )); then
        candidate=("$example")
        if [[ "$pack" == search ]]; then
            reference+=(--primary)
        elif [[ "$task" == search ]]; then
            reference+=(--exact)
        else
            reference+=(--control)
        fi
    fi
    "$bench" inputs "$source_dir" > "$prefix.inputs.jsonl"
    measurements=()
    if [[ -n "$repeats" ]]; then
        python3 -B benchmarks/measure.py "$prefix" "$repeats" "${reference[@]}" -- "${candidate[@]}"
        measurements=(--measurements "$prefix.measurements.json")
    else
        "${reference[@]}" < "$prefix.inputs.jsonl" > "$prefix.reference.jsonl"
        status=0
        "${candidate[@]}" < "$prefix.inputs.jsonl" > "$prefix.candidate.jsonl" || status=$?
        if (( status )); then
            echo "Candidate exited with status $status. Checking its partial output." >&2
            "$bench" score "$source_dir" "$prefix.candidate.jsonl" || true
            exit "$status"
        fi
    fi
    "$bench" score "$source_dir" "$prefix.candidate.jsonl" \
        --baseline "$prefix.reference.jsonl" --json "$prefix.json" --html "$prefix.html" "${measurements[@]}"
    echo "$prefix.html"
    reports+=("$prefix.json")
done
if (( ${#reports[@]} > 1 )); then
    "$bench" bundle "${reports[@]}" --html "$out/index.html"
    echo "$out/index.html"
fi
