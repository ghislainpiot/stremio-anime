"""Write one frozen task pack. Rebuild into an empty location for review."""

import json
from hashlib import sha256
from pathlib import Path


def write_pack(
    directory: Path,
    task: str,
    split: str,
    inputs,
    judgments,
    *,
    attribution=None,
    private=False,
    inventories=None,
    catalog=None,
    limit=None,
    revision=1,
):
    directory.mkdir(parents=True)
    hashes = {}

    def write(name, rows, *, ordered=False):
        if not ordered:
            rows = sorted(rows, key=lambda row: row["id"])
        data = "".join(
            json.dumps(row, ensure_ascii=False, separators=(",", ":")) + "\n" for row in rows
        ).encode()
        (directory / name).write_bytes(data)
        hashes[name] = sha256(data).hexdigest()
        return len(rows)

    if isinstance(catalog, Path):
        hashes["catalog.jsonl"] = sha256((catalog / "catalog.jsonl").read_bytes()).hexdigest()
    elif catalog is not None:
        # Catalog order is part of the historical query-blind control.
        write("catalog.jsonl", catalog, ordered=True)
    if inventories is not None:
        write("inventories.jsonl", inventories)
    count = write("inputs.jsonl", inputs)
    if write("judgments.jsonl", judgments) != count:
        raise ValueError("input and judgment counts differ")

    manifest = {
        "schema_version": 1,
        "task": task,
        "revision": revision,
        "split": split,
        "name": directory.name,
        "cases": count,
    }
    if attribution:
        manifest["attribution"] = attribution
    if private:
        manifest["private"] = True
    if limit is not None:
        manifest["limit"] = limit
    if isinstance(catalog, Path):
        manifest["catalog"] = catalog.name
    manifest["sha256"] = hashes
    (directory / "manifest.json").write_bytes((json.dumps(manifest, indent=2) + "\n").encode())
