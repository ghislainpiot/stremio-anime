# stremio-inspect

Run these commands from the repository root. By default, the CLI queries
the [fixture](src/fixture.rs) in process. Its only series, *Cloud Post
Office*, has placeholder media and subtitle URLs.

```sh
devenv shell -- cargo run -p stremio-inspect -- manifest
devenv shell -- cargo run -p stremio-inspect -- catalog series demo --extra 'search=Cloud Post' --extra skip=0
devenv shell -- cargo run -p stremio-inspect -- meta series demo:1
devenv shell -- cargo run -p stremio-inspect -- stream series demo:1:1:1
devenv shell -- cargo run -p stremio-inspect -- subtitles series demo:1:1:1
```

## Query over HTTP

Run `devenv shell -- cargo run -p stremio-inspect -- serve` in one terminal. In another,
use the manifest URL printed by the server.

```sh
devenv shell -- cargo run -p stremio-inspect -- --url http://127.0.0.1:7000/manifest.json --verbose meta series demo:1
```

For another add-on, pass its full manifest URL and query `manifest` first
to find catalog IDs and content types. Pass IDs and extra values as plain text.

Queries write JSON to stdout. Use `--verbose` for timing on stderr.
Exit code 1 indicates a failed query or missing item. Code 2 indicates
invalid arguments or an invalid URL.

For private URLs, build with `devenv shell -- cargo build -p stremio-inspect`
and run `target/debug/stremio-inspect` directly. Cargo can print arguments.
Shell history, process listings and JSON output can also expose secrets.
