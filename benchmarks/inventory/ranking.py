"""Build policy cases from per-file observations, with optional metadata verification."""

import argparse
import json
import re
import sys
from collections import defaultdict
from pathlib import Path

from capture import key, release_data, require

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from pack import write_pack

LANGUAGES = {
    "English": "en",
    "Japanese": "ja",
    "日本語": "ja",
    "French": "fr",
    "German": "de",
    "Spanish": "es",
    "Portuguese": "pt",
}


def tracks(text):
    heights, audio = [], set()
    for section in re.split(r"\n\s*\n", text):
        heading, *rows = section.splitlines() or [""]
        fields = {}
        for row in rows:
            name, sep, value = row.partition(" : ")
            if sep and name.strip() in {"Height", "Title", "Language"}:
                require(name.strip() not in fields, "duplicate track field")
                fields[name.strip()] = value.strip()
        if heading.startswith("Video") and "Height" in fields:
            value = fields["Height"].removesuffix(" pixels").replace(" ", "")
            heights.append(int(value))
        if heading.startswith("Audio") and "commentary" not in fields.get("Title", "").lower():
            language = fields.get("Language")
            if language and language != "Unknown":
                audio.add(LANGUAGES[language])
    require(len(heights) <= 1, "multiple video tracks")
    return (heights[0] if heights else None), sorted(audio) or None


def observe(spec, archive):
    rid = spec["release"]
    sizes, reported, hashes = release_data(archive, rid, spec["anidb"])
    reports = {f["filename"]: f for f in reported}
    files = []
    for episode in range(spec["first"], spec["last"] + 1):
        marker = spec["marker"].format(n=episode).casefold()
        matches = [
            p
            for p in sizes
            if marker in Path(p).name.casefold()
            and Path(p).suffix.lower() in {".mkv", ".avi", ".mp4", ".m4v"}
        ]
        require(len(matches) == 1, f"release {rid}, episode {episode}: check the selection")
        path = matches[0]
        report = reports.get(path) or reports.get(path.partition("/")[2]) or {}
        require(not report or report["size"] == sizes[path], "wrong file size")
        height, audio = tracks((report.get("info") or {}).get("mediainfo") or "")
        files.append(
            {
                "episode": episode,
                "path": path,
                "source_file_id": report.get("id"),
                "bytes": sizes[path],
                "height": height,
                "audio": audio,
            }
        )
    return dict(**hashes, files=files)


def policies(episode, releases):
    # Vary the constraint independently of the best file. Include exact boundaries.
    yield {"max_bytes": 2_000_000_000, "prefer": "resolution" if episode % 2 else "size"}
    sizes = sorted(r["bytes"] for r in releases)
    yield [
        {"max_bytes": 500_000_000, "prefer": "resolution", "audio": "ja"},
        {"max_bytes": 1_000_000_000, "prefer": "size", "audio": "en"},
        {"max_bytes": sizes[len(sizes) // 2], "prefer": "resolution"},
        {"max_bytes": 350_000_000, "prefer": "size"},
        {"max_bytes": 1_000_000_000, "prefer": "resolution", "audio": "en"},
    ][episode % 5]


def judge(group, episode, releases, policy):
    ranks = defaultdict(list)
    excluded = []
    for r in releases:
        if r["bytes"] > policy["max_bytes"] or (
            "audio" in policy and policy["audio"] not in (r["audio"] or [])
        ):
            excluded.append(r["id"])
            continue
        metric = r["bytes"] if policy["prefer"] == "size" else -(r["height"] or 0)
        ranks[metric].append(r["id"])
    tiers = [sorted(ranks[n]) for n in sorted(ranks)]
    tags = {policy["prefer"]}
    if "audio" in policy:
        tags.add("audio")
    if not tiers:
        tags.add("none-eligible")
    elif len(tiers[0]) > 1:
        tags.add("tie")
    if len(tiers) >= 3:
        tags.add("ordered-alternatives")
    for r in releases:
        if not r["height"]:
            tags.add("unknown-height")
        if not r["audio"]:
            tags.add("unknown-audio")
        if r["bytes"] > policy["max_bytes"]:
            tags.add("over-budget")
        if r["bytes"] == policy["max_bytes"]:
            tags.add("inclusive-cap")
    reason = f"S1E{episode}. "
    if not tiers:
        reason += "No file meets all requirements."
    elif policy["prefer"] == "size":
        reason += f"The smallest eligible file has {min(ranks):,} bytes."
    elif min(ranks):
        reason += f"The highest confirmed eligible video has {-min(ranks)} lines."
    else:
        reason += "All eligible heights are unknown. The eligible files tie."
    qid = key(group, 1, episode, json.dumps(policy, separators=(",", ":"), sort_keys=True))
    ordered = sorted(releases, key=lambda r: key(qid, r["id"]))
    return (
        {"id": qid, "policy": policy, "releases": ordered},
        {
            "id": qid,
            "tiers": tiers,
            "forbidden": sorted(excluded),
            "group": group,
            "tags": sorted(tags),
            "reason": reason,
        },
    )


def build(split, output, archive=None, fetch=False):
    rows = ROOT / f"ranking-{split}" / "sources.jsonl"
    episodes = defaultdict(list)
    for batch in map(json.loads, rows.read_bytes().splitlines()):
        if fetch or archive:
            for field, value in observe(batch, archive).items():
                require(value == batch[field], f"release {batch['release']}: changed {field}")
        for f in batch["files"]:
            fid = key(batch["release"], f["path"])
            episodes[batch["group"], f["episode"]].append(
                {"id": fid, "bytes": f["bytes"], "height": f["height"], "audio": f["audio"]}
            )
    cases = [
        judge(group, n, releases, policy)
        for (group, n), releases in episodes.items()
        for policy in policies(n, releases)
    ]
    inputs, labels = zip(*cases)
    write_pack(output / f"ranking-{split}", "ranking", split, inputs, labels)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--archive", type=Path, help="check the original raw responses")
    mode.add_argument("--fetch", action="store_true", help="request and compare public metadata")
    args = parser.parse_args()
    for split in ("validation", "holdout"):
        build(split, args.output, args.archive, args.fetch)
