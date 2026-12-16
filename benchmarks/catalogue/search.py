"""Build both search packs from reviewed title and page evidence."""

import csv
import json
import sys
from collections import Counter
from hashlib import sha256
from pathlib import Path

HERE = Path(__file__).resolve().parent
CATALOG = HERE.parent / "search"
sys.path.insert(0, str(HERE.parent))
from pack import write_pack

ATTRIBUTION = (
    "Titles from AniList (https://anilist.co/). Pages from SubsPlease "
    "(https://subsplease.org/shows/). Adapted from Anime Offline Database "
    "2026-27 (https://github.com/manami-project/anime-offline-database/"
    "blob/2026-27/LICENSE), ODbL 1.0 and DbCL 1.0."
)


def key(text):
    return sha256(text.encode()).hexdigest()[:14]


def rows(path):
    return [json.loads(line) for line in path.read_bytes().splitlines()]


def related_pages(catalog):
    pages = {}
    used = set()
    with (HERE / "related.tsv").open() as f:
        for row in csv.DictReader(f, delimiter="\t"):
            ids = {key(slug) for slug in row["pages"].split()}
            if len(ids) < 2 or ids & used or ids - catalog.keys():
                raise ValueError(f"review related pages for {row['group']}")
            pages[row["group"]] = ids
            used.update(ids)
    return pages


def annotate(label, pages):
    targets = set(label["acceptable"])
    siblings = pages.get(label["group"])
    if targets and siblings:
        if not targets <= siblings:
            raise ValueError(f"missing target for {label['group']}")
        label["related"] = sorted(siblings - targets)


def variants(work):
    # Apply the same rule to present and absent works. Using the catalog
    # to choose spellings would make the positive queries easier.
    queries = {}
    titles = list(work["titles"].items())
    titles.extend(("synonym", t) for t in work.get("synonyms", []))
    for field, title in titles:
        _, fields = queries.setdefault(title.casefold(), (title, []))
        fields.append(field)
    return queries.values()


def reason(work):
    source = f"AniList {work['anilist']} ({work['format']}, {work['start']}). "
    page = work["page"]
    if not page:
        if "review" in work:
            return source + work["review"]
        count = work["aliases_checked"]
        return source + f"None of {count} normalized names occurs in a catalog label or slug."
    if "release" in page:
        return source + f"The series page also lists the release “{page['release']}”."
    return (
        source + f"SubsPlease page {page['post']} dates from {page['created']}. "
        f"Its poster number {page['poster']} matches MyAnimeList {work['mal']}."
    )


def build(output):
    catalog = {r["id"]: r["titles"] for r in rows(CATALOG / "catalog.jsonl")}
    related = related_pages(catalog)
    works = rows(HERE / "works.jsonl")
    if {w["split"] for w in works} != {"validation", "holdout"}:
        raise ValueError("Unexpected search splits")
    pages = Counter(w["page"]["slug"] for w in works if w["page"])
    seen = set()
    for split in ("validation", "holdout"):
        inputs, judgments = [], []
        for work in works:
            if work["split"] != split:
                continue
            page = work["page"]
            acceptable = [key(page["slug"])] if page else []
            labels = catalog[acceptable[0]] if page else []
            for text, fields in variants(work):
                if text.casefold() in seen:
                    raise ValueError(f"Repeated query {text!r}")
                seen.add(text.casefold())
                kind = "absent" if not page else "exact" if text in labels else "alternate"
                tags = [kind, *fields]
                tags.append("edition" if work["cohort"] == "edition" else "sampled")
                if work["format"] == "MOVIE":
                    tags.append("movie")
                if page and pages[page["slug"]] > 1:
                    tags.append("shared")
                if "review" in work:
                    tags.append("near-miss")
                if "synonym" in fields and sum(c.isalnum() for c in text) <= 10:
                    tags.append("short")
                qid = key("search\n" + text)
                inputs.append({"id": qid, "query": text})
                judgments.append(
                    {
                        "id": qid,
                        "acceptable": acceptable,
                        "group": work["group"],
                        "tags": tags,
                        "reason": reason(work),
                    }
                )
                annotate(judgments[-1], related)
        write_pack(
            output / f"search-{split}",
            "search",
            split,
            inputs,
            judgments,
            attribution=ATTRIBUTION,
            catalog=CATALOG,
            limit=50,
        )


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Usage: python3 search.py OUTPUT_DIRECTORY")
    build(Path(sys.argv[1]))
