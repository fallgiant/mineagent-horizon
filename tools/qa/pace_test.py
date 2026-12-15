"""Offline audit fixtures for pace.py."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import pace


def sample(t, **fields):
    row = dict(event="campaign", seconds=t, phase="exploring", steps=0, position=[0, 0, 0],
               navigation=dict(state="moving", index=1), health=20, destination=[5, 2])
    row.update(fields)
    return row


def analyze(*events, top=5):
    return pace.analyze(map(json.dumps, events), top)


class Pace(unittest.TestCase):
    def test_progress_and_top(self):
        run = analyze(sample(1), sample(5), sample(6, position=[1, 0, 0]),
                      sample(8, navigation=dict(state="moving", index=2)),
                      sample(10, phase="crafting", steps=1, navigation={}),
                      sample(21, phase="crafting", steps=1, navigation={}), top=1)
        self.assertEqual([s["seconds"] for s in run["stationaryNavigation"]], [4])
        self.assertEqual([s["seconds"] for s in run["sameSteps"]], [11])
        self.assertEqual(run["samePhase"][0]["phase"], "crafting")

    def test_movement_without_steps(self):
        run = pace.analyze(json.dumps(sample(i, position=[i, 0, 0])) for i in range(1000))
        self.assertEqual(run["sameSteps"][0]["seconds"], 999)
        self.assertFalse(run["stationaryNavigation"])
        self.assertEqual(run["legs"], 1)

    def test_revisits_and_cap(self):
        events = [sample(i, destination=[x, 1]) for i, x in enumerate([1, 1, 2, 1, 2, 1])]
        run = analyze(*events)
        self.assertEqual(run["repeatVisits"], 3)
        self.assertEqual([r["visits"] for r in run["repeatedLegs"]], [3, 2])
        with patch.object(pace, "LEG_LIMIT", 1):
            self.assertIsNone(analyze(*events)["repeatVisits"])

    def test_health_and_boundaries(self):
        run = analyze(sample(1), sample(2, health=15), dict(event="death", seconds=3),
                      sample(4, health=10), sample(6, health=8), sample(7, health=5, respawns=2))
        self.assertEqual(run["healthLost"], 7)
        self.assertEqual(run["minHealth"], 5)
        self.assertEqual(run["deaths"], 1)
        self.assertEqual([d["loss"] for d in run["drops"]], [5, 2])
        self.assertEqual(run["sameSteps"][0]["seconds"], 2)

    def test_invalid_and_unverified(self):
        self.assertEqual(pace.analyze(['{"event":'])["outcome"], "invalid")
        self.assertEqual(analyze(sample(4), sample(1))["invalidLine"], 2)
        self.assertEqual(analyze(dict(event="resume_launch", seconds=0, version="a"),
                                 dict(event="spawn", seconds=1))["outcome"], "invalid")
        self.assertEqual(analyze(dict(event="credits", seconds=1, ok=True),
                                 dict(event="shutdown", seconds=2, exitCode=0))["outcome"], "shutdown")

    def test_groups_and_first_observation(self):
        with tempfile.TemporaryDirectory() as folder:
            paths = []
            for version, launch, end, failed in [("a", "launch", 4, False), ("a", "launch", 6, False),
                                                  ("b", "launch", 8, False), ("b", "resume_launch", 9, True),
                                                  ("b", "launch", 9, True)]:
                path = Path(folder)/str(len(paths))
                paths.append(path)
                inv = {"minecraft:shield": 1}
                events = [dict(event=launch, version=version, seconds=0),
                          sample(1, inventory=inv), sample(end, inventory=inv)]
                if failed:
                    events.extend([dict(event="shutdown", seconds=end, exitCode=0),
                                   dict(event="failed", seconds=end, reason="SIGTERM")])
                path.write_text("\n".join(map(json.dumps, events)))
            groups = pace.report(paths)["groups"]
        self.assertEqual(len(groups), 4)
        fresh = [g for g in groups if g["outcome"] == "unfinished"]
        self.assertEqual([g["version"] for g in fresh], ["b", "a"])
        self.assertEqual(fresh[1]["sameSteps"]["mean"], 4)
        self.assertEqual(fresh[1]["milestones"]["shield"], dict(count=2, mean=1))
        self.assertEqual({g["origin"] for g in groups if g["outcome"] == "failed"}, {"fresh", "resumed"})


if __name__ == "__main__":
    unittest.main()
