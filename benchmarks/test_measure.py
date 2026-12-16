"""Check the profile protocol without relying on a clock, adapter or provider."""

import json
import tempfile
import unittest
from pathlib import Path

from measure import answers, summarize, usage


class ProfileTests(unittest.TestCase):
    def test_replays_ignore_partition_order_but_preserve_rank_order(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "answers.jsonl"

            def replay(*rows):
                path.write_text("{}\n" + "".join(json.dumps(r) + "\n" for r in rows))
                return answers(path)

            a = {"id": "a", "groups": [["1", "2"], ["3"]]}
            b = {"id": "b", "groups": [["4"]]}
            self.assertEqual(replay(a, b), replay(b, {"id": "a", "groups": [["3"], ["2", "1"]]}))
            self.assertNotEqual(replay(a, b), replay(b, {"id": "a", "groups": [["1"], ["2", "3"]]}))
            self.assertNotEqual(
                replay({"id": "x", "ranked": ["a", "b"]}), replay({"id": "x", "ranked": ["b", "a"]})
            )

    def test_incomplete_telemetry_cannot_look_like_zero_cost(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "usage.json"
            path.write_text('{"case_ns":[30,2],"model_calls":1,"cost_microusd":1300}')
            with self.assertRaises(ValueError):
                usage(path, 3)
            row = usage(path, 2)
            runs = [{"wall_ns": n, **row} for n in range(1, 21)]
            full = summarize(path, runs)
            self.assertEqual(full["wall"]["p95_ns"], 19)
            self.assertEqual(full["first"]["p50_ns"], 30)
            self.assertEqual(full["later"]["p50_ns"], 2)
            self.assertEqual(full["cost_microusd"], 26000)
            runs[0].pop("cost_microusd")
            partial = summarize(path, runs[:-1])
            self.assertIsNone(partial["wall"]["p95_ns"])
            self.assertNotIn("cost_microusd", partial)
            self.assertEqual(partial["model_calls"], 19)
