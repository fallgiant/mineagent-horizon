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


def smelt(t, stock, step=1, count=2, output="minecraft:iron_ingot", **fields):
    inv = {} if stock == 0 else {"minecraft:iron_ingot": stock}
    return sample(t, phase="smelting", steps=step, strategy="stone_stair",
                  inventory=inv if stock is not None else None,
                  next=dict(kind="smelt", arguments=dict(output=output, count=count)), **fields)


class Pace(unittest.TestCase):
    def test_iron_spans_and_back_to_back_jobs(self):
        run = analyze(smelt(2, 10), smelt(13, 11), smelt(24, 12, 2, 1), smelt(34, 13, 2, 1),
                      sample(36, phase="crafting", inventory={"minecraft:iron_ingot": 5}), top=1)
        report = run["smelting"]
        self.assertEqual(report["ironBatches"], 2)
        self.assertEqual(report["requestedIron"], 3)
        self.assertEqual(report["nominalIronSeconds"], 30)
        self.assertEqual(report["sampleSpanSeconds"], 21)
        self.assertEqual(report["estimatedOccupiedSeconds"], 34)
        self.assertEqual(report["ironGainsWithin"], 2)
        self.assertEqual(report["ironGainsAtExit"], 1)
        self.assertEqual(len(report["longest"]), 1)
        self.assertEqual(report["longest"][0]["exitIronDelta"], 1)
        span = run["samePhase"][0]
        self.assertEqual(span["nextKind"], "smelt")
        self.assertNotIn("strategy", span)
        self.assertNotIn("destination", span)

    def test_open_smelt_and_missing_inventory(self):
        run = analyze(smelt(1, 0), smelt(9, None), smelt(12, 1),
                      dict(event="death", seconds=14), smelt(30, 9), smelt(31, 10))
        report = run["smelting"]
        self.assertEqual(report["openTails"], 2)
        self.assertEqual(report["sampleSpanSeconds"], 12)
        self.assertEqual(report["estimatedOccupiedSeconds"], 0)
        self.assertEqual(report["ironGainsWithin"], 1)
        self.assertEqual(report["ironGainsAtExit"], 0)
        self.assertEqual(report["longest"][0]["missingInventoryPairs"], 2)
        self.assertIsNone(report["longest"][0]["estimatedOccupiedSeconds"])

    def test_stale_smelt_and_unrelated_food(self):
        stale = dict(kind="smelt", arguments=dict(output="minecraft:iron_ingot", count=50))
        run = analyze(sample(1, next=stale), sample(2, phase="smelting", lastNext=stale),
                      smelt(3, 0, output="minecraft:cooked_beef"), sample(10, inventory={"minecraft:iron_ingot": 4}))
        report = run["smelting"]
        self.assertEqual(report["unclassifiedSamples"], 1)
        self.assertEqual(report["batches"], 1)
        self.assertEqual(report["ironBatches"], 0)
        self.assertEqual(report["ironGainsAtExit"], 0)
        self.assertEqual(report["estimatedOccupiedSeconds"], 7)
        self.assertEqual(report["sampleSpanSeconds"], 0)
        self.assertEqual(analyze(smelt(1, 1, count=False))["outcome"], "invalid")
        self.assertEqual(analyze(smelt(1, 1), smelt(2, -2))["outcome"], "invalid")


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

    def test_series_has_independent_clocks_and_no_victory_inference(self):
        events = [dict(event="series", evidence="/never/open/this")]
        for i in range(3):
            events.extend([dict(event="launch", version="v", seconds=0),
                           sample(2, health=16-i), sample(10+i, health=16-i),
                           dict(event="shutdown", seconds=20, exitCode=0)])
        events.append(dict(verifiedConsecutiveCredits=3, seeds=[1, 2, 3]))
        runs = list(pace.attempts(map(json.dumps, events), 5))
        self.assertEqual([r["ordinal"] for r in runs], [1, 2, 3])
        self.assertEqual([r["sameSteps"][0]["seconds"] for r in runs], [8, 9, 10])
        self.assertTrue(all(r["healthLost"] == 0 and r["outcome"] == "shutdown" for r in runs))

    def test_series_preserves_partial_and_malformed_attempts(self):
        header = [dict(event="series"), dict(event="launch", version="v", seconds=0), sample(2)]
        self.assertEqual(next(pace.attempts(map(json.dumps, header), 5))["outcome"], "unfinished")
        for tail in [[sample(1)], [dict(event="resume_launch", seconds=3)], [None]]:
            self.assertEqual(next(pace.attempts(map(json.dumps, header + tail), 5))["outcome"], "invalid")

    def test_kit_clocks_separate_recovery_and_unobserved_inventory(self):
        first, recovery = analyze(
            dict(event="launch", seconds=0, version="v"), dict(event="spawn", seconds=5),
            sample(6, respawns=0, phase="foraging", action="combat.start_entity"),
            sample(10, respawns=0, strategy="stone_stair", inventory={"minecraft:cobblestone": 3}),
            sample(13, respawns=0, phase="gathering", inventory={"minecraft:stone_pickaxe": 1}),
            sample(19, respawns=0, inventory={"minecraft:iron_ingot": 2}),
            dict(event="death", seconds=20),
            sample(21, respawns=0, health=0, phase="awaiting_respawn", inventory={"minecraft:diamond": 1}),
            sample(23, respawns=1, phase="crafting"), sample(26, respawns=1,
                   inventory={"minecraft:stone_pickaxe": 1, "minecraft:iron_pickaxe": 1}),
            dict(event="dimension", seconds=37, dimension="minecraft:the_nether"),
            sample(39, respawns=1, dimension="minecraft:the_nether", inventory={"minecraft:diamond": 2}),
        )["kits"]
        self.assertEqual(first["origin"], "initial")
        self.assertEqual(first["beforeStonePickaxe"], {"hunting": 4, "stone_stair": 3})
        self.assertEqual(first["estimatedSecondsByActivity"]["gathering"], 6)
        self.assertEqual(first["elapsedToSeconds"]["stone_pickaxe"], 8)
        self.assertEqual(first["elapsedToSeconds"]["iron_ingot"], 14)
        self.assertIsNone(first["elapsedToSeconds"]["diamond"])
        self.assertIsNone(first["elapsedToSeconds"]["nether"])
        self.assertEqual(recovery["origin"], "postDeath")
        self.assertEqual(recovery["respawnDelaySeconds"], 3)
        self.assertEqual(recovery["estimatedSecondsByActivity"], {"crafting": 3})
        self.assertEqual(recovery["elapsedToSeconds"]["iron_pickaxe"], 3)
        self.assertIsNone(recovery["elapsedToSeconds"]["iron_ingot"])
        self.assertEqual(recovery["elapsedToSeconds"]["nether"], 14)
        self.assertEqual(recovery["elapsedToSeconds"]["diamond"], 16)

    def test_counter_only_recovery_and_fragment_start(self):
        first, second = analyze(sample(8, respawns=1), sample(16, respawns=2),
                                sample(21, respawns=2, inventory={"minecraft:raw_iron": 1}))["kits"]
        self.assertEqual(first["origin"], "partial")
        self.assertEqual(first["estimatedSecondsByActivity"], {})
        self.assertEqual(second["origin"], "postDeath")
        self.assertIsNone(second["respawnDelaySeconds"])
        self.assertEqual(second["elapsedToSeconds"]["raw_iron"], 5)
        self.assertEqual(analyze(sample(5, inventory={"minecraft:diamond": True}))["outcome"], "invalid")

    def test_resume_in_nether_and_first_sample_inheritance(self):
        kit, = analyze(dict(event="resume_launch", version="test", seconds=0),
                       dict(event="resume_start", seconds=12, dimension="minecraft:the_nether"),
                       sample(12.25, dimension="minecraft:the_nether",
                              inventory={"minecraft:diamond_pickaxe": 1}))["kits"]
        self.assertEqual(kit["origin"], "resumed")
        self.assertEqual(kit["elapsedToSeconds"]["nether"], 0)
        self.assertEqual(kit["elapsedToSeconds"]["diamond_pickaxe"], .25)
        self.assertIsNone(kit["elapsedToSeconds"]["diamond"])

    def test_kit_summary_does_not_average_unseen_goals_as_zero(self):
        with tempfile.TemporaryDirectory() as folder:
            p = Path(folder) / "series"
            events = [dict(event="series")]
            for i in range(2):
                events.extend([dict(event="launch", version="v", seconds=0), dict(event="spawn", seconds=1),
                               sample(8, inventory={"minecraft:stone_pickaxe": i}),
                               dict(event="death", seconds=10), sample(12), sample(16+i,
                                      inventory={"minecraft:stone_pickaxe": 1})])
            p.write_text("\n".join(map(json.dumps, events)))
            group, = pace.report([p])["groups"]
        initial, recovery = group["kits"]["initial"], group["kits"]["postDeath"]
        self.assertEqual(initial["lives"], 2)
        self.assertEqual(initial["elapsedToSeconds"]["stone_pickaxe"], dict(count=1, mean=7))
        self.assertEqual(recovery["elapsedToSeconds"]["stone_pickaxe"], dict(count=2, mean=4.5))
        self.assertEqual(recovery["elapsedToSeconds"]["nether"], dict(count=0, mean=None))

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
