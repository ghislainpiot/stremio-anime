"""Check search sampling and work evidence against private source captures."""

import hashlib
import json
import re
import sys
import unicodedata
from collections import defaultdict
from datetime import date
from pathlib import Path

import aod
from search import CATALOG, HERE, key, rows


def normalize(text):
    return "".join(c for c in unicodedata.normalize("NFKC", text).casefold() if c.isalnum())


def ordered(ids, seed):
    return sorted(ids, key=lambda n: hashlib.sha256(f"{seed}\n{n}".encode()).digest())


def captures(directory):
    data = defaultdict(list)
    for source in rows(HERE / "search-sources.jsonl"):
        name = source["file"]
        path = directory / name
        if name == "aod.jsonl":
            continue  # aod.load checks this file.
        raw = path.read_bytes()
        if hashlib.sha256(raw).hexdigest() != source["sha256"]:
            raise ValueError(f"{name} changed after review")
        if name == "listing.html":
            slugs = re.findall(r'href="/shows/([^?#/"]+)/?"', raw.decode())
            data["slugs"] = {key(s): s for s in slugs}
        elif name.startswith("anilist"):
            data["titles"].extend(json.loads(raw)["data"]["Page"]["media"])
        else:
            data["pages" if name.startswith("pages") else "media"].extend(json.loads(raw))
    catalog = {data["slugs"][r["id"]]: r["titles"] for r in rows(CATALOG / "catalog.jsonl")}
    media = {m["id"]: Path(m["source_url"]).stem for m in data["media"]}
    # Different pages can reuse a poster. Keep each until its labels are checked.
    posters = defaultdict(list)
    for page in data["pages"]:
        slug = page["slug"]
        if slug in catalog and page["featured_media"]:
            poster = media[page["featured_media"]]
            posters[poster].append(
                {"slug": slug, "post": page["id"], "created": page["date_gmt"][:10], "poster": poster}
            )
    return catalog, posters, {m["id"]: m for m in data["titles"]}


def in_season(work, page):
    season = work["animeSeason"]
    month = {"WINTER": 2, "SPRING": 5, "SUMMER": 8, "FALL": 11}.get(season["season"], 0)
    created = date.fromisoformat(page["created"])
    delta = 12 * (created.year - season["year"]) + created.month - month
    return abs(delta) <= (22 if work["type"] == "MOVIE" else 3)


def eligible(work):
    return (
        work["type"] in {"TV", "ONA", "MOVIE"}
        and work["status"] == "FINISHED"
        and 2000 <= work["animeSeason"].get("year", 0) <= 2026
        and work["episodes"]
        and len(work["sources"]) >= 6
        and "hentai" not in work["tags"]
        and any(s.startswith("https://myanimelist.net/anime/") for s in work["sources"])
    )


def eligible_absence(work, names):
    film = work["type"] == "MOVIE"
    return (
        work.get("duration", {}).get("value", 0) >= (3000 if film else 1080)
        and (film or work["episodes"] >= 6)
        and min(map(len, names)) >= 3
        and any(re.search("[あ-んァ-ン]", n) for n in names)
        and "chinese animation" not in work["tags"]
        and work["picture"].startswith("https://cdn.myanimelist.net/")
    )


def draw(records, families, posters, catalog):
    plan = json.loads((HERE / "sampling.json").read_bytes())
    labels = {s: {normalize(t) for t in [s, *titles]} for s, titles in catalog.items()}
    index = set().union(*labels.values())
    names = {i: {normalize(t) for t in [r["title"], *r["synonyms"]]} for i, r in records.items()}
    art = {
        i: posters[Path(r["picture"]).stem]
        for i, r in records.items()
        if r["picture"].startswith("https://cdn.myanimelist.net/") and Path(r["picture"]).stem in posters
    }
    matches = {i: page for i, pages in art.items() for page in pages if names[i] & labels[page["slug"]]}
    listed = {families[i] for i in records if i in art or names[i] & index}
    pools = defaultdict(list)
    blocked = set(plan["excluded_components"])
    for i, row in records.items():
        if families[i] in blocked or not eligible(row):
            continue
        if i in matches:
            slug = matches[i]["slug"]
            if len(catalog[slug]) == 1 and in_season(row, matches[i]):
                pools["catalog"].append(i)
        elif (
            families[i] not in listed
            and eligible_absence(row, names[i])
            and not any(n in label for n in names[i] for label in index)
        ):
            pools["archive" if row["animeSeason"]["year"] < 2020 else "recent"].append(i)

    # Reserve the hand-reviewed edition challenges before sampling other families.
    selected = {"edition": plan["edition_anchors"]}
    blocked.update(families[i] for i in selected["edition"])
    for cohort, count in (("catalog", 195), ("recent", 36), ("archive", 36)):
        selected[cohort] = []
        for i in ordered(pools[cohort], "search-2026-v1"):
            if families[i] not in blocked:
                selected[cohort].append(i)
                blocked.add(families[i])
            if len(selected[cohort]) == count:
                break
    rejected = set(map(int, plan["rejected"]))
    if not rejected <= set().union(*selected.values()):
        raise ValueError("A rejected work was outside the sample")
    assignments = {}
    for cohort, ids in selected.items():
        for j, aid in enumerate(ordered(set(ids) - rejected, "search-split-2026-v1"), 1):
            assignments[aid] = cohort, "holdout" if j % 3 == 0 else "validation"
    if len({families[i] for i in assignments}) != len(assignments):
        raise ValueError("Two anchors share a connected component")
    return assignments, matches, names, index


def editions_from(path):
    # Repeating a request changes its observation time even when its content agrees.
    return {
        r["slug"]: {k: v for k, v in r.items() if k != "observed_utc"}
        for r in rows(path / "editions.jsonl")
    }


def audit(directory):
    catalog, posters, titles = captures(directory)
    records, families = aod.load(directory / "aod.jsonl")
    assignments, matches, aliases, index = draw(records, families, posters, catalog)
    works = {r["anilist"]: r for r in rows(HERE / "works.jsonl")}
    if set(assignments) != {i for i, w in works.items() if "anchor" not in w}:
        raise ValueError("Reviewed sample differs from the pinned draw")
    editions = editions_from(directory)
    if editions != editions_from(HERE):
        raise ValueError("Release evidence differs from the reviewed edition checks")
    for i, work in works.items():
        anchor = work.get("anchor", i)
        m = titles[i]
        start = date(**m["startDate"]).isoformat()
        fields = {k: v for k, v in m["title"].items() if v}
        if (
            assignments[anchor] != (work["cohort"], work["split"])
            or families[i] != families[anchor]
            or works[anchor]["group"] != work["group"]
            or work["mal"] != m["idMal"]
            or work["format"] != m["format"]
            or f"https://myanimelist.net/anime/{m['idMal']}" not in records[i]["sources"]
            or work["start"] != start
            or work["titles"] != fields
            or not set(work.get("synonyms", [])) <= set(m["synonyms"])
        ):
            raise ValueError(f"Source or split conflict for AniList {i}")

        page = work["page"]
        names = aliases[i] | {normalize(t) for t in [*fields.values(), *m["synonyms"]]}
        if page and "release" in page:
            valid = (
                page["release"] in editions[page["slug"]]["named"] and normalize(page["release"]) in names
            )
        elif page:
            age = (date.fromisoformat(page["created"]) - date.fromisoformat(start)).days
            compatible = 0 <= age <= 730 if m["format"] == "MOVIE" else abs(age) <= 14
            valid = matches[i] == page and compatible
        elif "review" in work:
            valid = not names & index and any(e["group"] == work["group"] for e in editions.values())
        else:
            valid = len(names) == work["aliases_checked"] and not any(
                n in label for n in names for label in index
            )
        if not valid:
            raise ValueError(f"Page evidence conflict for AniList {i}")
    print(f"Verified {len(works)} works from {len(assignments)} families")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Usage: python3 audit_search.py CAPTURE_DIRECTORY")
    audit(Path(sys.argv[1]))
