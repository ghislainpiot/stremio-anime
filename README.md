# Stremio Anime

Use the Rust SDK to write a Stremio add-on. Use `stremio-inspect` to query
the included fixture or a running HTTP add-on.

## Inspect the fixture

From the repository root, run these commands. The first build can take a
few minutes. Devenv supplies stable Rust, Cargo, rustfmt, and Clippy.

```sh
devenv shell -- cargo run -- manifest
devenv shell -- cargo run -- catalog series demo --extra 'search=Cloud Post' --extra skip=0
devenv shell -- cargo run -- meta series demo:1
devenv shell -- cargo run -- stream series demo:1:1:1
devenv shell -- cargo run -- subtitles series demo:1:1:1
```

These commands call the fixture in process. No server or account is
necessary. The fixture has one fictional series, *Cloud Post Office*.
Its media and subtitle URLs are placeholders. They do not support playback.

## Serve and query an add-on

Start the fixture in one terminal. The server prints its manifest URL to
stderr. Use `--bind 127.0.0.1:0` to let the system select a free port.

```sh
devenv shell -- cargo run -- serve
```

In another terminal, use the same query commands with `--url`.

```sh
devenv shell -- cargo run -- --url http://127.0.0.1:7000/manifest.json --verbose meta series demo:1
```

For another add-on, use its full HTTP or HTTPS manifest URL. Query its
manifest first to find its catalog IDs and content types. For example, these
commands contact Cinemeta.

```sh
devenv shell -- cargo run -- --url https://v3-cinemeta.strem.io/manifest.json manifest
devenv shell -- cargo run -- --url https://v3-cinemeta.strem.io/manifest.json meta movie tt0245429
```

For private URLs, run `devenv shell -- cargo build -p stremio-inspect` once.
Then run `target/debug/stremio-inspect` directly. Cargo can print the full
command to stderr. Shell history and process listings can also contain
command arguments.

Pass IDs and extra values as plain text. Repeat `--extra KEY=VALUE` to send
several values. Each key must have a name. Values can be empty.
The client preserves the installation path and URL query
parameters. It reads up to 8 MiB of decoded JSON per response. The CLI
sets a 30-second timeout.

Each successful query writes one JSON object to stdout. Remote responses
keep fields that the SDK does not model. Treat the output as private if
it contains access tokens or signed links. The CLI does not open media links.
Use `--verbose` to send the transport, resource, and elapsed time to stderr.

| Exit code | Meaning |
| --- | --- |
| 0 | The query succeeded. A result list can be empty. |
| 1 | A handler, network request, or response failed, or the item was missing. |
| 2 | The command arguments or manifest URL were invalid. |

## Use the SDK

Implement [`Addon`](crates/stremio-sdk/src/addon.rs) with the handlers that
your manifest advertises. See the [fixture](crates/stremio-inspect/src/fixture.rs)
for a complete example.
The SDK has two independent Cargo features. Both are off by default.

- Call `stremio_sdk::query(&addon, request).await` for in-process queries.
  The SDK checks the manifest before it calls a handler. Declare all catalog
  extra names and mark required ones. For other resources, the first
  declaration of each resource sets its type and ID filters.
- Enable `server` to mount `stremio_sdk::server::router(addon)` in Axum.
  Your application owns the listener and shutdown.
- Enable `client` to construct `stremio_sdk::client::Client` with a
  `reqwest::ClientBuilder` and a manifest URL. The SDK disables automatic
  `Referer` headers so redirects do not forward the installation URL.
  Reuse the client for each call to `client.query(&request).await`.

Keep remote JSON as returned to inspect third-party fields. If you decode
it into a typed `Stream`, the SDK rejects unknown fields and multiple sources.

## Choose files for debrid playback

Create one [debrid client](crates/debrid/src/lib.rs) per provider account
with `Client::new(provider, token, budget)`. Clone it to share the connection
pool and submissions. Run the client in Tokio. The budget applies to each
operation, including lock waits, read retries and polling.

1. Parse a magnet with `value.parse::<debrid::Magnet>()`. Use
   `client.cache(magnet.hash()).await` for a read-only check. TorBox supports
   the check. Real-Debrid returns `Cache::Unsupported`. A miss or a failed
   check does not start a download.
2. Call `client.submit(magnet).await` only when you intend to add a transfer.
   Keep the handle. Call `transfer.inspect().await` once or `transfer.wait().await`
   to poll until the provider needs a choice or has files available.
   If all callers disconnect, the client retains the completed submission
   for the next caller. A queued TorBox transfer stays pending until the
   account lists an active torrent with the same hash. Multiple matches
   return `Conflict`. Keep the handle and retry inspection after a timeout.
3. Pass the state, target and a route registration function to
   [`anime_playback::streams`](crates/anime-playback/src/lib.rs).
   Use `Target::AllVideos`, `Target::Path` or `Target::SubsPleaseEpisode`.
   An exact path takes priority even if that file is unavailable. The
   chooser rejects duplicate normalized paths before it registers routes.
   Each eligible match gets a stream labeled with its path. Store the transfer and
   file ID together behind an opaque playback URL. The add-on owns the route.
4. For `State::NeedsSelection`, call `transfer.select(&ids).await` with the
   exact files to download. Use one ID to download only the chosen episode.
   TorBox skips this step. If the result is pending, wait again.
5. For `State::Available`, check `file.can_link()` and request one playback
   URL with `transfer.link(file.id()).await`. This rechecks the file identity
   and blocks a file if TorBox flags it as infected.
   Treat the URL as private and temporary.

Real-Debrid accepts multiple download IDs. Its restricted links do not
identify individual files. The client returns `UnverifiedMapping` unless
one selected file corresponds to one link. Use single-file selection for
Real-Debrid playback.

### Diagnose a transfer

Configure a `tracing` subscriber in the application. At INFO, look for
`event=debrid.operation`. For a stalled transfer, check `pending`, `polls`
and `elapsed_ms`. For a failure, check `phase`, `kind`, `http_status` and
`retry_after_ms`. Enable `debrid=debug` to match attempts by `request_id`.
The client omits provider text, file names, tokens and URLs.

For a submission, check `submission` to see if the caller started a write
(`created`), waited for one (`joined`), received an existing transfer
(`reused`) or hit an uncertain prior write (`blocked`). Only the caller
that started the write counts the HTTP attempt. A plan restriction
(`PlanRestricted`) and an active download limit (`ActiveLimit`) require
different action from an authentication failure or a rate limit.

If `outcome_unknown` is true, check the account before another write.
The client blocks a repeat submission for that hash after an uncertain
write. For file selection, repeat the same choice to check the provider
state without another write. These safeguards apply to clones of the
same client and do not persist across restarts.

## Ask a model

Use the [decisions client](crates/decisions/src/lib.rs) in Tokio. Create it
once with an OpenRouter key and a per-call timeout. Clones share connections.
Keep the instructions separate from the evidence. Send only data that the
provider can receive.

- For a choice, pass 1–16 pairs of candidate references and descriptions to
  `Question::new`. Call `client.choose(model, question).await` with
  `Model::Decisions(name)` or `Model::Chat(ChatModel(name))`. A pick borrows
  the original candidate. Only its temporary label and description go to
  the model. `NoMatch` means all candidates conflict with the evidence.
  `Uncertain` means the evidence is insufficient. A refusal returns an error.
- For a record, call `client.structured::<Record>(ChatModel(name), task, text).await`.
  Derive `serde::Deserialize` and `schemars::JsonSchema` on the record.
  Use `#[serde(deny_unknown_fields)]` and required fields. The model must
  support the generated strict schema. The [example](crates/decisions/examples/live.rs)
  shows how to require a key and accept a null value.

Only a native decision can supply the selected option's probability. It can
be absent. Apply your own acceptance rules before you act on a suggestion.
The client makes no playback or debrid calls.

Each call sends at most one request. The limits are 64 KiB for the JSON
request, 256 KiB for the decoded response and 512 output tokens for chat.
The caller controls concurrency and retries. Cancellation stops local work.
A submitted request can still incur a charge.

### Check live models

Set `OPENROUTER_API_KEY` in the environment. The following example sends
nine billable requests with fictional titles. It checks both candidate
orders, an absent season, an unknown season and one typed extraction.
It exits with an error if any result differs from the expected answer.

```sh
devenv shell -- cargo build -p decisions --example live
DECISION_MODEL=typesafe/jev-1.14 CHAT_MODEL=openai/gpt-4.1-mini target/debug/examples/live
```

## Check the workspace

Devenv installs pre-commit hooks for rustfmt and Clippy. The hooks check
formatting without changing files and treat warnings as errors. To run
both checks on all tracked files, use `devenv shell -- prek run --all-files`.

```sh
devenv shell -- cargo fmt --all -- --check
devenv shell -- cargo test --workspace --all-features
devenv shell -- cargo clippy --workspace --all-features --all-targets -- -D warnings
```

The tests use local fixtures and loopback HTTP. They do not depend on live
catalog data.
