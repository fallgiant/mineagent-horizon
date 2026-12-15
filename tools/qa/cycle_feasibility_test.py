"""Offline mechanics and witness tests only."""
import unittest

from cycle_feasibility import full_exposure, geometry, requirement, spaced, study
from cycle_report_test import fixture
from cycle_review_test import trial


def trace():
    rows = fixture()
    rows[1]["screen"] = "playing"
    rows[2]["ok"] = False
    rows[3].update(trial())
    return rows


class Mechanics(unittest.TestCase):
    def test_radius_and_stock(self):
        self.assertEqual(full_exposure(0), 71)
        self.assertAlmostEqual(full_exposure(5), 27.25)
        self.assertEqual(full_exposure(10), 1)
        self.assertEqual(full_exposure(10.01), 0)
        self.assertEqual(requirement(6)["requiredBeforePerch"], 79)
        self.assertEqual(requirement(6, 10)["requiredMean"], 35)
        self.assertEqual(requirement(6, 14)["minimumBeds"], 4)
        with self.assertRaises(ValueError):
            requirement(0)

    def test_spacing_stock_and_takeoff_are_distinct(self):
        hits = {0:40., 4:66., 11:42., 22:60.}
        self.assertEqual(spaced(hits, 3)["cadenceOnlyTicks"], [0,11,22])
        self.assertEqual(spaced(hits, 3)["optimisticPartDamage"], 142.)
        self.assertEqual(spaced(hits, 3, True)["optimisticPartDamage"], 116.)
        self.assertEqual(spaced(hits, 1)["cadenceOnlyTicks"], [4])
        self.assertEqual(spaced({}, 6)["optimisticPartDamage"], 0.)

    def test_cap_needs_head_and_neck_damage_is_not_summed(self):
        head = dict(pos=[.5, 4.5, .5], velocity=[0,0,0])
        neck = dict(pos=[.5, 3.5, .5], velocity=[0,0,0])
        self.assertEqual(geometry([head,neck],[0,0,0],True,False), full_exposure(3))
        self.assertEqual(geometry([head,neck],[0,0,0],True,True), 0.)
        head["velocity"][1] = -1
        self.assertEqual(geometry([head,neck],[0,0,0],True,True), full_exposure(3))

    def test_takeoff_is_separate_and_requires_matching_part_observations(self):
        rows = fixture("supplied_end_win")
        rows[1].update(dragon=dict(phase=4,id=22), dragonContact=dict(phase=4,reach=3,
            head=dict(id=23,distance=4),neck=dict(id=24,distance=2.5)))
        t = study(rows)["takeoff"]
        self.assertEqual(t["inReachSamples"], 1)
        self.assertFalse(t["cycleEligible"])
        rows[1]["dragonContact"]["phase"] = 0
        self.assertIsNone(study(rows)["takeoff"]["inReachSamples"])

    def test_no_inferred_victory_and_no_credit(self):
        rows = trace()
        r = study(rows)
        self.assertEqual(r["outcome"], "failed")
        self.assertFalse(r["creditsEligible"])
        self.assertEqual(r["observedBedDrops"][0]["drop"]["delta"], -43)
        self.assertEqual(r["bracketedPartReads"], 4)
        self.assertEqual(r["sampledWindows"]["rim"]["inbound"]["same"]["eligibleReads"], 2)
        self.assertFalse(r["serverDamage"]["verified"])

    def test_geometry_excludes_gaps_mixed_phase_and_unobserved_sites(self):
        rows = trace()
        event = rows[3]
        event["opportunities"]["samples"][0]["observedByTick"] = None
        event["opportunities"]["samples"][1]["boss"] = 12
        self.assertEqual(study(rows)["bracketedPartReads"], 2)
        for r in event["trace"]:
            r["beds"] = []
        self.assertEqual(study(rows)["sampledWindows"], {})

    def test_positive_net_rises_only_in_tracked_intervals(self):
        rows = trace()
        rows[3]["trace"][-1]["hp"] = 158
        self.assertEqual(study(rows)["observedRise"], 1)
        rows[3]["trace"][-1]["tick"] += 15
        self.assertEqual(study(rows)["observedRise"], 0)
        rows[3]["trace"][2]["boss"] = 70
        with self.assertRaises(ValueError):
            study(rows)

    def test_rotated_angles_cannot_be_scored_as_actual_beds(self):
        rows = trace()
        sample = rows[3]["opportunities"]["samples"][0]
        for i,key in enumerate(("head","neck")):
            sample["parts"][key]["pos"] = [.5,65,-3.5+i]
        result = study(rows)["sampledWindows"]["rim"]["inbound"]
        self.assertEqual(result["same"]["eligibleReads"], 0)
        self.assertGreater(result["rotated"]["eligibleReads"], 0)


if __name__ == "__main__":
    unittest.main()
