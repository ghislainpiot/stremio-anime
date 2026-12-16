"""Exercise the traffic importer with synthetic events and local guide captures."""

import json
import tempfile
import unittest
from pathlib import Path

from traffic.build import build, match, series_index
from traffic.streamline import read


def proxy(time, status=200, video="tt10%3A1%3A2"):
    return (
        f'192.0.2.1 - - [{time} +0100] "GET /stream/series/{video}.json?token=PRIVATE '
        f'HTTP/2.0" {status} 72 "-" "PRIVATE"'
    )


def completed(time, outcome="found", video="tt10:1:2"):
    return json.dumps(
        {
            "timestamp": time + ".975Z",
            "fields": {"event": "stream_lookup_completed", "outcome": outcome},
            "span": {"name": "stream_lookup", "content_type": "series", "video_id": video},
            "spans": [{"request_id": "PRIVATE"}],
        }
    )


def series(imdb="tt10"):
    return {
        "id": imdb,
        "name": "Example",
        "tvdb_id": 6,
        "videos": [
            {
                "id": f"{imdb}:1:2",
                "season": 1,
                "episode": 2,
                "tvdb_id": 80,
                "released": "2026-01-15T19:00:00Z",
            }
        ],
    }


class TrafficTests(unittest.TestCase):
    def test_retries_on_different_days_leave_the_pack_identical(self):
        journal = [
            completed("2026-02-01T23:59:57", "error"),
            completed("2026-02-01T23:59:58", "empty"),
            completed("2026-02-02T00:05:01"),
            completed("2026-02-03T00:00:01"),  # Direct call.
            completed("2026-02-03T00:00:02", video="tt99:2:1"),
        ]
        for method in ("HEAD", "GET", "GET"):
            journal.append(
                json.dumps(
                    {
                        "fields": {"event": "playback_ready"},
                        "spans": [
                            {"name": "http_request", "method": method},
                            {
                                "name": "playback_release",
                                "release_title": "PRIVATE",
                                "show_slug": "PRIVATE",
                            },
                        ],
                    }
                )
            )
        access = [
            proxy("02/Feb/2026:00:59:57", 500),
            proxy("02/Feb/2026:00:59:58"),
            proxy("02/Feb/2026:01:05:01"),
            proxy("03/Feb/2026:01:00:02", video="tt99:2:1"),
            proxy("03/Feb/2026:01:00:03", 499),
        ]
        guide = {
            "titles": {"en": "Part II"},
            "episodeCount": 1,
            "mappings": {"anilist_id": 12, "thetvdb_id": 6},
            "episodes": {
                "1": {
                    "episode": "1",
                    "tvdbId": 80,
                    "seasonNumber": 1,
                    "episodeNumber": 2,
                    "airDate": "2026-01-16",
                }
            },
        }
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "cinemeta-tt10.json").write_text(json.dumps({"meta": series()}))
            (root / "anilist-12.json").write_text(json.dumps(guide))
            dest = root / "observed"
            index = {"tt10": (6, [12]), "tt99": None}
            once = root / "single" / "observed"
            build(read(journal[:1], access[:1]), index, root, once)
            build(read(journal, reversed(access)), index, root, dest)
            for name in ("inputs.jsonl", "judgments.jsonl", "manifest.json", "sources.sha256"):
                self.assertEqual((dest / name).read_bytes(), (once / name).read_bytes(), name)
            manifest = json.loads((dest / "manifest.json").read_bytes())
            self.assertEqual(manifest["cases"], 1)
            self.assertTrue(manifest["private"])
            self.assertNotIn("traffic", manifest)
            label = json.loads((dest / "judgments.jsonl").read_bytes())
            self.assertNotIn("frequency", label)
            self.assertEqual(label["tags"], ["number-offset", "date-shift"])
            audit = json.loads((dest / "audit.json").read_bytes())
            self.assertEqual(audit["series requests"], 5)
            self.assertEqual(audit["episodes reserved for evaluation"], 1)
            self.assertEqual(audit["requests without a matching completion"], 1)
            self.assertEqual(audit["GET playback_ready"], 2)
            self.assertEqual(audit["distinct SubsPlease titles at GET playback_ready"], 1)
            self.assertNotIn("frequency", (dest / "inputs.jsonl").read_text())
            files = "".join(p.read_text() for p in dest.iterdir())
            for secret in ("192.0.2.1", "PRIVATE", "tt99", "2026-02-", "/stream/"):
                self.assertNotIn(secret, files)

            (root / "cinemeta-tt11.json").write_text(json.dumps({"meta": series("tt11")}))
            index["tt11"] = index["tt10"]
            journal.append(completed("2026-02-03T01:00:00", video="tt11:1:2"))
            access.append(proxy("03/Feb/2026:02:00:00", video="tt11:1:2"))
            extra = root / "alias" / "observed"
            build(read(journal, access), index, root, extra)
            self.assertEqual(
                (extra / "manifest.json").read_bytes(), (dest / "manifest.json").read_bytes()
            )

    def test_same_second_repeats_collapse_but_the_status_must_match(self):
        row = completed("2026-02-01T23:59:57")
        request = proxy("02/Feb/2026:00:59:57")
        episodes, _ = read([row, row], [request, request])
        self.assertEqual(episodes, {("tt10", 1, 2)})
        episodes, _ = read([row], [proxy("02/Feb/2026:00:59:57", 500)])
        self.assertFalse(episodes)

    def test_season_and_episode_id_must_each_select_the_same_single_entry(self):
        a = ({"id": "a"}, {"tvdbId": 80, "seasonNumber": 1, "episodeNumber": 3})
        b = ({"id": "b"}, {"tvdbId": 81, "seasonNumber": 1, "episodeNumber": 2})
        c = ({"id": "c"}, {"tvdbId": 80, "seasonNumber": 1, "episodeNumber": 2})
        for rows in ([a, b], [a, c], [b, c]):
            self.assertIsNone(match(("tt10", 1, 2), series(), rows))

    def test_reserve_the_whole_series_even_when_the_request_is_for_another_season(self):
        mapping = {
            1: {"type": "TV", "tvdb_id": 6, "season": {"tvdb": 1}, "imdb_id": ["tt10"]},
            2: {"type": "TV", "tvdb_id": 6, "season": {"tvdb": 2}, "mal_id": 20},
        }
        self.assertIsNone(series_index(mapping, {("MAL", 20)})["tt10"])
        self.assertEqual(series_index(mapping, set())["tt10"], (6, [1, 2]))
