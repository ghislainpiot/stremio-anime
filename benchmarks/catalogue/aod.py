"""Read the pinned Anime Offline Database and connect related anime."""

import hashlib
import json
from pathlib import Path

URL = (
    "https://github.com/manami-project/anime-offline-database/"
    "releases/download/2026-27/anime-offline-database.jsonl"
)
SHA256 = "8a63189782176fe19e00eca275288ba855ce54d6cb4d7ae97ec71450f861b1aa"
ANILIST = "https://anilist.co/anime/"


def load(path: Path) -> tuple[dict[int, dict], dict[int, int]]:
    """Map AniList IDs to records and to the lowest ID in each component."""
    with path.open("rb") as source:
        if hashlib.file_digest(source, "sha256").hexdigest() != SHA256:
            raise ValueError(f"{path} does not match the 2026-27 release")
        source.seek(0)
        next(source)  # The first line holds the license and schema.
        rows = [json.loads(line) for line in source]

    # A path between two AniList works can pass through a record with no
    # AniList ID. Keep all providers until the components are complete.
    index = {url: i for i, row in enumerate(rows) for url in row["sources"]}
    links = [set() for _ in rows]
    for i, row in enumerate(rows):
        for url in row["relatedAnime"]:
            if url in index:
                j = index[url]
                links[i].add(j)
                links[j].add(i)

    ids = {int(url.removeprefix(ANILIST)): i for url, i in index.items() if url.startswith(ANILIST)}
    components = {}
    for aid, i in sorted(ids.items()):
        stack = [i]
        while stack:
            node = stack.pop()
            if node not in components:
                components[node] = aid
                stack.extend(links[node])
    records = {aid: rows[i] for aid, i in ids.items()}
    families = {aid: components[i] for aid, i in ids.items()}
    return records, families
