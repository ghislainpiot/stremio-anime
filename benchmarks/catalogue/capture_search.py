"""Capture the reviewed public requests into a new, private directory."""

import hashlib
import json
import re
import sys
import time
from datetime import UTC, datetime
from pathlib import Path
from urllib.request import Request, urlopen

from search import HERE, rows


def fetch(url, post=None):
    headers = {"User-Agent": "Anime-search-dataset/1.0 (title audit)"}
    if post:
        headers.update({"Content-Type": "application/json", "Accept": "application/json"})
    request = Request(url, json.dumps(post).encode() if post else None, headers)
    time.sleep(2)
    with urlopen(request, timeout=90) as response:
        return response.read()


def release_check(group, slug, sid, raw):
    # Retain the evidence for edition boundaries. Discard download metadata.
    releases = json.loads(raw)
    names = [t for t in sorted(releases["episode"]) if not re.search(r" - [0-9.]+(v[0-9]+)?$", t)]
    entry = {
        "group": group,
        "slug": slug,
        "sid": sid,
        "observed_utc": datetime.now(UTC).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "sha256": hashlib.sha256(raw).hexdigest(),
        "episodes": len(releases["episode"]),
        "batches": len(releases["batch"]),
    }
    if names:
        entry["named"] = names
    return entry


def capture(directory):
    directory.mkdir(parents=True)
    for item in rows(HERE / "search-sources.jsonl"):
        raw = fetch(item["url"], item.get("post"))
        (directory / item["file"]).write_bytes(raw)
        if hashlib.sha256(raw).hexdigest() != item["sha256"]:
            print(f"{item['file']} changed after review")
    with (directory / "editions.jsonl").open("w", encoding="utf-8", newline="\n") as out:
        for item in rows(HERE / "editions.jsonl"):
            sid = item["sid"]
            raw = fetch(f"https://subsplease.org/api/?f=show&tz=UTC&sid={sid}")
            row = release_check(item["group"], item["slug"], sid, raw)
            if row["sha256"] != item["sha256"]:
                print(f"Check releases on {item['slug']}")
            print(json.dumps(row, ensure_ascii=False, separators=(",", ":")), file=out)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Usage: python3 capture_search.py NEW_DIRECTORY")
    capture(Path(sys.argv[1]))
