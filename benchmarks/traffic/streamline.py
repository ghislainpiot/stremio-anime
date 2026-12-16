"""Join Streamline JSON events to proxy requests without saving the logs."""

import json
import re
from collections import Counter, defaultdict
from datetime import datetime
from urllib.parse import unquote

ACCESS = re.compile(
    r'^(?:\S+ ){3}\[([^\]]+)\] "GET /stream/series/([^ ?/]+)\.json(?:\?[^ ]*)? HTTP/[\d.]+" (\d{3}) '
)
EPISODE = re.compile(r"(tt[0-9]+):([1-9][0-9]*):([1-9][0-9]*)")
STATUS = {"found": 200, "empty": 200, "bad_request": 400, "not_found": 404, "error": 500}


def completions(journal, audit):
    lookups = set()
    releases = defaultdict(set)
    for line in journal:
        try:
            row = json.loads(line)
        except json.JSONDecodeError:
            continue  # journalctl -o cat includes systemd lifecycle messages.
        if not isinstance(row, dict) or not isinstance(row.get("fields"), dict):
            continue
        fields = row["fields"]
        event = fields.get("event")
        if event in {"playback_lookup_started", "playback_ready"}:
            spans = {s["name"]: s for s in row.get("spans", [])}
            method = spans.get("http_request", {}).get("method")
            if method not in {"HEAD", "GET"}:
                continue
            audit[f"{method} {event}"] += 1
            release = spans.get("playback_release", {})
            if method == "GET" and release.get("show_slug") and release.get("release_title"):
                releases[event].add((release["show_slug"], release["release_title"]))
        if event != "stream_lookup_completed":
            continue
        span = row["span"]
        if span["name"] != "stream_lookup" or span["content_type"] != "series":
            continue
        time = datetime.fromisoformat(row["timestamp"])
        if time.tzinfo is None:
            raise ValueError("journal timestamps must include a time zone")
        status = STATUS.get(fields["outcome"])
        if status is not None:
            lookups.add((int(time.timestamp()), span["video_id"], status))
        audit["series completions"] += 1
    for event, titles in releases.items():
        audit[f"distinct SubsPlease titles at GET {event}"] = len(titles)
    return lookups


def read(journal, access):
    """Select distinct seasonal episodes. Keep diagnostics outside the case set."""
    audit = Counter()
    lookups = completions(journal, audit)
    episodes = set()
    for line in access:
        match = ACCESS.match(line)
        if not match:
            continue
        audit["series requests"] += 1
        time, path, status = match.groups()
        second = int(datetime.strptime(time, "%d/%b/%Y:%H:%M:%S %z").timestamp())
        video = unquote(path)
        # One matching completion is sufficient evidence for this episode.
        if (second, video, int(status)) not in lookups:
            audit["requests without a matching completion"] += 1
            continue
        episode = EPISODE.fullmatch(video)
        if not episode:
            audit["requests outside seasonal numbering"] += 1
            continue
        show, season, number = episode.groups()
        episodes.add((show, int(season), int(number)))
    if not audit["series requests"]:
        raise ValueError("no series requests in the combined access log")
    audit["distinct seasonal episodes"] = len(episodes)
    return episodes, audit
