# stremio-sdk

Implement [`Addon`](src/addon.rs) for the resources in your manifest.
See the [fixture](../stremio-inspect/src/fixture.rs) for a working example.

Call `stremio_sdk::query(&addon, request).await` in process. The SDK checks
the manifest before it calls a handler. Declare each catalog extra and mark
required ones. For other resources, the first declaration of each resource
sets its type and ID filters.

## Optional Cargo features

Both features are off by default.

- `server` — mount `stremio_sdk::server::router(addon)` in Axum.
  Your application manages the listener and shutdown.
- `client` — create a `stremio_sdk::client::Client` with a
  `reqwest::ClientBuilder` and a manifest URL. Reuse it for
  `client.query(&request).await`. Keep the raw JSON for third-party fields.
  A typed `Stream` rejects unknown fields and multiple sources.
