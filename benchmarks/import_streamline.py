"""Reproduce the historical search and grouping controls from a local Streamline snapshot."""

import json
import sys
from hashlib import sha256
from pathlib import Path

from pack import write_pack


def key(text):
    return sha256(text.encode()).hexdigest()[:14]


def snapshot(path, expected):
    raw = path.read_bytes()
    if sha256(raw).hexdigest() != expected:
        raise SystemExit(f"Unexpected Streamline snapshot: {path}")
    return json.loads(raw)


def search(cases, dest):
    cards, queries, labels = [], [], []
    for case in cases:
        for card in case["cards"]:
            name, kind = card["name"], card["content_type"]
            item = key(card["id"])
            cards.append({"id": item, "titles": [name], "type": kind})
            for entry in card["entries"]:
                for query in entry["queries"]:
                    qid = key(kind + "\n" + query)
                    queries.append({"id": qid, "query": query, "type": kind})
                    labels.append(
                        {
                            "id": qid,
                            "acceptable": [item],
                            "group": case["id"],
                            "tags": ["exact" if query == name else "alternate", kind],
                            "reason": f"Streamline assigns {entry['id']} to the {kind} card {card['id']}.",
                        }
                    )

    # Preserve the order of the query-independent control, including case.
    cards.sort(key=lambda c: c["titles"][0])
    write_pack(dest, "search", "regression", queries, labels, catalog=cards, limit=50)


def grouping(cases, evidence, dest):
    sources = {f"anilist:{e['anilist_id']}": e for e in evidence["sources"]}
    inputs, labels = [], []
    for case in cases:
        groups = [[e["id"] for e in card["entries"]] for card in case["cards"]]
        ids = {entry: key("entry:" + entry) for group in groups for entry in group}
        entries = []
        for ref, item in ids.items():
            e = sources[ref]
            links = []
            for rel in e["relations"]:
                other = f"anilist:{rel['anilist_id']}"
                if other in ids:
                    links.append({"id": ids[other], "kind": rel["type"]})
            entries.append(
                {
                    "id": item,
                    "title": e["title"]["romaji"],
                    "year": e["year"],
                    "format": e["format"],
                    "relations": links,
                }
            )
        # Card order in the source would reveal the partition.
        entries.sort(key=lambda e: e["id"])
        qid = key("group:" + case["id"])
        inputs.append({"id": qid, "entries": entries})
        labels.append(
            {
                "id": qid,
                "groups": [[ids[x] for x in g] for g in groups],
                "group": case["id"],
                "tags": case["tags"],
                "reason": case["note"],
            }
        )
    write_pack(dest, "grouping", "regression", inputs, labels)


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit("Usage: import_streamline.py SOURCE_DIRECTORY NEW_DIRECTORY")
    source, output = map(Path, sys.argv[1:])
    golden = snapshot(
        source / "golden.json", "c6de04085c61c08d1c0211ff95515bc05de23f54e2843fc17ee63f4e6f61b4df"
    )
    evidence = snapshot(
        source / "evidence.json", "789f83f01ea0fa745c133a9b1f036f5984e0500e1c635b96e1bb84091ebaca54"
    )
    output.mkdir()
    search(golden["cases"], output / "streamline")
    grouping(golden["cases"], evidence, output / "grouping")
