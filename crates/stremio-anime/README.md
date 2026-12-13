# Stremio Anime

Run this add-on on the same machine as Stremio Desktop. It serves one
SubsPlease catalog with title search, posters and numbered episodes. Each show
uses its own episode numbers in season 1. The add-on omits batches and
non-numeric labels. The catalog sorts shows by title when it refreshes.
Streams list higher resolutions first. Duplicate hashes appear once. The
add-on omits a hash if the episode lists it at conflicting resolutions.

## Docker Compose

Run the commands from the workspace root in Bash. Use Docker Engine 28 or
later with Compose. To build the local image on Linux/amd64, use devenv
and jq. The build runs the add-on tests and produces a Docker archive.

```sh
archive=$(devenv build outputs.image | jq -er '."outputs.image"')
docker image load -i "$archive"
```

If you have a published release digest, you can skip the build. Set
`STREMIO_ANIME_IMAGE` to the full image reference from the release workflow
and run `docker pull "$STREMIO_ANIME_IMAGE"`. Compose defaults to
`stremio-anime:local`.

Choose one provider and put its token and a stable installation key in a
private directory outside the repository. Set `STREMIO_ANIME_PROVIDER` to
`torbox` or `realdebrid`. This example uses TorBox.

```bash
export ANIME_SECRETS_DIR="$HOME/.config/stremio-anime"
export STREMIO_ANIME_PROVIDER=torbox
install -d -m 700 "$ANIME_SECRETS_DIR"
key_file="$ANIME_SECRETS_DIR/install_key"
token_file="$ANIME_SECRETS_DIR/${STREMIO_ANIME_PROVIDER}_token"
if [[ ! -e "$key_file" ]]; then
  head -c 24 /dev/urandom | base64 | tr '+/' '-_' > "$key_file"
fi
if [[ ! -e "$token_file" ]]; then
  read -rsp "Provider token: " token
  printf '\n'
  printf '%s\n' "$token" > "$token_file"
  unset token
fi
chmod 444 "$key_file" "$token_file"
docker compose up -d --pull never
docker compose run --rm --no-deps addon url
```

The directory must stay private (mode 700). Compose mounts only the two
files. Their read permissions let UID 65532 read them with rootless Docker
as well. Paste the printed URL into the Stremio installer. Keep it private.
Use the same directory and provider for subsequent Compose commands.

Compose publishes the service only on `127.0.0.1:7010`. To use another host
port, export `STREMIO_ANIME_PORT` before both Compose commands. The container
still listens on `0.0.0.0:7010`. Use the default bridge network. Host
networking would expose the wildcard listener.

Keep one instance per account. On restart the key stays valid, but playback
tickets and transfer handles expire. Reload the stream list. To roll back,
pull the previous digest, set `STREMIO_ANIME_IMAGE` to that reference and
run `docker compose up -d --pull never` again.

## Native installation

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

Copy the private manifest URL from the `url` command into Stremio's add-on
installer. Keep the key in a private environment file to reuse the same
installation after a restart. The server listens on 127.0.0.1 at port 7010.
Set `STREMIO_ANIME_PORT` before both commands to change the port.

Each secret also accepts a file path. Use `STREMIO_ANIME_KEY_FILE`,
`TORBOX_TOKEN_FILE` or `REALDEBRID_TOKEN_FILE` in place of the corresponding
value. Set one source per secret. The server removes one final LF or CRLF.

## Addresses

`STREMIO_ANIME_BIND` sets the listener IP. Native runs default to
`127.0.0.1`. The image sets it to `0.0.0.0`. The port defaults to 7010.

`STREMIO_ANIME_BASE_URL` sets the origin used for the install URL, posters
and playback links. It defaults to `http://127.0.0.1` with
the client port.
Use a loopback HTTP origin or an HTTPS origin such as
`https://anime.example.org`. Omit credentials, paths, queries and fragments.

For a player on another device, set a reachable HTTPS origin. Use a trusted
reverse proxy on the Docker host. Forward `/a/`, `/poster/`, `/play/` and
`/notice/`. The last path serves a local video with playback instructions.
Disable URL logging and caching. Do not send GET health checks to playback
URLs. The server ignores Host and forwarded headers when it generates links.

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

### In-player message

Stremio's converter requires a finite duration. The add-on serves a small
MP4 with one frame held for 30 minutes, the lifetime of a playback ticket.
This gives you time to leave the player before it advances to the next
episode. The native Linux player can show the card without advancing the
episode position. Other players may record time spent on the card.

The file contains no account or release data. The server supports byte
ranges for player probes. No encoder runs in the container.

To change the message, edit [message.svg](media/message.svg) and run
[`scripts/render-message.sh`](../../scripts/render-message.sh) with librsvg,
DejaVu Sans and FFmpeg with libx264. Use `ffprobe` to check that the file
has one H.264 frame and a duration of 1800 seconds.
