"""Replay the reviewed file requests without a candidate or a network connection."""

import argparse
import json
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

import holdout
import validation
from capture import key, require

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))
from pack import write_pack


def compact(data):
    return json.dumps(data, ensure_ascii=False, separators=(",", ":"))


def video(path):
    return Path(path).suffix.lower() in {".mkv", ".mp4", ".avi", ".m4v", ".webm", ".ts"}


class Batch:
    def __init__(self, record, group, tags):
        self.inventory = record["inventory"]
        self.iid = self.inventory["id"]
        self.source = dict(record["source"], group=group)
        self.titles = record.get("titles", {})
        self.tags = {"verified", *tags.split()}
        self.paths = {f["path"]: f["id"] for f in self.inventory["files"]}
        self.inputs, self.labels = [], []
        require(
            self.iid == self.source["inventory"] == key("inventory", self.source["release"]), "inventory ID"
        )
        require(len(self.paths) == len(self.inventory["files"]), "duplicate path")
        require(all(key(self.iid, p) == fid for p, fid in self.paths.items()), "file ID")

    def one(self, snippet):
        matches = [p for p in self.paths if snippet in p]
        require(len(matches) == 1, f"{self.source['release']} has {len(matches)} matches for {snippet!r}")
        return matches[0]

    def add(self, target, witnesses, reason, tags):
        require(len(set(witnesses)) == len(witnesses) and all(map(video, witnesses)), "invalid witnesses")
        case = key(self.iid, compact(dict(sorted(target.items()))))
        expected = "pick" if len(witnesses) == 1 else "uncertain" if witnesses else "no_match"
        self.inputs.append({"id": case, "inventory": self.iid, "target": target})
        self.labels.append(
            {
                "id": case,
                "expected": expected,
                "acceptable": [self.paths[witnesses[0]]] if expected == "pick" else [],
                "group": self.source["group"],
                "tags": sorted(self.tags | set(tags.split())),
                "reason": reason,
            }
        )

    def episodes(self, season, numbers, snippets, reason, tags="", *, source=None):
        require(snippets and numbers, "episode evidence is required")
        for n in numbers:
            target = {"season": season, "episode": n} if season else {"episode": n}
            markers = [s.format(n=n) for s in snippets]
            paths = [(source or self).one(s) for s in markers]
            why = reason.format(n=n)
            if source:
                require(source.source["group"] == self.source["group"], "wrong source group")
                require(len(paths) == 1 and video(paths[0]), "invalid external witness")
                require(not any(markers[0] in p for p in self.paths), "external label also present here")
                why += f" Release {source.source['release']} has episode {n}."
                paths = []
            kind = "season" if season else "number-only"
            self.add(target, paths, why, f"episode {kind} {tags}")

    def titles_at(self, numbers, label="S01E{n:02}"):
        def fold(text):
            return "".join(c for c in text.casefold() if c.isalnum())

        for n in numbers:
            title = self.titles[str(n)]
            by_title = [p for p in self.paths if fold(title) in fold(Path(p).stem)]
            require(by_title == [self.one(label.format(n=n))], f"title mismatch at {n}: {title}")
            self.source.setdefault("titles", {})[str(n)] = title
            reason = f"AniZip MAL {self.source['mal']} lists “{title}” at episode {n}. One filename agrees."
            self.add({"season": 1, "episode": n}, by_title, reason, "episode season title-check")

    def path(self, snippet, *, basename=False, source=None):
        original = (source or self).one(snippet)
        name = Path(original).name
        matches = [p for p in self.paths if video(p) and Path(p).name == name]
        tags = "path basename" if basename else "path full-path"
        if source:
            require(
                not matches and video(original) and source.source["group"] == self.source["group"],
                "bad external witness",
            )
            why = f"Release {source.source['release']} has this video. Its basename is absent here."
            tags += " other-release"
        elif not video(original):
            require(not matches, "sidecar matches a video")
            why = "The requested path names a non-video file in this inventory."
            tags += " non-video"
        elif len(matches) > 1:
            tags += " duplicate-basename"
            why = f"{len(matches)} videos share this basename. " + (
                "The request omits the folder." if basename else "The folder identifies one video."
            )
        else:
            why = "Only one video in this batch has this basename."
        if not basename and original in matches:
            matches = [original]
        self.add({"path": name if basename else original}, matches, why, tags)


def load(pack):
    sources = json.loads((pack / "sources.json").read_bytes())["inventories"]
    inventories = {
        r["id"]: r for r in map(json.loads, (pack / "inventories.jsonl").read_bytes().splitlines())
    }
    for row in sources:
        titles = row.pop("titles", {})
        yield {"source": row, "inventory": inventories[row["inventory"]], "titles": titles}


def build(directory, split, records, revision):
    captures = {r["source"]["release"]: r for r in records}
    batches = {}

    def batch(release, group, tags=""):
        require(release not in batches, f"duplicate release {release}")
        batches[release] = Batch(captures[release], group, tags)
        return batches[release]

    {"validation": validation, "holdout": holdout}[split].review(batch)
    ordered = sorted(batches.values(), key=lambda b: b.iid)
    require(all(b.inputs for b in ordered), "unused inventory")
    inputs = [row for b in ordered for row in b.inputs]
    require(len({r["id"] for r in inputs}) == len(inputs), "duplicate request")
    write_pack(
        directory,
        "files",
        split,
        inputs,
        (row for b in ordered for row in b.labels),
        inventories=(b.inventory for b in ordered),
        revision=revision,
    )
    evidence = {"inventories": [b.source for b in ordered]}
    (directory / "sources.json").write_text(json.dumps(evidence, indent=2, ensure_ascii=False) + "\n")
    print(f"{split} built {len(inputs)} cases in {len(ordered)} inventories")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("split", choices=("validation", "holdout"))
    parser.add_argument("--captures", type=Path, help="JSONL export from capture.py")
    parser.add_argument(
        "--output", type=Path, help="write the pack under this directory instead of checking"
    )
    parser.add_argument("--revision", type=int, default=1)
    args = parser.parse_args()
    pack = ROOT / f"files-{args.split}"
    records = list(load(pack)) if pack.exists() else []
    if args.captures:
        records.extend(map(json.loads, args.captures.read_bytes().splitlines()))
    if args.output:
        build(args.output / pack.name, args.split, records, args.revision)
    else:
        with TemporaryDirectory() as temp:
            generated = Path(temp) / pack.name
            build(generated, args.split, records, args.revision)
            for path in generated.iterdir():
                require(path.read_bytes() == (pack / path.name).read_bytes(), f"changed {path.name}")
