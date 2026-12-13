# Stremio Anime

Run this add-on on the same machine as Stremio Desktop. It serves one
SubsPlease catalog with title search, posters and numbered episodes. Each show
uses its own episode numbers in season 1. The add-on omits batches and
non-numeric labels. The catalog sorts shows by title when it refreshes.
Streams list higher resolutions first. Duplicate hashes appear once. The
add-on omits a hash if the episode lists it at conflicting resolutions.

## Install

From the workspace root, build both programs. Set a private installation key
and choose one account. For TorBox, export `TORBOX_TOKEN` in the same shell.
For Real-Debrid, use `STREMIO_ANIME_PROVIDER=realdebrid` and `REALDEBRID_TOKEN`.

```sh
devenv shell -- cargo build -p stremio-anime -p stremio-inspect
export STREMIO_ANIME_KEY="$(head -c 24 /dev/urandom | base64 | tr '+/' '-_')"
export STREMIO_ANIME_PROVIDER=torbox
target/debug/stremio-anime url
target/debug/stremio-anime
```

Copy the private manifest URL from the first command into Stremio's add-on
installer. Keep the key in a private environment file to reuse the same
installation after a restart. The server listens on 127.0.0.1 at port 7010.
Set `STREMIO_ANIME_PORT` before both commands to change the port.

## Inspect

In a second shell with the same key and port, use the running server.
The manifest URL contains a secret. Arguments can appear in process listings.
Keep stream output private.

```sh
manifest=$(target/debug/stremio-anime url)
target/debug/stremio-inspect --url "$manifest" manifest
target/debug/stremio-inspect --url "$manifest" catalog series subsplease --extra search=Frieren
```

Use a returned show ID for `meta series <id>`, then a video ID for
`stream series <id>`. The CLI lists the choices without opening them.

## Playback

Catalog, poster, metadata, stream and HEAD requests do not access the account.
A GET on a playback URL can submit a transfer, including a player prefetch.
Only open releases you have permission to use. The server checks the episode,
resolution and hash against fresh inventory. It redirects to a temporary
link for one matching file. Media goes directly to the player.

Tickets expire after 30 minutes and can be evicted earlier. Reload the stream
list on HTTP 410. Retry the same URL on 503. A 409 indicates a file conflict.
On an uncertain write, check the account before retrying. Active transfer
handles are shared in memory for up to one hour of inactivity. Eviction and
process restarts can end that protection. No transfers are deleted on exit.
