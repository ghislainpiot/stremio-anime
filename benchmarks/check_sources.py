"""Check source identities across the development, validation and holdout sets."""

import argparse
import csv
import json
import re
from pathlib import Path

from catalogue.aod import load
from catalogue.grouping import load_crosswalk, memberships

ROOT = Path(__file__).resolve().parent


def jsonl(path):
    return map(json.loads, (ROOT / path).read_bytes().splitlines())


def sources(split):
    original = split == "development"
    suffix = "" if original else "-" + split
    files = json.loads((ROOT / f"files{suffix}/sources.json").read_bytes())
    mapping = (ROOT / f"mapping{suffix}/sources.sha256").read_text()
    anime = set(map(int, re.findall(r"anilist_id=(\d+)", mapping)))
    if original:
        releases = json.loads((ROOT / "ranking/sources.json").read_bytes())
        anime.update(r["anilist"] for r in files["guides"])
        for pack in ("streamline", "search"):
            for row in jsonl(f"{pack}/judgments.jsonl"):
                anime.update(map(int, re.findall(r"(?:AniList |anilist:)(\d+)", row["reason"])))
        # Secondary labels in the old pack cite the provider page only.
        anime.update(
            [
                140660,
                158895,
                147216,
                146321,
                235,
                157692,
                112649,
                206875,
                137667,
                171026,
                141774,
                123474,
                132055,
                135866,
                21613,
            ]
        )
        yield ("MAL", 40750)  # Kaifuku has no AniList entry in the snapshot.
    else:
        releases = list(jsonl(f"ranking{suffix}/sources.jsonl"))
        anime.update(w["anilist"] for w in jsonl("catalogue/works.jsonl") if w["split"] == split)
        for name, _, groups in memberships():
            if name == split:
                anime.update(i for group in groups for i in group)
        with (ROOT / f"guides/{split}.tsv").open() as f:
            for row in csv.DictReader(f, delimiter="\t"):
                anime.update(map(int, row["guides"].split(",") + [row["reference"]]))
    for row in files["inventories"] + releases:
        if not original:
            anime.add(row["anilist"])
        yield ("Anime Tosho", row["release"])
        if row.get("metadata_sha256"):
            yield ("metadata", row["metadata_sha256"])
    for aid in anime:
        yield ("AniList", aid)
    for show in re.findall(r"tvmaze.com/shows/(\d+)/", mapping):
        yield ("TVmaze", show)


def aliases(record):
    for field, key in [("MAL", "mal_id"), ("TVDB", "tvdb_id"), ("IMDb", "imdb_id")]:
        values = record.get(key)
        for value in values if isinstance(values, list) else [values]:
            if value:
                yield (field, value)
    for kind, ids in (record.get("themoviedb_id") or {}).items():
        for value in ids if isinstance(ids, list) else [ids]:
            yield ("TMDB " + kind, value)


def check(database, mapping):
    records = load(database)[0] if database else {}
    crosswalk = load_crosswalk(mapping) if mapping else {}
    owners, links = {}, {}
    for split in ("development", "validation", "holdout"):
        ids = set(sources(split))
        works = {aid for kind, aid in ids if kind == "AniList"}
        for i in works:
            ids.update(aliases(crosswalk.get(i, {})))
            if records:
                for url in records[i]["sources"]:
                    links[url] = i
        for item in ids:
            owner = owners.setdefault(item, split)
            if owner != split:
                raise ValueError(f"{item} belongs to {owner} and {split}")
        batches = sum(kind == "Anime Tosho" for kind, _ in ids)
        print(f"{split}: {len(works)} AniList IDs, {batches} source batches")
    # Crossover titles connect thousands of works transitively. Check direct
    # edges between the actual selections and inspect franchise keys separately.
    for i in set(links.values()):
        for url in records[i]["relatedAnime"]:
            j = links.get(url)
            if j and owners["AniList", i] != owners["AniList", j]:
                raise ValueError(f"related titles in different splits: {i} and {j}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--database", type=Path, help="check direct Anime Offline Database relations")
    parser.add_argument("--mapping", type=Path, help="check TVDB, TMDB, MAL and IMDb IDs")
    args = parser.parse_args()
    check(args.database, args.mapping)
