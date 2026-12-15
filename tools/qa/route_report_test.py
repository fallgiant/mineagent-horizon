"""Offline eye travel geometry and evidence boundaries."""
import json
from pathlib import Path
import tempfile
import unittest

import route_report


class Travel(unittest.TestCase):
    def read(self, rows):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "route.jsonl"
            path.write_text("".join(json.dumps(r) + "\n" for r in rows))
            return route_report.summarize(path)

    def rows(self, *xs):
        return [dict(event="trial", seed="11", reach=True),
                dict(event="progress", player=[200, 65, 0], elapsed=5),
                dict(event="frozen", target=[0, 0], elapsed=9)] + [
                    dict(event="travel", elapsed=10+i*5, player=[x, 65, 0], remaining=abs(x),
                         navigation="moving", phase="endgame") for i, x in enumerate(xs)]

    def test_stationary_windows_merge_and_preserve_vertical_context(self):
        rows = self.rows(22, 22.2, 22.1, 22, 22)
        rows[-2]["player"][1] += 4
        rows[-1]["navigation"] = "failed:no_path"
        rows[-1]["executor"] = dict(replans=4, next=dict(kind="jump"), unrelated=True)
        report = self.read(rows)
        self.assertEqual(report["windows"], {"little_horizontal_displacement": 2})
        episode, = report["episodes"]
        self.assertEqual(episode["firstWindow"]["verticalSpan"], 4)
        self.assertEqual(episode["lastEnd"], 30)
        self.assertEqual(episode["latest"]["navigation"], "failed:no_path")
        self.assertEqual(episode["latest"]["executor"], dict(replans=4, next=dict(kind="jump")))

    def test_oscillation_and_direction(self):
        for xs, label in [([20, 25, 20, 25], "oscillation"), ([20, 25, 30, 34], "moving_away"),
                          ([40, 35, 28, 23], "toward_target"), ([20, 20.5, 21, 21.5], "limited_gain")]:
            with self.subTest(xs=xs):
                self.assertEqual(self.read(self.rows(*xs))["windows"], {label: 1})

    def test_interrupted_and_sparse_runs(self):
        rows = self.rows(20, 20, 20, 20)
        rows[-1]["elapsed"] += 30
        rows.append(dict(event="failed", reason="SIGTERM"))
        report = self.read(rows)
        self.assertEqual(report["sampleGaps"], 1)
        self.assertFalse(report["windows"])
        self.assertEqual(report["recordedReason"], "SIGTERM")
        self.assertFalse(self.read(rows[:2])["travelSamples"])

    def test_validation_and_no_implied_pass(self):
        rows = self.rows(23, 19, 15, 8)
        report = self.read(rows + [dict(event="arrived", elapsed=26)])
        self.assertTrue(report["arrivalLogged"])
        self.assertIsNone(report["recordedResult"])
        for change in (dict(elapsed=15), dict(remaining=99), dict(player=[8, float("nan"), 0])):
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "line 7"):
                self.read(rows[:-1] + [dict(rows[-1], **change)])

    def test_clipped_log_with_structured_navigation(self):
        rows = self.rows(30, 30, 30, 30)[3:]
        rows[-1]["navigation"] = dict(state="idle", lastReason="stuck")
        report = self.read(rows)
        self.assertIsNone(report["target"])
        self.assertEqual(report["lastStatus"]["executor"]["lastReason"], "stuck")


if __name__ == "__main__":
    unittest.main()
