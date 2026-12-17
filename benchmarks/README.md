# Anime benchmarks

Compare two implementations of one decision on the same inputs. Each
pack runs independently. The [scorer](../crates/anime-benchmark/src)
needs no add-on, network connection, account, media files or model.

## Run a comparison

From the workspace root, use the development shell to build the scorer
and the [example program](../crates/anime-benchmark/examples/baseline.rs).

```sh
devenv shell -- scripts/benchmark.sh search
devenv shell -- scripts/benchmark.sh
```

The first command runs search. The second runs the six development and
regression packs. Each invocation
creates a new directory under `target/anime-benchmark/`. Open the HTML
paths printed to stdout. The terminal summary goes to stderr. The same
directory contains public inputs, both sets of predictions and JSON reports.
For a run with multiple tasks, open `index.html` to switch between them.
It is a single offline file. To combine saved JSON reports, run
`target/debug/anime-benchmark bundle a.json b.json --html index.html`.
To select a new output directory, pass `--output DIR` before the task.
The parent directory must exist. The script refuses to reuse a directory.

| Pack | Decision | Control | Example candidate |
| --- | --- | --- | --- |
| [search](search/README.md) | Rank pages in the full SubsPlease index | Primary title only in development, exact label in new splits | Case-insensitive alias substring |
| [files](files/README.md) | Choose one video from an inventory | First file | [Current file matcher](../crates/anime-playback/src/lib.rs) |
| [grouping](grouping/README.md) | Group records within a franchise | Separate every entry | Separate movies and join the rest |
| [mapping](mapping/README.md) | Map a seasonal episode to a local guide | Unique episode number | Unique air date |
| [ranking](ranking/README.md) | Rank releases for a preference policy | Highest resolution | Apply size and audio constraints before sorting |
| [streamline](streamline/README.md) | Reproduce the historical search control | Alphabetical by type | Case-insensitive alias substring |

The file adapter calls `anime_playback::unique_file` using offline fixtures.
It passes a path or the episode number. The current episode matcher only
recognizes SubsPlease names and has no season parameter. The search example
models the alias rule and title sort. The other examples are simple
comparisons. They do not measure a deployed application.

## Check a change before merge

Run the [offline checks](../scripts/check-benchmarks.sh) from the workspace root.

```sh
devenv shell -- scripts/check-benchmarks.sh
```

On pull requests, the [benchmark workflow](../.github/workflows/benchmarks.yml)
tests both Rust tools, checks source IDs across splits and rebuilds the search,
file and ranking evaluation packs from the checked-in evidence. The rebuilt
files must match byte for byte. The existing workspace tests check the
scorer and validate all public packs, including the holdout, without
scoring the holdout.

On each push to `main`, the workflow also runs the public validation packs
with `--profile 20`. Download `benchmark-validation-<commit SHA>` from
that workflow run and open `index.html`. The artifact includes the
predictions, measurements, dataset fingerprints and commit ID. The examples
must give repeatable answers. Scores and timings have no pass thresholds.
Private packs stay local.

## Prepare datasets

Use the [benchmark-data CLI](../crates/benchmark-data/src/main.rs) from
the workspace root. The scorer and profiler run without this tool.

```sh
devenv shell -- cargo run --locked -p benchmark-data -- --help
devenv shell -- cargo run --locked -p benchmark-data -- check
```

| Command | Purpose |
| --- | --- |
| `check` | Audit split identities and reproduce six public packs offline. |
| `search`, `audit-search`, `capture-search` | [Build, audit or collect catalog evidence](catalogue/search.md). |
| `import-streamline` | [Import the historical controls](streamline/README.md#reproduce-the-pack). |
| `grouping` | [Check and build franchise groups](grouping/README.md#rebuild-the-evaluation-packs). |
| `guides` | [Verify seasonal episode mappings](guides/README.md#rebuild-a-pack). |
| `files`, `capture` | [Rebuild file requests or verify batch metadata](inventory/README.md). |
| `ranking` | [Generate policy cases](ranking/README.md#rebuild-the-evaluation-packs). |
| `traffic` | [Select distinct episodes for a private pack](traffic/README.md). |

Only `capture-search` and commands with `--fetch` request metadata from
providers. The other commands use local files. Keep raw responses and
private inputs outside Git.

## Test episodes from real requests

Use the [private importer](traffic/README.md) to select episodes from
Streamline logs. Verify the answers against the episode guides. Each
distinct verified episode contributes one case, regardless of how often
it was requested. Keep the pack and its reports local.

```sh
devenv shell -- scripts/benchmark.sh --pack "$private/mapping-traffic"
devenv shell -- scripts/benchmark.sh --pack "$private/mapping-traffic" ./my-mapper
```

Use the same mapping metrics as for the public packs. Check recall by
franchise and run the curated validation pack to test missing episodes.

## Choose a split

Keep the decisions independent. Select the task and split before you
compare programs. The requests use real metadata. We chose the tasks,
policies and difficult cases. Query counts do not estimate viewer traffic.

| Task | Development or regression | Validation | Holdout | Evidence and rebuild |
| --- | ---: | ---: | ---: | --- |
| Search | 221 + 143 historical | 616 | 311 | [Reviewed titles and pages](catalogue/search.md) |
| Files | 174 | 209 | 194 | [Verified batches](inventory/README.md) |
| Grouping | 20 historical | 90 | 45 | [Series boundaries](grouping/README.md#new-evaluation-cases) |
| Mapping | 33 | 113 | 118 | [Episode guides](guides/README.md) |
| Ranking | 40 | 262 | 264 | [Release observations](ranking/README.md#new-evaluation-cases) |
| **Total cases** | **631** | **1,290** | **932** | |
| **Distinct franchises** | **72** | **317** | **173** | |

1. Debug a program with the development packs and historical controls.
2. Compare revisions on validation data. Use `--validation` alone for all
   five tasks, or add a task and an optional program.
3. Freeze the program, settings and decision rules. Use `--holdout` for
   the final check. Keep an untouched set of new works for the next
   experiment if you use these results to change the program.

```sh
devenv shell -- scripts/benchmark.sh --validation files
devenv shell -- scripts/benchmark.sh --validation
devenv shell -- scripts/benchmark.sh --holdout files ./frozen-matcher
```

The holdout labels are in this repository. The split protects against
accidental reuse of familiar franchises. It cannot guarantee blind
evaluation. For an external evaluation, send only the output of `inputs`
and keep the evidence, judgments and scorer separate.

## Test your program

Pass a pack name and an executable with its arguments. The example becomes
the baseline. The script passes the same public JSON Lines stream to both
programs. The optional `timeout` command limits the whole candidate run.

```sh
devenv shell -- scripts/benchmark.sh files timeout 30s ./my-matcher
```

To try the interface with jq, this candidate ranks exact title matches
before other substring matches. It uses the supplied catalog and limit.

```sh
devenv shell -- scripts/benchmark.sh search jq -nc '
  input as $h |
  {fingerprint:$h.fingerprint, name:"Exact titles first"},
  (inputs | (.query | ascii_downcase) as $q |
   {id, ranked: [$h.catalog[] |
     (.titles | map(ascii_downcase)) as $names |
     select(any($names[]; contains($q))) |
     {id, exact:($names | index($q) != null)}]
     | sort_by(.exact | not) | .[:$h.limit] | map(.id)})'
```

Use the CLI directly to save a baseline before editing code, or to run
a candidate on another machine. Share only the exported inputs. Keep
the judgments with the scorer.

```sh
devenv shell -- cargo build --locked -p anime-benchmark --bins --examples
bench=target/debug/anime-benchmark
pack=benchmarks/files
out=$(mktemp -d)
"$bench" validate "$pack"
"$bench" inputs "$pack" > "$out/requests.jsonl"
target/debug/examples/baseline < "$out/requests.jsonl" > "$out/before.jsonl"
./my-matcher < "$out/requests.jsonl" > "$out/after.jsonl"
"$bench" score "$pack" "$out/after.jsonl" --baseline "$out/before.jsonl" \
  --json "$out/report.json" --html "$out/report.html"
```

Omit `--baseline` to inspect a single run. Omit the candidate file to read
stdin. Use `--json -` for a machine-readable report on stdout. Reports can
contain all inputs, answers and judgments. Keep them out of training and
candidate input.

## Measure performance

Use `--profile N` to run each program N times. This builds the Rust
examples in release mode. Use the same build settings for your program.
The unprofiled examples use the debug build.

```sh
devenv shell -- scripts/benchmark.sh --validation --profile 20 files
```

The [Rust profiler](../crates/anime-benchmark/src/report/profile.rs)
alternates which program runs first. It starts
one process at a time and checks for the same answers on every run.
Response order and group order can change. Rank order must stay the
same. It keeps the first predictions, raw samples
and a measurement summary. The summary includes the Git revision, CPU and
system. Keep an external program's revision and configuration with the
run. The tool does not log command arguments or credentials.

Wall time covers the complete process, including startup, input, output
and any measurement wrapper. GNU time measures peak resident memory
when available. This is the largest observation across repetitions.
The report uses nearest-rank percentiles. It omits p95 for fewer than
20 observations. Timings can vary with system load. Use the same machine
and check the raw samples before making a speed claim.

An adapter can write one JSON object to the file named by
`ANIME_BENCHMARK_USAGE`. Each field is optional. Use nonnegative integers.
The example below describes three decisions.

```json
{"setup_ns":24000,"case_ns":[15000,9200,8600],"provider_requests":0,"model_calls":0,"cost_microusd":0}
```

- Report setup and decision times in nanoseconds. Supply one duration per
  case in processing order. The report separates the first decision in
  each process from later decisions. It does not assume a cache state.
- Report request counts and cost per process. One million cost units
  equal one US dollar. The report adds the counts and costs for all runs.
  It omits a field if any run lacks it. A reported zero means zero.
  The built-in examples use no provider or model.
- Repetitions can incur charges for an external program. Use a single
  ordinary run for variable predictions. A replay cannot measure a live
  provider's latency or a new prompt.

Use `score --measurements FILE` with the two saved prediction files to
rebuild a profiled report. The scorer checks the dataset fingerprint and
the SHA-256 digest of each prediction file before attaching measurements.

To profile two programs directly, export the inputs to `PREFIX.inputs.jsonl`.
Run `anime-benchmark profile PREFIX 20 -- ./before -- ./after`. Place any
program arguments after that program's name. The second `--` separates
the two commands. The profiler saves the predictions, samples and
measurements beside the input file.

## JSON Lines protocol

Use one UTF-8 JSON object per line. Read the header first. Copy its
`fingerprint` into the first response line and add a name for your run.
The fingerprint is the SHA-256 digest of the exact manifest bytes.
The manifest binds the task, revision, split, count, limits and hashes
of all scored data. The same program can handle multiple tasks by reading
the header's `task`. Attribution, when present, travels with the inputs.

A file matcher can return a header like this, with the actual fingerprint.

```json
{"fingerprint":"<copy from the request header>","name":"path lookup v1"}
```

After the header, return exactly one response for each request ID. Order
does not matter. Use the opaque IDs from the request, including the file
ID in a pick. The [Rust types](../crates/anime-benchmark/src/lib.rs)
describe all fields. Other languages can use a JSON parser and standard I/O.

| Task | Public inputs | Response after the header |
| --- | --- | --- |
| `search` | Header has `catalog` and `limit`. A case has `query` and an optional `type` constraint. | `{"id":"q","ranked":["a","b"]}` |
| `files` | `inventory`, complete `files` and a `target` with `path` or `episode` and optional `season` | `{"id":"q","outcome":"pick","item":"b"}` |
| `mapping` | A seasonal `episode` and local `candidates` with numbers and dates. A candidate date can be `null`. | Same as `files` |
| `grouping` | `entries` with title, year, format and relations | `{"id":"q","groups":[["a","c"],["b"]]}` |
| `ranking` | A `policy` and `releases` with sizes, audio and heights | `{"id":"q","ranked":["b","a"]}` |

- An empty ranking is `[]`. Do not repeat an ID or exceed the result limit.
- For files and mapping, use `{"id":"q","outcome":"no_match"}` when no
  option fits or `{"id":"q","outcome":"uncertain"}` when the evidence
  cannot distinguish the options. Only a pick carries `item`.
- For grouping, return nonempty, disjoint sets. Omitted entries count as
  missing. Group order and member order have no effect.
- Use `{"id":"q","error":"timeout"}` for a failed operation. Write logs to
  stderr. An error or missing answer makes the run incomplete. Malformed
  rows, unknown IDs, duplicates and stale fingerprints invalidate the run.

## Read the scores

Keep a separate decision for each task. The scorecard has no weighted
total. Each metric includes the numerator, denominator and value. A null
value means the denominator was zero. A rate change uses percentage points.

- **Search.** Hit@1 and Hit@3 measure positive queries with a relevant ID in
  those positions. Mean reciprocal rank averages 1 divided by the first
  correct position, with zero for a miss. For absent titles, correct empty
  lists use all scheduled absences. False positives use answered absences.
  **Target share** divides the number of target pages by all returned
  pages, including false positives. **Target or permitted follow-up**
  also counts a [reviewed related page](catalogue/related.tsv) after the
  target. **Hits with only permitted pages** counts positive queries
  that return a target and no other pages except these follow-ups.
  A related season cannot earn a hit or excuse a result on an absence.
- **Files and mapping.** Precision divides correct picks by all picks.
  Recall divides correct picks by all resolvable cases. A wrong pick on
  any case is a violation. Count known absences and ambiguity separately.
- **Grouping.** Compare membership sets. Exact precision uses output
  groups and exact recall uses reference groups. Count splits, missing
  entries and merges separately. A case with a false merge is a violation.
  A franchise has an exact partition only if every entry in every case
  belongs to the right group.
- **Ranking.** Best@1, Best@3 and reciprocal rank use the first of any
  tied winners. A forbidden release anywhere in a list is a violation.
  Score correct empty lists on cases where nothing qualifies. Measure how
  many eligible releases appear. For each pair in different preference
  tiers, give credit only if both appear in the right order. Ignore ties.

A franchise average gives each franchise with positive cases equal weight.
The other rates use case or group counts. Choose a tag in the HTML report
to see the metrics for that subset. Use **Compare all tags** to sort tags
by one metric. Select a tag to inspect its cases. Tags can overlap. The
report includes the same breakdown under `by_tag` in JSON.

The `paired` section compares complete runs on one named metric. It
reports wins, ties and losses by franchise. The corresponding metric
provides the individual rates under `by_franchise` in JSON. A franchise can tie on
Hit@1 and still have a worse list. Read the case changes as well.
When at least 20 franchises qualify and at least five change, the scorer
resamples the paired franchise differences 10,000 times with replacement
(seed 42). It shows the middle 95% of the resulting means. It suppresses
the range for constant differences. These thresholds limit small-sample
noise. The range describes sensitivity to the selected franchises. It
cannot measure performance across all viewers.

**Below target** finds cases where the candidate missed the best possible
answer. A search must return a target and only permitted pages. A release
list must include all eligible items in order. Both tasks require an
empty list when nothing qualifies.

For paired runs, inspect regressions and new violations first. A better
answer can still fall below target. For example, declining to guess can
improve on a wrong pick while leaving the request unresolved.

| Task | How a case improves |
| --- | --- |
| Search | Move the first target up, then reduce unapproved pages. On an absence, return fewer pages. |
| Files and mapping | Move from a wrong pick to an abstention, or from an incorrect verdict to a correct one. |
| Grouping | Avoid any false merge, then reduce pair disagreements plus missing entries. |
| Ranking | Reduce forbidden items, then improve the first best rank, then recover ordered pairs, then reduce omissions. |

The CLI returns 0 for a complete run, 1 for invalid or incomplete data,
and 2 for incorrect arguments. Set `--fail-on-regression` with a baseline
or `--max-violations N` to return 3 if the candidate exceeds that limit.
Read the report even when a check fails.

## Maintain a pack

Keep all variants, seasons, source releases and related tasks for a
franchise in one split. Development and regression can share examples.
Validation and holdout must be separate from them and from each other.
Check the packs together after an edit.

```sh
target/debug/anime-benchmark validate benchmarks/{search,files,mapping,ranking,grouping}{,-validation,-holdout} benchmarks/streamline
scripts/check-benchmarks.sh
```

`validate` checks the selected packs for shared franchise keys, case IDs,
queries, judged pages, inventories, entries, episodes and release files.
The three page lookup sets share the same background catalog. A manifest
can name a sibling search pack in `catalog`. Each manifest still binds
the digest of the catalog it reads.

The [source audit](../crates/benchmark-data/src/evidence.rs) checks the upstream work, show and
batch IDs and metadata digests. For additional checks of direct relations
and external IDs, use the [two pinned databases](grouping/README.md#rebuild-the-evaluation-packs).
A crossover can connect unrelated series. Review family keys separately.

1. Read the pack's evidence notes. Keep original filenames, spelling,
   dates and missing fields. Use real metadata and review the expected
   answers separately. Exclude unresolved judgments. Never store private
   links, account data or credentials.
2. Edit `inputs.jsonl` and `judgments.jsonl` together. Every judgment needs
   a matching ID, a franchise key in `group`, tags and a reason. Search
   uses `catalog.jsonl`. Files use `inventories.jsonl` to store each
   inventory once. The exporter expands inventory references.
3. Update provenance and review a proposed manifest. The `manifest`
   command increments the revision, recomputes counts and hashes, and
   checks the proposed data before printing. Write to a separate file
   because the command reads the current manifest.

```sh
bench=target/debug/anime-benchmark
pack=benchmarks/search
"$bench" manifest "$pack" > "$pack/manifest.next"
diff -u "$pack/manifest.json" "$pack/manifest.next"
```

After review, replace the manifest, run `validate` and collect both sets
of predictions again. A frozen run needs only the checked-in files.
