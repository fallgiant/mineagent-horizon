"""Synthetic cumulative adapter observations. No games, sockets or runtime data."""
import json
import unittest

from timing import analyze, timing_detail, display
from unittest.mock import patch


def sample(seconds, tick=100, peak=1_000, brain_peak=800, **options):
    row = dict(event="campaign", seconds=seconds, instance="lab", strategy="stone_stair",
               phase="exploring", attempts=40, navigation=dict(task="goto", replans=0, planning=False),
               next=dict(lookFor=["iron_ore"]), agentTimingUs=dict(snapshotUs=20, brainUs=50, tickUs=tick,
                   peakSnapshotUs=70, peakBrainUs=brain_peak, peakTickUs=peak))
    return row | options


def report(*rows, budget=50_000):
    return analyze(map(json.dumps, rows), budget)


def instrumented(seconds, ticks, slow=0):
    record = dict(sequence=1, tick=7, snapshotUs=70, brainUs=800, tickUs=1_000,
                  phase="mission", task="mine", strategy="shaft_down")
    data = dict(completedTicks=ticks, ticksOver50ms=slow, peakSnapshotSequence=1, peakBrainSequence=1,
                peakTickSequence=1, lastOver50msSequence=0, contexts=[record])
    if slow:
        peak = dict(record, sequence=4, tick=10, snapshotUs=60, brainUs=57_816, tickUs=58_404,
                    beforeTask="goto", beforePhase="exploring", task="mission")
        data.update(peakBrainSequence=4, peakTickSequence=4, lastOver50msSequence=4)
        data["contexts"].append(peak)
        if slow > 1:
            data["lastOver50msSequence"] = ticks
            data["contexts"].append(dict(peak, sequence=ticks, tick=15, tickUs=53_000, brainUs=51_000))
        return sample(seconds, peak=58_404, brain_peak=57_816, agentTimingDetail=data)
    return sample(seconds, agentTimingDetail=data)


class Timing(unittest.TestCase):
    def test_exact_peak_context_and_count_are_independent_of_sample_budget(self):
        r = report(instrumented(1,3), instrumented(2,5,1), instrumented(3,20,6), budget=100_000)
        counter, = r["adapterCounters"]
        self.assertEqual(r["overBudgetTickRecords"], 0)
        self.assertEqual((counter["observedTicks"],counter["observedOver50ms"]),(17,6))
        self.assertEqual(counter["peaks"]["peakBrainUs"]["tick"],10)
        self.assertEqual(counter["peaks"]["peakSnapshotUs"]["tick"],7)
        self.assertEqual(counter["peaks"]["peakTickUs"]["beforeTask"],"goto")
        self.assertEqual(counter["lastOver50ms"]["sequence"],20)
        self.assertEqual([v["newOverruns"] for v in counter["overrunSamples"]],[1,5])
        with patch("builtins.print") as output:
            display(dict(r,path="test"))
            self.assertIn("pass 4, game tick 10",str(output.call_args_list))

    def test_terrain_is_bound_to_the_slow_pass_and_optional_on_old_clients(self):
        slow = instrumented(2,5,1)
        terrain = dict(hits=5766, fetches=2885, unknown=1, evictions=1)
        slow["agentTimingDetail"]["contexts"][-1]["brainTerrain"] = terrain
        r = report(instrumented(1,3), slow)
        counter, = r["adapterCounters"]
        self.assertEqual(counter["lastOver50ms"]["brainTerrain"], terrain)
        self.assertNotIn("brainTerrain", counter["peaks"]["peakSnapshotUs"])
        with patch("builtins.print") as output:
            display(dict(r,path="test"))
            self.assertIn("2885 fetches (1 unknown), 5766 cache hits, 1 evictions",str(output.call_args_list))

    def test_adapter_restarts_and_first_sample_baselines(self):
        r = report(instrumented(1,60,8),instrumented(2,70,9),instrumented(3,10,1))
        a,b = r["adapterCounters"]
        self.assertEqual(a["ticksOver50ms"],9)
        self.assertEqual(a["observedOver50ms"],1)
        self.assertEqual(b["observedOver50ms"],0)
        self.assertEqual(r["segments"][1]["reason"],"counter-reset")
        with self.assertRaises(ValueError):
            report(instrumented(1,10,1),instrumented(2,11,4))

    def test_invalid_peak_references_do_not_fabricate_attribution(self):
        for key,value in [("completedTicks",False),("ticksOver50ms",90),("lastOver50msSequence",0),
                          ("peakBrainSequence",1),("contexts",[]),("peakTickSequence",17)]:
            s = instrumented(1,7,1)
            s["agentTimingDetail"][key] = value
            self.assertIsNone(timing_detail(s["agentTimingDetail"],s["agentTimingUs"]),key)
            self.assertEqual(report(s)["adapterCounters"],[])
        self.assertEqual(report(sample(1))["adapterCounters"],[])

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
