# Stremio Anime

This Rust workspace contains the following crates.

- [stremio-anime](crates/stremio-anime/README.md) — serve a local SubsPlease add-on.
- [stremio-sdk](crates/stremio-sdk/README.md) — implement and query Stremio add-ons.
- [stremio-inspect](crates/stremio-inspect/README.md) — query the fixture or a live add-on.
- [debrid](crates/debrid/README.md) — manage TorBox and Real-Debrid transfers.
- [anime-providers](crates/anime-providers/README.md) — read SubsPlease and Anime Tosho releases.
- [anime-playback](crates/anime-playback/README.md) — match files to episodes and build stream choices.
- [decisions](crates/decisions/README.md) — choose candidates and extract typed data with OpenRouter.

## Development

Run these commands from the repository root with devenv.

```sh
devenv shell -- cargo test --workspace --all-features
devenv shell -- prek run --all-files
```
