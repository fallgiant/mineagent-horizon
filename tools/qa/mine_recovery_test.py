"""Offline tests only. No client, server or saved world is needed."""
import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest

import mine_recovery as recovery


def point(t, xyz, steps=7, attempts=10, inv=None, strategy="cut_return_step", **other):
    return dict(event="campaign", seconds=t, position=list(xyz), steps=steps, attempts=attempts,
                inventory=inv or {}, strategy=strategy, dimension="minecraft:overworld", respawns=0,
                lastNext={"lookFor": ["minecraft:oak_log"]}) | other


def timber():
    return [
        point(3, (-55, -30, 8)),
        point(16, (-54, -30, 8), attempts=11),
        point(32, (-54, -28, 10), attempts=12),
        point(42, (-54, -26, 12), steps=8, attempts=13, inv={"minecraft:oak_log": 1},
              lastNext={"lookFor": ["oak_log", "warped_stem"]}),
    ]


class Recovery(unittest.TestCase):
    def test_recovery_has_distinct_physical_and_resource_evidence(self):
        report = recovery.summarize(timber())
        self.assertEqual(report["counts"], {"recovered": 1})
        segment, = report["segments"]
        self.assertEqual((segment["steps"], segment["attempts"], segment["elapsed"]), (1, 3, 39))
        self.assertEqual((segment["elevation"], segment["peakGain"], segment["supplyGain"]), (4, 4, 4))
        self.assertEqual(segment["inventoryDelta"], {"oak_log": 1})
        self.assertAlmostEqual(segment["horizontal"], 17 ** 0.5, places=2)

    def test_trapped_pit_after_long_climb(self):
        rows = timber()[:3]
        for i in range(9):
            rows.append(point(35 + 4*i, (-54, -28, 10), attempts=13+i, strategy="no_dry_forage_route"))
        rows.append({"event": "failed"})
        segment, = recovery.summarize(rows)["segments"]
        self.assertEqual(segment["result"], "trapped")
        self.assertEqual((segment["stationarySeconds"], segment["stationaryRetries"]), (35, 9))

    def test_repeated_walks_back_down_the_same_mine_are_not_recovery(self):
        rows = [point(i*10, (0, y, i), attempts=10+i) for i, y in enumerate([9, 12, 15, 8, 1, 14, 8, 5])]
        segment, = recovery.summarize(rows)["segments"]
        self.assertEqual(segment["result"], "backslid")
        self.assertEqual((segment["peakGain"], segment["maxDescent"], segment["descents"]), (6, 14, 2))

    def test_slow_hand_mining_is_not_repeated_failure(self):
        rows = [point(i, (0, 50, 0)) for i in (0, 10, 20, 30)]
        self.assertEqual(recovery.summarize(rows)["result"], "incomplete")

    def test_motion_attempts_or_making_planks_alone_do_not_pass(self):
        rows = timber()
        rows[0]["inventory"] = {"oak_log": 1}
        rows[-1]["inventory"] = {"oak_planks": 4, "cobblestone": 3}
        self.assertEqual(recovery.summarize(rows)["result"], "climbed")
        rows[-1]["inventory"] = {"oak_log": 3}
        rows[-1]["steps"] = 7
        self.assertEqual(recovery.summarize(rows)["result"], "climbed")
        rows[-1]["steps"] = 8
        rows[-1]["position"] = [-55, -30, 8]
        self.assertEqual(recovery.summarize(rows)["result"], "incomplete")

    def test_resets_and_aborted_runs_cannot_supply_the_last_sample(self):
        for event in ["death", "shutdown", "failed", "resume_launch"]:
            rows = timber()
            rows.insert(-1, {"event": event})
            self.assertNotEqual(recovery.summarize(rows)["result"], "recovered", event)
        for changes in [dict(respawns=1), dict(steps=1), dict(attempts=1), dict(dimension="the_end"),
                        dict(health=0), dict(instance="another")]:
            rows = timber()
            rows[-1].update(changes)
            self.assertNotEqual(recovery.summarize(rows)["result"], "recovered", changes)
        self.assertEqual(recovery.summarize(timber()+[{"event": "failed"}])["result"], "aborted")

    def test_multiple_segments_and_new_trap_override_previous_success(self):
        rows = timber() + [point(50, (0, 0, 0), 9, 15, strategy="stone_stair")]
        rows += [point(55+i*5, (1, -4, 1), 10, 16+i, strategy="no_dry_forage_route",
                       lastNext={"lookFor": ["water"]}) for i in range(7)]
        report = recovery.summarize(rows)
        self.assertEqual(report["result"], "trapped")
        self.assertEqual(report["counts"], {"trapped": 1, "recovered": 1})

    def test_invalid_evidence_fails_closed(self):
        for changes in [dict(position=[1, 2]), dict(position=[0, float("nan"), 1]), dict(seconds=-1),
                        dict(seconds=2), dict(steps=True), dict(attempts=-1), dict(inventory={"oak_log": -1}),
                        dict(dimension=None), dict(lastNext={"lookFor": "oak_log"})]:
            rows = timber()
            rows[-1].update(changes)
            with self.assertRaises(ValueError):
                recovery.summarize(rows)

    def test_cli_one_report_per_file_and_status(self):
        with tempfile.TemporaryDirectory() as folder, contextlib.redirect_stdout(io.StringIO()) as out:
            path = Path(folder)/"sample.jsonl"
            path.write_text("".join(json.dumps(row)+"\n" for row in timber()))
            empty = Path(folder)/"empty.jsonl"
            empty.write_text("")
            bad = Path(folder)/"truncated.jsonl"
            bad.write_text('{"event":')
            self.assertEqual(recovery.main([str(path)]), 0)
            self.assertEqual(recovery.main([str(empty)]), 1)
            self.assertEqual(recovery.main([str(bad), str(path)]), 2)
            self.assertEqual([json.loads(line)["result"] for line in out.getvalue().splitlines()],
                             ["recovered", "no_recovery", "invalid", "recovered"])


if __name__ == "__main__":
    unittest.main()
