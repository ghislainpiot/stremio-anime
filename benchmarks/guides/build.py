"""Build one episode mapping pack from reviewed positions and public guide captures."""

import argparse
import csv
import json
import sys
import time
import unicodedata
from datetime import date
from functools import cache
from hashlib import sha256
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from pack import write_pack


def key(text):
    return sha256(text.encode()).hexdigest()[:12]


def title(text):
    return "".join(c for c in unicodedata.normalize("NFKC", text).casefold() if c.isalnum())


def fetch(url):
    request = Request(url, headers={"User-Agent": "stremio-anime benchmark data collection"})
    for attempt in range(3):
        time.sleep(1)
        try:
            with urlopen(request, timeout=30) as response:
                return response.read()
        except HTTPError as error:
            if error.code != 429 or attempt == 2:
                raise
            time.sleep(int(error.headers.get("Retry-After", "10")))


def check_evidence(tv, episodes, guide, season, number, offset):
    ep = tv[season, number]
    local = number + offset
    name = title(ep["name"])
    if not name or sum(title(e["name"]) == name for e in tv.values()) != 1:
        raise ValueError(f"Non-unique TVmaze title at {ep['id']}")
    matches = [k for k, e in episodes.items() if title(e["title"]["en"]) == name]
    if matches != [(guide, local)]:
        raise ValueError(f"Check the guide and position for TVmaze {ep['id']}, found {matches}")
    for d in (-1, 1):
        neighbor = tv.get((season, number + d))
        other = episodes.get((guide, local + d))
        if neighbor and other:
            # The Apocrypha guides differ on a leading article in the preceding title.
            name = title(neighbor["name"].removeprefix("The "))
            if name and name == title(other["title"]["en"].removeprefix("The ")):
                return ep, local
    raise ValueError(f"No adjacent title confirms TVmaze {ep['id']}")


def describe(ep, guide, local, target, candidates):
    aired = date.fromisoformat(ep["airdate"])

    def gap(day):
        return abs((date.fromisoformat(day) - aired).days)

    dates = [c["air_date"] for c in candidates if c["air_date"]]
    closest = min(map(gap, dates), default=None)
    name = f" “{ep['name']}”" if len(ep["name"]) <= 65 else ""
    reason = (
        f"TVmaze {ep['id']} matches AniZip {guide} episode {local} by the unique "
        f"title{name} and an adjacent title."
    )
    if not target:
        tags = ["outside-pool"]
        if closest is not None and closest <= 1:
            tags.append("near-date-absence")
        if dates and min(dates) <= ep["airdate"] <= max(dates):
            tags.append("within-range-absence")
        return tags, reason + " The supplied guides omit that entry."
    tags = ["same-number" if ep["number"] == local else "number-offset"]
    if not target["air_date"]:
        return tags + ["missing-date"], reason + " Its mapped date is missing."
    if dates.count(target["air_date"]) > 1:
        tags.append("shared-air-date")
    days = gap(target["air_date"])
    if days:
        tags.append("date-shift")
        reason += f" The dates differ by {days} day" + ("." if days == 1 else "s.")
        if closest > 1:
            tags.append("distant-match")
        if closest < days:
            tags.append("misleading-date")
    return tags, reason


def build(args):
    sources = {}

    @cache
    def capture(name, url):
        path = args.cache / (name + ".json")
        if args.fetch and not path.exists():
            args.cache.mkdir(parents=True, exist_ok=True)
            path.write_bytes(fetch(url))
        raw = path.read_bytes()
        sources[url] = sha256(raw).hexdigest()
        return json.loads(raw)

    @cache
    def guide_data(aid):
        g = capture(f"anilist-{aid}", f"https://api.ani.zip/mappings?anilist_id={aid}")
        rows = {int(k): e for k, e in g["episodes"].items() if k.isdigit()}
        if (
            g["mappings"]["anilist_id"] != aid
            or not rows
            or set(rows) != set(range(1, g["episodeCount"] + 1))
            or any(str(n) != e["episode"] for n, e in rows.items())
        ):
            raise ValueError(f"Incomplete guide {aid}")
        if any(not e["title"].get("en") for e in rows.values()):
            raise ValueError(f"Missing episode title in guide {aid}")
        show = g["titles"].get("en") or g["titles"]["ja"]
        return g["mappings"]["thetvdb_id"], show, rows

    @cache
    def series(tvdb):
        show = capture(f"lookup-{tvdb}", f"https://api.tvmaze.com/lookup/shows?thetvdb={tvdb}")
        sid = show["id"]
        rows = capture(f"episodes-{sid}", f"https://api.tvmaze.com/shows/{sid}/episodes")
        by_position = {(e["season"], e["number"]): e for e in rows}
        if len(rows) != len(by_position) or show["externals"]["thetvdb"] != tvdb:
            raise ValueError(f"Check TVmaze series {sid}")
        return show["name"], by_position

    cases = {}
    outcomes = {}
    with Path(__file__).with_name(args.split + ".tsv").open(encoding="utf-8") as plan:
        for row in csv.DictReader(plan, delimiter="\t"):
            guide, season, offset = (int(row[k]) for k in ("reference", "season", "offset"))
            supplied = sorted(map(int, row["guides"].split(",")))
            if len(set(supplied)) != len(supplied):
                raise ValueError(f"Repeated guide in {supplied}")
            show, tv = series(guide_data(guide)[0])
            episodes, choices = {}, {}
            for aid in set(supplied) | {guide}:
                _, name, entries = guide_data(aid)
                for n, e in entries.items():
                    episodes[aid, n] = e
                    if aid in supplied:
                        cid = key(f"anilist-{aid}-local-{n}")
                        choices[aid, n] = {
                            "id": cid,
                            "show": name,
                            "number": n,
                            "air_date": e.get("airDate"),
                        }
            candidates = sorted(choices.values(), key=lambda c: c["id"])
            visible = {(c["show"], c["number"], c["air_date"]) for c in candidates}
            if len(visible) != len(candidates):
                raise ValueError(f"Indistinguishable options in {supplied} need manual review")
            for number in map(int, row["episodes"].split(",")):
                # A batch matcher could compare nested pools for the same request.
                position = (show, season, number)
                if position in cases:
                    raise ValueError(f"Repeated public episode {position}")
                ep, local = check_evidence(tv, episodes, guide, season, number, offset)
                target = choices.get((guide, local))
                for scope in (show, tuple(supplied)):
                    outcomes.setdefault(scope, set()).add(bool(target))
                tags, reason = describe(ep, guide, local, target, candidates)
                if any(c["air_date"] is None for c in candidates):
                    tags.append("incomplete-dates")
                case_id = key(f"tvmaze-episode-{ep['id']}-guide-" + "-".join(map(str, supplied)))
                request = {"show": show, "season": season, "number": number, "air_date": ep["airdate"]}
                cases[position] = (
                    {"id": case_id, "episode": request, "candidates": candidates},
                    {
                        "id": case_id,
                        "expected": "pick" if target else "no_match",
                        "acceptable": [target["id"]] if target else [],
                        "group": row["group"],
                        "tags": tags,
                        "reason": reason,
                    },
                )
    for scope, verdicts in outcomes.items():
        if len(verdicts) < 2:
            raise ValueError(f"Include both matches and absences for {scope}")
    dest = args.output / ("mapping-" + args.split)
    attribution = (
        "Adapted from TVmaze (https://www.tvmaze.com/api#licensing), "
        "CC BY-SA 4.0 (https://creativecommons.org/licenses/by-sa/4.0/), and AniZip."
    )
    inputs, judgments = zip(*cases.values())
    coverage = {tag for row in judgments for tag in row["tags"]}
    missing = {"near-date-absence", "distant-match", "number-offset", "incomplete-dates"} - coverage
    if missing:
        raise ValueError(f"Missing mapping coverage {sorted(missing)}")
    write_pack(
        dest, "mapping", args.split, inputs, judgments, attribution=attribution, revision=args.revision
    )
    checks = "".join(f"{sources[url]}  {url}\n" for url in sorted(sources))
    (dest / "sources.sha256").write_bytes(checks.encode())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("split", choices=("validation", "holdout"))
    parser.add_argument("cache", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--revision", type=int, default=1)
    parser.add_argument("--fetch", action="store_true", help="Fetch missing public captures")
    build(parser.parse_args())
