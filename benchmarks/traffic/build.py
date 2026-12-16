"""Build a private episode mapping pack from proxy and Streamline logs."""

import argparse
import json
import os
import sys
from collections import defaultdict
from datetime import UTC, date, datetime
from functools import cache
from hashlib import sha256
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from catalogue.aod import load
from catalogue.grouping import load_crosswalk
from check_sources import aliases, sources
from guides.build import fetch, key
from pack import write_pack
from traffic.streamline import read

CREDIT = (
    "Series from Cinemeta, local guides from AniZip. "
    "Series links use Fribb/anime-lists aeaaf9b5. "
    "Split checks use manami-project/anime-offline-database 2026-27."
)


def reserved(records, crosswalk):
    """Keep evaluation works, their aliases and direct relations out of development."""
    ids = set(sources("validation")) | set(sources("holdout"))
    works = [i for kind, i in ids if kind == "AniList"]
    links, neighbors = set(), set()
    for i in works:
        ids.update(aliases(crosswalk.get(i, {})))
        links.update(records[i]["sources"])
        neighbors.update(records[i]["relatedAnime"])
    for i, row in records.items():
        if links.intersection(row["relatedAnime"]) or neighbors.intersection(row["sources"]):
            ids.add(("AniList", i))
    return ids


def series_index(crosswalk, blocked):
    series, guides = defaultdict(set), defaultdict(set)
    for i, row in crosswalk.items():
        tvdb = row.get("tvdb_id")
        if not tvdb or row["type"] == "MOVIE":
            continue
        for kind, value in aliases(row):
            if kind == "IMDb":
                series[value].add(tvdb)
        if row["type"] in {"TV", "ONA", "TV Short"} and (row.get("season") or {}).get("tvdb"):
            guides[tvdb].add(i)
    index = {}
    for imdb, possible in series.items():
        if len(possible) != 1:
            continue
        (tvdb,) = possible
        pool = guides[tvdb]
        if not pool:
            continue
        if ("IMDb", imdb) in blocked or any(
            ("AniList", i) in blocked or blocked.intersection(aliases(crosswalk[i])) for i in pool
        ):
            index[imdb] = None
        else:
            index[imdb] = tvdb, sorted(pool)
    return index


def choices(tvdb, guides):
    rows = []
    for aid, guide in guides:
        mappings = guide["mappings"]
        episodes = {int(k): e for k, e in (guide.get("episodes") or {}).items() if k.isdigit()}
        if mappings["anilist_id"] != aid or set(episodes) != set(
            range(1, (guide.get("episodeCount") or 0) + 1)
        ):
            raise ValueError("unexpected or incomplete local guide")
        if not episodes:
            continue  # An announced season can have no published episodes.
        if mappings["thetvdb_id"] != tvdb:
            raise ValueError("local guide belongs to a different series")
        name = guide["titles"].get("en") or guide["titles"]["ja"]
        for number, row in episodes.items():
            if row["episode"] != str(number):
                raise ValueError("inconsistent guide numbering")
            day = row.get("airDate")
            candidate = {
                "id": key(f"anilist-{aid}-local-{number}"),
                "show": name,
                "number": number,
                "air_date": date.fromisoformat(day).isoformat() if day else None,
            }
            rows.append((candidate, row))
    if len({(c["show"], c["number"], c["air_date"]) for c, _ in rows}) != len(rows):
        raise ValueError("indistinguishable public candidates")
    return sorted(rows, key=lambda pair: pair[0]["id"])


def match(episode, series, rows):
    imdb, season, number = episode
    video_id = f"{imdb}:{season}:{number}"
    videos = [v for v in series["videos"] if v["id"] == video_id]
    if len(videos) != 1:
        return None
    video = videos[0]
    if (video.get("season"), video.get("episode")) != (season, number):
        return None
    episode_id = video.get("tvdb_id")
    if not episode_id or not video.get("released"):
        return None
    # Do not use Streamline's resolved ID or either example program's rule
    # (equal local number or equal date) as the answer.
    by_id = [c for c, e in rows if e.get("tvdbId") == episode_id]
    by_position = [
        c for c, e in rows if (e.get("seasonNumber"), e.get("episodeNumber")) == (season, number)
    ]
    if len(by_id) != 1 or by_position != by_id:
        return None
    released = datetime.fromisoformat(video["released"])
    if released.tzinfo is None:
        raise ValueError("missing time zone for episode release")
    day = released.astimezone(UTC).date().isoformat()
    (target,) = by_id
    tags = ["same-number" if target["number"] == number else "number-offset"]
    if not target["air_date"]:
        tags.append("missing-date")
    elif target["air_date"] != day:
        tags.append("date-shift")
    case_id = key("observed-episode-" + video_id)
    return (
        {
            "id": case_id,
            "episode": {
                "show": series["name"],
                "season": season,
                "number": number,
                "air_date": day,
            },
            "candidates": [c for c, _ in rows],
        },
        {
            "id": case_id,
            "expected": "pick",
            "acceptable": [target["id"]],
            "group": series["name"],
            "tags": tags,
            "reason": "The TVDB episode ID and seasonal position in Cinemeta each identify the same unique AniZip entry.",
        },
    )


def build(sample, index, directory, output, download=False):
    episodes, counters = sample
    audit = counters.copy()
    hashes = {}

    def capture(name, url):
        path = directory / (name + ".json")
        if download and not path.exists():
            directory.mkdir(mode=0o700, parents=True, exist_ok=True)
            path.write_bytes(fetch(url))
        raw = path.read_bytes()
        hashes[url] = sha256(raw).hexdigest()
        return json.loads(raw)

    @cache
    def metadata(imdb):
        tvdb, pool = index[imdb]
        series = capture(
            "cinemeta-" + imdb, f"https://v3-cinemeta.strem.io/meta/series/{imdb}.json"
        )["meta"]
        if series["id"] != imdb or series.get("tvdb_id") != tvdb:
            raise ValueError("Cinemeta series does not match the public crosswalk")
        guides = (
            (i, capture(f"anilist-{i}", f"https://api.ani.zip/mappings?anilist_id={i}"))
            for i in pool
        )
        return series, choices(tvdb, guides)

    cases = {}
    for episode in sorted(episodes):
        imdb, _, _ = episode
        if imdb not in index:
            audit["episodes without a unique series"] += 1
            continue
        if index[imdb] is None:
            audit["episodes reserved for evaluation"] += 1
            continue
        case = match(episode, *metadata(imdb))
        if case is None:
            audit["unverified episodes"] += 1
            continue
        # Different catalog IDs can point to the same local episode.
        _, label = case
        target = label["acceptable"][0]
        if target in cases:
            audit["duplicate episode aliases"] += 1
            continue
        cases[target] = case

    if not cases:
        raise ValueError("no independently verified requests")
    inputs, labels = zip(*cases.values())
    write_pack(output, "mapping", "development", inputs, labels, attribution=CREDIT, private=True)
    audit["verified episodes"] = len(cases)
    (output / "sources.sha256").write_text("".join(f"{hashes[u]}  {u}\n" for u in sorted(hashes)))
    (output / "audit.json").write_text(json.dumps(audit, indent=2, sort_keys=True) + "\n")
    return len(cases)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("database", type=Path)
    parser.add_argument("crosswalk", type=Path)
    parser.add_argument("cache", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument(
        "--journal", required=True, type=Path, help="Streamline journal in cat format"
    )
    parser.add_argument(
        "--fetch", action="store_true", help="Download missing public series guides"
    )
    args = parser.parse_args()
    os.umask(0o077)
    with args.journal.open(encoding="utf-8") as journal:
        sample = read(journal, sys.stdin)
    mapping = load_crosswalk(args.crosswalk)
    index = series_index(mapping, reserved(load(args.database)[0], mapping))
    cases = build(sample, index, args.cache, args.output, args.fetch)
    print(f"Verified episodes {cases}")
