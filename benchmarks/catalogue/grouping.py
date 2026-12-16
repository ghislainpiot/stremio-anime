"""Build grouping cases from reviewed memberships and two pinned public files."""

import csv
import hashlib
import json
import sys
from itertools import combinations
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from catalogue.aod import load
from pack import write_pack

CROSSWALK_SHA256 = "4e64548dfe023af4d978f303d10179610bb8b512c31ab1c6731dac756083ef19"
CREDIT = (
    "Adapted from manami-project/anime-offline-database 2026-27 "
    "(ODbL 1.0, DbCL 1.0, https://github.com/manami-project/anime-offline-database/blob/2026-27/LICENSE). "
    "Membership checks use Fribb/anime-lists at aeaaf9b5."
)


def key(text):
    return hashlib.sha256(text.encode()).hexdigest()[:14]


def memberships():
    with (HERE / "groups.tsv").open(encoding="utf-8") as source:
        for row in csv.DictReader(source, delimiter="\t"):
            yield (
                row["split"],
                row["group"],
                [[int(i) for i in group.split(",")] for group in row["groups"].split()],
            )


def check_groups(groups, records, crosswalk):
    # Related records can be distinct works. Cross-check both joins and splits.
    owners = {i: n for n, group in enumerate(groups) for i in group}
    series = {}
    for i, owner in owners.items():
        if records[i]["type"] == "MOVIE":
            if len(groups[owner]) != 1:
                raise ValueError(f"movie {i} has other members")
            continue
        row = crosswalk[i]
        series[i] = (row["tvdb_id"], row["themoviedb_id"]["tv"])
        if not all(series[i]):
            raise ValueError(f"missing series ID for {i}")
    for a, b in combinations(series, 2):
        if any((x == y) != (owners[a] == owners[b]) for x, y in zip(series[a], series[b])):
            raise ValueError(f"disputed membership for {a} and {b}")
    return len(set(series.values()))


def make_case(name, groups, records, crosswalk):
    series = check_groups(groups, records, crosswalk)
    ids = {i: key(f"entry:anilist:{i}") for group in groups for i in group}
    # Read only edges between these entries. Export no external identifiers.
    links = {url: ids[i] for i in ids for url in records[i]["sources"]}
    entries = []
    for i, item in ids.items():
        row = records[i]
        others = {links[u] for u in row["relatedAnime"] if u in links and links[u] != item}
        entries.append(
            {
                "id": item,
                "title": row["title"],
                "year": row["animeSeason"]["year"],
                "format": row["type"],
                "relations": [{"id": other, "kind": "RELATED"} for other in sorted(others)],
            }
        )
    entries.sort(key=lambda entry: entry["id"])
    tags = ["multiple-series" if series > 1 else "one-series"]
    if any(e["format"] == "MOVIE" for e in entries):
        tags.append("movie")
    if any(e["format"] in {"OVA", "SPECIAL"} for e in entries):
        tags.append("bonus")
    if any(len(g) > 1 for g in groups):
        tags.append("join")
    reason = (
        f"The TVDB and TMDB fields agree on {series} series. "
        "Keep the seasons and bonus entries with their series."
    )
    if "movie" in tags:
        reason += " Give each film its own group."
    qid = key("group:" + name)
    return (
        {"id": qid, "entries": entries},
        {
            "id": qid,
            "groups": [[ids[i] for i in g] for g in groups],
            "group": name,
            "tags": tags,
            "reason": reason,
        },
    )


def load_crosswalk(mapping):
    raw = mapping.read_bytes()
    if hashlib.sha256(raw).hexdigest() != CROSSWALK_SHA256:
        raise ValueError("unexpected anime-list-full.json revision")
    return {r["anilist_id"]: r for r in json.loads(raw) if "anilist_id" in r}


def build(database, mapping, output):
    records, families = load(database)
    crosswalk = load_crosswalk(mapping)
    cases = {"validation": [], "holdout": []}
    used = set()
    for split, name, groups in memberships():
        (family,) = {families[i] for g in groups for i in g}
        if family in used:
            raise ValueError(f"{name} reuses component {family}")
        used.add(family)
        cases[split].append(make_case(name, groups, records, crosswalk))
    for split, rows in cases.items():
        inputs, labels = zip(*rows)
        write_pack(output / f"grouping-{split}", "grouping", split, inputs, labels, attribution=CREDIT)


if __name__ == "__main__":
    if len(sys.argv) != 4:
        raise SystemExit("Usage: grouping.py DATABASE.jsonl ANIME-LIST-FULL.json OUTPUT")
    build(*map(Path, sys.argv[1:]))
