#!/usr/bin/env bash
# Test a loaded image without credentials or external services.
set -euo pipefail
cd "$(dirname "$0")/.."
ANIME_SECRETS_DIR=$(mktemp -d)
export ANIME_SECRETS_DIR
export STREMIO_ANIME_PORT=${CHECK_PORT:-17011}
export STREMIO_ANIME_PROVIDER=torbox
export STREMIO_ANIME_IMAGE=stremio-anime:local
unset STREMIO_ANIME_BASE_URL STREMIO_ANIME_DOWNLOAD_POLICY

compose() {
    docker compose --env-file /dev/null -p "anime-test-$$" "$@"
}

cleanup() {
    compose down
    rm -rf -- "$ANIME_SECRETS_DIR"
}
trap cleanup EXIT

key=$(head -c 24 /dev/urandom | base64 | tr '+/' '-_')
token=container-test-token
printf '%s\n' "$key" > "$ANIME_SECRETS_DIR/install_key"
printf '%s\n' "$token" > "$ANIME_SECRETS_DIR/torbox_token"
# Compose bind-mounts files with their host modes. Only the owner can enter this directory.
chmod 444 "$ANIME_SECRETS_DIR"/*
compose up -d --pull never
id=$(compose ps -q addon)
docker inspect "$id" | jq -e '.[0] |
    .Config.User == "65532:65532" and .HostConfig.ReadonlyRootfs and
    .NetworkSettings.Ports["7010/tcp"][0].HostIp == "127.0.0.1"' >/dev/null

origin="http://127.0.0.1:$STREMIO_ANIME_PORT"
manifest=$(compose run --rm --no-deps -T addon url)
test "$manifest" = "$origin/a/$key/manifest.json"
curl --noproxy '*' -fsS --max-time 5 "$manifest" | jq -e '.catalogs[0].id == "subsplease"' >/dev/null
test "$(curl --noproxy '*' -sS --max-time 5 -o /dev/null -w '%{http_code}' "$origin/a/wrong/manifest.json")" = 404

notice="$origin/notice/preparing.mp4"
curl --noproxy '*' -fsS --max-time 5 "$notice" | cmp - crates/stremio-anime/media/message.mp4
test "$(curl --noproxy '*' -fsS --max-time 5 -r 0-31 -o /dev/null -w '%{http_code}' "$notice")" = 206

compose stop
test "$(docker inspect --format '{{.State.ExitCode}}' "$id")" = 0
logs=$(compose logs --no-color addon)
if grep -F -e "$key" -e "$token" -e 'debrid.operation' <<< "$logs" >/dev/null; then
    echo "Unexpected credentials or debrid activity in container logs" >&2
    exit 1
fi
