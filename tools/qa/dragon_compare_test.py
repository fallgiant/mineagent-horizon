"""Offline tests for sampled End trial comparisons."""
import unittest

from dragon_compare import analyze, compare
from dragon_report_test import sample, trace


def row(t, hp, arrows=192, phase=0, target=3):
    r = sample(t, boss=hp, arrows=arrows, phase=phase)
    r.update(attackState="draw", targetId=target)
    if hp is None:
        r["dragon"] = {}
    return r


class Comparison(unittest.TestCase):
    def test_regeneration_and_net_thresholds(self):
        result = analyze(trace(row(1, 200), row(2, 150), row(3, 176), row(4, 120), row(5, 99)))
        self.assertEqual(result["totals"]["loss"], 127)
        self.assertEqual(result["totals"]["healing"], 26)
        self.assertEqual(result["firstObserved"]["25"]["seconds"], 2)
        self.assertEqual(result["firstObserved"]["50"]["seconds"], 5)
        self.assertIsNone(result["firstObserved"]["75"])

    def test_transitions_and_incidental_targets(self):
        result = analyze(trace(row(1, 200), row(2, 200, 190), row(3, 190, 189, 1),
                               row(4, 190, 190, 1), row(5, 190, 189, 1, 9)))
        self.assertEqual(result["totals"]["arrowsSpent"], 4)
        self.assertEqual(result["totals"]["arrowsGained"], 1)
        self.assertEqual(result["totals"]["arrowsWhileEngaged"], 3)
        self.assertEqual(result["byPhase"]["transition"]["loss"], 10)
        self.assertEqual(result["byPhase"]["strafe"]["engagedSeconds"], 1)

    def test_tracking_loss_and_long_interval(self):
        result = analyze(trace(row(0, 200), row(1, None), row(2, 149), row(8, 99, 151), row(9, None)))
        self.assertEqual(result["trackingGaps"], 2)
        self.assertEqual(result["stockUnknownSeconds"], 6)
        self.assertEqual(result["gapNetLoss"], 101)
        self.assertFalse(result["trackingAtEnd"])
        self.assertEqual(result["totals"]["loss"], 0)
        self.assertEqual(result["totals"]["arrowsSpent"], 0)
        self.assertEqual(result["lastSeen"]["hp"], 99)
        self.assertFalse(result["firstObserved"]["25"]["continuous"])
        self.assertIsNone(compare(result, result)["firstObservedSecondsDelta"]["50"])

    def test_death_inventory_reset_and_idle_target(self):
        idle = row(2, 200)
        idle["attackState"] = "idle"
        result = analyze(trace(row(1, 200), idle, sample(3, hp=0, arrows=0)))
        self.assertEqual(result["totals"]["arrowsSpent"], 0)
        self.assertEqual(result["totals"]["engagedSeconds"], 0)

    def test_changed_boss_and_mixed_trials_rejected(self):
        changed = row(2, 150)
        changed["dragon"]["id"] = 5
        for extra in [changed, row(0, 150), row(2, -1), row(2, 150, -1), trace()[0]]:
            with self.assertRaises(ValueError):
                analyze(trace(row(1, 200), extra))

    def test_observation_delta_only_for_witnessed_thresholds(self):
        base = analyze(trace(row(1, 200), row(3, 150)))
        trial = analyze(trace(row(1, 200), row(2, 50)))
        self.assertEqual(compare(base, trial)["firstObservedSecondsDelta"],
                         {"25": -1, "50": None, "75": None})
        self.assertEqual(compare(base, trial)["byPhaseDelta"]["holding"]["loss"], 100)
        self.assertFalse(trial["resultRecorded"])


if __name__ == "__main__":
    unittest.main()
