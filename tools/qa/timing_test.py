"""Synthetic cumulative adapter observations. No games, sockets or runtime data."""
import json
import unittest

from timing import analyze


def sample(seconds, tick=100, peak=1_000, brain_peak=800, **options):
    row = dict(event="campaign", seconds=seconds, instance="lab", strategy="stone_stair",
               phase="exploring", attempts=40, navigation=dict(task="goto", replans=0, planning=False),
               next=dict(lookFor=["iron_ore"]), agentTimingUs=dict(snapshotUs=20, brainUs=50, tickUs=tick,
                   peakSnapshotUs=70, peakBrainUs=brain_peak, peakTickUs=peak))
    return row | options


def report(*rows, budget=50_000):
    return analyze(map(json.dumps, rows), budget)


class Timing(unittest.TestCase):
    def test_repeated_peak_is_one_record_not_a_slow_tick_per_sample(self):
        r = report(sample(291.99, strategy="shaft_down"), sample(296.88, peak=58404, brain_peak=57816,
                   strategy="shaft_down", attempts=41), sample(312, peak=58404, brain_peak=57816, phase="gathering"))
        self.assertEqual(r["sampled"]["tickUs"]["maximum"], 100)
        self.assertEqual(r["sampled"]["tickUs"]["overBudget"], 0)
        self.assertEqual(r["overBudgetTickRecords"], 1)
        self.assertEqual(len(r["recordWindows"]), 1)
        window = r["recordWindows"][0]
        self.assertEqual(window["spanSeconds"], 4.89)
        self.assertEqual(window["tickExcessUs"], 8404)
        self.assertTrue(window["matchingEndpoints"])
        self.assertEqual(window["before"]["attempts"], 40)
        self.assertEqual(window["after"]["attempts"], 41)

    def test_phase_and_strategy_groups_distinct_and_mixed_endpoints_explicit(self):
        r = report(sample(1), sample(2, tick=700, peak=1800, phase="gathering", navigation={"task":{"mine":[]}}),
                   sample(3, tick=400, strategy="shaft_down", peak=1800, brain_peak=1000))
        self.assertEqual([g["tickUs"]["maximum"] for g in r["sampledByContext"]], [700,400,100])
        self.assertEqual(r["recordWindows"][0]["after"]["task"], "mine")
        self.assertTrue(all(not w["matchingEndpoints"] for w in r["recordWindows"]))
        self.assertEqual(r["recordWindows"][1]["newMaxima"], {"peakBrainUs": 1000})
        self.assertEqual(r["recordWindows"][1]["tickExcessUs"], 0)

    def test_snapshot_record_alone_does_not_also_charge_tick(self):
        a = sample(0, peak=57_000)
        b = sample(1, peak=57_000)
        b["agentTimingUs"]["peakSnapshotUs"] = 33_974
        r = report(a, b)
        self.assertEqual(r["recordWindows"][0]["newMaxima"], dict(peakSnapshotUs=33_974))
        self.assertEqual(r["overBudgetTickRecords"], 0)

    def test_initial_reset_launch_instance_and_missing_samples_start_new_segments(self):
        r = report(sample(1, peak=70_000), sample(2), sample(4, agentTimingUs=None),
                   sample(5, peak=210_000), sample(6, instance="new", peak=220_000),
                   dict(event="launch", version="another-build"), sample(0, peak=300_000))
        self.assertEqual(r["missing"], 1)
        self.assertEqual([s["reason"] for s in r["segments"]],
                         ["start", "reset", "unobserved", "changed-instance", "launch"])
        self.assertEqual(r["segments"][-1]["version"], "another-build")
        self.assertFalse(r["recordWindows"])
        self.assertEqual(r["maxima"]["peakTickUs"], 300_000)

    def test_nearest_rank_p95_and_budget_equality(self):
        result = report(*(sample(i,tick=i*10) for i in range(10,30)), budget=280)
        self.assertEqual(result["sampled"]["tickUs"], dict(median=195, p95=280, maximum=290, overBudget=1))

    def test_no_malformed_or_missing_timing_accepted_as_zero(self):
        for rows in [[], [sample(2),sample(1)], [sample(False)], [sample(0, tick=-1)], [sample(1,tick=True)],
                     [sample(1,tick=5000)], [sample(3, agentTimingUs=None)], [sample(2, agentTimingUs={})],
                     [sample(1, navigation="moving")], [sample(float("nan"))]]:
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                report(*rows)
        with self.assertRaises(ValueError):
            analyze(["bad json"])
        with self.assertRaises(ValueError):
            report(sample(0), budget=0)


if __name__ == "__main__":
    unittest.main()
