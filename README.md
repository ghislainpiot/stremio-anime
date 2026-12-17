# Stremio Anime

Run the SubsPlease add-on with [Docker Compose](crates/stremio-anime/README.md#docker-compose)
or [install it natively](crates/stremio-anime/README.md#native-installation).

## Workspace

- [stremio-anime](crates/stremio-anime/README.md) — serve a local SubsPlease add-on.
- [stremio-sdk](crates/stremio-sdk/README.md) — implement and query Stremio add-ons.
- [stremio-inspect](crates/stremio-inspect/README.md) — query the fixture or a live add-on.
- [debrid](crates/debrid/README.md) — manage TorBox and Real-Debrid transfers.
- [anime-providers](crates/anime-providers/README.md) — read SubsPlease and Anime Tosho releases.
- [anime-playback](crates/anime-playback/README.md) — match files to episodes and build stream choices.
- [decisions](crates/decisions/README.md) — choose candidates and extract typed data with OpenRouter.
- [anime-benchmark](benchmarks/README.md) — compare implementations on frozen anime metadata.

## Development

Run these commands from the repository root with devenv.

```sh
devenv shell -- cargo test --workspace --all-features
devenv shell -- prek run --all-files
```

Run `devenv shell -- scripts/benchmark.sh` to generate offline HTML and
JSON reports for all [benchmark tasks](benchmarks/README.md). Add a task
such as `files` to run one. Use `--validation` for separate franchises
and `--profile 20` for repeated measurements. The holdout requires
`--holdout`.

The Rust tools split scoring and profiling (`anime-benchmark`) from
dataset preparation (`benchmark-data`). Run
`devenv shell -- scripts/check-benchmarks.sh` to check the frozen packs.

## Container releases

`devenv build outputs.addon` builds the server. `devenv build outputs.image`
packages it with its runtime libraries and CA bundle. After loading the
image, run `scripts/check-container.sh` to check Compose with synthetic
credentials. Set `CHECK_PORT` if host port 17011 is in use.

The [image workflow](.github/workflows/image.yml) tests pull requests,
main and version tags on Linux/amd64. Protect release tags with a GitHub
ruleset. Only a protected tag that matches the add-on version (for example
`v0.1.0`) publishes the tested archive to GHCR. The version and commit tags
share a manifest. Use the digest from the job summary for deployment.
