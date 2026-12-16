"""Export only public file paths and source evidence from verified batch metadata."""

import argparse
import json
import subprocess
import time
from datetime import UTC, datetime
from hashlib import sha1, sha256
from pathlib import Path
from urllib.parse import urlsplit


def key(*fields):
    return sha256("\0".join(map(str, fields)).encode()).hexdigest()[:16]


def require(condition, message):
    if not condition:
        raise ValueError(message)


def segment(raw):
    name = raw.decode()
    require(name not in ("", ".", "..") and not set(name) & set("/\\\0"), "invalid path component")
    return name


def verified_files(metadata, detail):
    import bencoder

    root = bencoder.decode(metadata)
    # Round-trip the entire capture first so we never hash a changed dictionary.
    require(bencoder.encode(root) == metadata, "noncanonical metadata")
    info = root[b"info"]
    require(sha1(bencoder.encode(info)).hexdigest() == detail["info_hash"].lower(), "v1 hash mismatch")
    prefix = segment(info[b"name"])
    sizes = {}
    for item in info[b"files"]:
        parts = list(map(segment, item[b"path"]))
        path = "/".join([prefix, *parts])
        size = item[b"length"]
        require(parts and size >= 0 and path not in sizes, "invalid file entry")
        sizes[path] = size

    total = sum(sizes.values())
    piece_size = info[b"piece length"]
    require(piece_size > 0 and total == detail["total_size"], "invalid total size")
    require(len(info[b"pieces"]) == 20 * ((total + piece_size - 1) // piece_size), "piece count mismatch")
    require(len(sizes) == detail["num_files"] > 1, "file count mismatch")
    if detail["files"]:
        reported = {f["filename"]: f["size"] for f in detail["files"]}
        relative = {name.split("/", 1)[1]: size for name, size in sizes.items()}
        # The feed can describe only the changed files of a revised batch.
        require(
            len(reported) == len(detail["files"])
            and any(reported.items() <= items.items() for items in (sizes, relative)),
            "file report mismatch",
        )
    return sizes


def read(archive, name, url):
    if archive:
        return (archive / name).read_bytes()
    # No redirects. Keep requests to both Anime Tosho hosts in one sequence.
    time.sleep(1.5)
    return subprocess.check_output(
        [
            "curl",
            "-q",
            "--silent",
            "--show-error",
            "--fail",
            "--max-time",
            "35",
            "--max-filesize",
            "8388608",
            "--globoff",
            "--proto",
            "=https",
            url,
        ]
    )


def release_data(archive, release, anidb):
    name = f"release-{release}.json"
    raw = read(archive, name, f"https://feed.animetosho.net/json?show=torrent&id={release}")
    detail = json.loads(raw)
    require(
        detail["id"] == release and detail["deleted"] is False and detail["is_batch"] is True,
        "unavailable batch",
    )
    require(detail["anidb_aid"] == anidb, "wrong anime")
    url = urlsplit(detail["torrent_url"])
    require(
        url.scheme == "https" and url.netloc == "storage.animetosho.net" and url.path.endswith(".torrent"),
        "no trusted metadata link",
    )
    metadata = read(archive, f"meta-{release}.bencode", url.geturl())
    paths = verified_files(metadata, detail)
    hashes = {"detail_sha256": sha256(raw).hexdigest(), "metadata_sha256": sha256(metadata).hexdigest()}
    return paths, detail["files"], hashes


def capture(mal, releases, archive):
    guide_raw = read(archive, f"guide-{mal}.json", f"https://api.ani.zip/mappings?mal_id={mal}")
    guide = json.loads(guide_raw)
    mapping = guide["mappings"]
    require(mapping["mal_id"] == mal, "guide identity mismatch")
    for release in releases:
        paths, reported, hashes = release_data(archive, release, mapping["anidb_id"])
        iid = key("inventory", release)
        files = sorted(({"id": key(iid, p), "path": p} for p in paths), key=lambda f: f["id"])
        when = (
            datetime.fromtimestamp((archive / f"release-{release}.json").stat().st_mtime, UTC)
            if archive
            else datetime.now(UTC)
        )
        yield {
            "inventory": {"id": iid, "files": files},
            "source": dict(
                inventory=iid,
                release=release,
                detail_date=when.date().isoformat(),
                mal=mal,
                anidb=mapping["anidb_id"],
                anilist=mapping["anilist_id"],
                reported=len(reported),
                **hashes,
                guide_sha256=sha256(guide_raw).hexdigest(),
            ),
            "titles": {
                n: e["title"]["en"]
                for n, e in guide["episodes"].items()
                if n.isdecimal()
                and (e.get("seasonNumber"), e.get("episodeNumber")) == (1, int(n))
                and (e.get("title") or {}).get("en")
            },
        }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--archive", type=Path, help="read a local archive of raw responses")
    mode.add_argument("--fetch", action="store_true", help="request public metadata")
    parser.add_argument("mal", type=int)
    parser.add_argument("release", type=int, nargs="+")
    args = parser.parse_args()
    for row in capture(args.mal, args.release, args.archive):
        print(json.dumps(row, ensure_ascii=False, separators=(",", ":")))
