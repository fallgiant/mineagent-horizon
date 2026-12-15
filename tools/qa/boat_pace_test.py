"""Offline checks for boat timing diagnostics."""
import unittest

from boat_pace import summarize


def sample(t, prep=0, phase="Idle", outcome="", ident=None):
    return dict(event="water", elapsed=t, player=[t*4, 63, 0], vehicleObserved=True,
                vehicle="minecraft:oak_boat" if ident else None, vehicleId=ident,
                boat=dict(phase=phase, preparation=prep, outcome=outcome))


class Pace(unittest.TestCase):
    def test_multiple_hulls_and_only_one_craft_observed(self):
        rows = [sample(0, 1), sample(1, 2), sample(2, 2, outcome="approaching_bank"),
                sample(3, 2, "Launch"), sample(4, ident=8), sample(5, ident=8),
                sample(6, 1), sample(7, 2, outcome="approaching_bank"),
                sample(8, ident=3), sample(9, ident=3), dict(event="arrived", elapsed=10)]
        event = dict(type="crafting_completed", id=4, data=dict(completed=[
            dict(item="minecraft:oak_boat", verifiedGain=1)]))
        rows[2]["provision"] = rows[3]["provision"] = dict(events=[event])
        report = summarize(rows)
        self.assertEqual(report["sampledSeconds"], dict(unclassifiedMovement=3, bankWalk=1, mount=1,
                                                      ride=2, transition=1, bankAndMount=1))
        self.assertEqual([m["bankToBoardSpan"] for m in report["observedMounts"]], [2, 1])
        self.assertEqual([x["gain"] for x in report["craftCompletions"]], [1])
        self.assertEqual(report["arrivalSeconds"], 10)
        self.assertEqual(report["recordedTerminal"], "incomplete")

    def test_failed_and_incomplete_runs_do_not_imply_arrival(self):
        samples = [sample(2, 1), sample(3, 1), sample(7, 1)]
        for ending in [[], [dict(event="failed", reason="timeout")]]:
            report = summarize(samples+ending)
            self.assertEqual(report["sampledSeconds"], dict(unclassifiedMovement=1, gap=4))
            self.assertIsNone(report["arrivalSeconds"])
            self.assertEqual(report["recordedTerminal"], "failed" if ending else "incomplete")

    def test_old_log_without_adapter_samples(self):
        report = summarize([dict(event="frozen", elapsed=12), dict(event="arrived", elapsed=321),
                            dict(event="failed", reason="audit")])
        self.assertEqual(report["afterSolveSeconds"], 309)
        self.assertIsNone(report["sampledSeconds"])
        self.assertEqual(report["recordedTerminal"], "failed")

    def test_missing_observations_and_vehicle_swaps_are_not_rides(self):
        rows = [sample(t, ident=t+1) for t in range(5)]
        rows[2]["vehicleObserved"] = False
        self.assertEqual(summarize(rows)["sampledSeconds"], dict(transition=2, unknown=2))

    def test_persistent_counter_is_not_a_task_clock(self):
        rows = []
        for t in range(16):
            rows.append(sample(t, 4, outcome="coastal_preparation"))
            if t % 5 == 0:
                rows.append(dict(event="travel", elapsed=t,
                                 phase="boat_supply" if t <= 5 else "endgame"))
        report = summarize(rows)
        self.assertEqual(report["sampledSeconds"],
                         dict(provision=5, unclassifiedMovement=5, travel=5))
        self.assertEqual(report["supplySampleTimes"], [0, 5])
        self.assertEqual(len(report["preparationCounterChanges"]), 1)
        self.assertEqual(report["legs"][-1]["sampledXZ"], 20)

    def test_sparse_phase_samples_do_not_claim_the_intervening_time(self):
        rows = []
        for t in range(11):
            row = sample(t, 4, outcome="supply_unavailable")
            row["player"] = [0, 64, 0]
            rows.append(row)
            if t in (0, 10):
                rows.append(dict(event="travel", elapsed=t, phase="boat_supply"))
        report = summarize(rows)
        self.assertEqual(report["sampledSeconds"], dict(uncertain=10))
        self.assertIsNone(report["provisionEstimateSeconds"])

    def test_reject_reordered_samples(self):
        with self.assertRaises(ValueError):
            summarize([sample(3), sample(2)])


if __name__ == "__main__":
    unittest.main()
