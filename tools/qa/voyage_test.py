"""Synthetic diagnostics only. No clients, builds or game controls."""
import json
import unittest

import voyage


def sample(t, x, ident=8, **extra):
    row = dict(event="water", elapsed=t, player=[x, 64, 0], vehicleObserved=True,
               vehicleId=ident, vehicle="minecraft:oak_boat" if ident else None,
               boat=dict(phase="Sail" if ident else "Idle"))
    row.update(extra)
    return row


def report(*rows, case="supplied"):
    return voyage.analyze(map(json.dumps, [
        dict(event="trial", case=case), dict(event="frozen", target=[100,0]), *rows]))


class Voyage(unittest.TestCase):
    def test_length_vs_progress_and_final_launch_detail(self):
        launch = dict(tick=20, source="bank", offsetDegrees=-22.5)
        landed = dict(launch, result="landed", dismount=dict(reason="intermediate_bank", remaining=93))
        result = report(sample(1,10,boat=dict(phase="Sail",lastLaunch=launch)),
                        sample(2,14,boat=dict(phase="Sail",lastLaunch=launch)),
                        sample(3,7,boat=dict(phase="Land",lastLaunch=launch)),
                        sample(4,6,None,boat=dict(phase="Idle",lastLaunch=landed,outcome="landed")),
                        dict(event="passed"))
        self.assertEqual(result["launches"], [landed])
        seg, = result["segments"]
        self.assertEqual((seg["launchTick"],seg["pathBlocks"],seg["displacement"],seg["netProgress"]), (20,11,3,-3))
        self.assertEqual((seg["end"],seg["unmountedAt"]), (3,4))
        self.assertTrue(result["diagnosticsOnly"])
        self.assertNotIn("success",result)

    def test_gaps_do_not_count_unseen_displacement(self):
        result = report(sample(1,0), sample(3,40), sample(4,42,vehicleObserved=False),
                        sample(5,70), sample(6,80,9), sample(7,90,9,supplyMenus=["inventory"]))
        self.assertEqual([r["pathBlocks"] for r in result["segments"]],[0]*5)
        self.assertEqual([r["reasons"] for r in result["gaps"]],
                         [["sample_gap"],["unknown_vehicle"],["changed_mount_or_launch"],["craft_menu"]])
        self.assertTrue(all(r["unmountedAt"] is None for r in result["segments"]))

    def test_delays_distinguish_requested_and_observed(self):
        def prep(t,cursor,logs,events):
            return sample(t,0,None,boat=dict(preparation=1,phase="Idle",outcome="landed"),
                          provision=dict(cursor=cursor,logs=logs,events=events))
        result = report(prep(1,10,[],[]),
                        prep(2,11,["oak_log"],[dict(id=11,type="block_mined")]),
                        prep(3,12,[],[dict(id=12,type="crafting_completed",data=dict(
                            phase="completed",failure=None,active=False,
                            completed=[dict(item="minecraft:oak_boat",verifiedGain=1)]))]),
                        sample(4,1),sample(5,3,None,provision=dict(cursor=14,logs=[],events=[])),
                        case="gather")
        p, = result["preparations"]
        self.assertEqual((p["minedEvents"],p["toFirstLogSeconds"],p["toHullSeconds"],
                          p["toMountSeconds"],p["hullToMountSeconds"]), (1,1,2,3,1))
        self.assertEqual(p["gaps"],0)
        self.assertEqual(result["gaps"][0]["reasons"],["provision_gap"])

    def test_incomplete_ocean_and_absent_inventory(self):
        result = report(sample(2,1,None,event="ocean",phase="boat_supply"),
                        dict(event="failed",reason="Interrupted"),case="ocean_entry")
        self.assertEqual(result["failureReported"],"Interrupted")
        self.assertFalse(result["provisionObserved"])
        p, = result["preparations"]
        self.assertIsNone(p["minedEvents"])
        self.assertIsNone(p["toMountSeconds"])
        self.assertIsNone(p["toFirstLogSeconds"])
        self.assertEqual(result["segments"],[])

    def test_bad_chronology_and_coordinates(self):
        for bad in (sample(2,0), sample(1,0), sample(3,float("nan")),dict(event="trial"),
                    dict(event="frozen",target=[100,0])):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                report(sample(2,1),bad)


if __name__=="__main__":
    unittest.main()
