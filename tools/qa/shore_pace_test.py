"""Offline diagnostic tests with no client or world access."""
import unittest

from shore_pace import summarize


def row(t, x, y, cuts=1, pending=None, **kw):
    obs = dict(event="ocean", elapsed=t, player=[x+.5,y,10.5], phase="endgame",
               onGround=True, inWater=False, vehicleObserved=True, vehicle=None,
               vehicleId=None, vehicleYaw=None, health=20, air=300, hazard=False,
               boat=dict(active=False), stronghold=dict(ocean=dict(
                   surface=63, entrance=[0,63,10], cuts=cuts, pending=pending)))
    return dict(obs, **kw)


def report(*samples):
    return summarize([dict(event="trial",case="ocean_entry"),
                      dict(event="frozen",elapsed=2,target=[0,0]), *samples])


class Shore(unittest.TestCase):
    def test_new_request_can_coincide_with_previous_landing(self):
        r = report(row(3,0,63,pending=[1,62,10]),
                   row(4,1,63,pending=[1,62,10]),
                   row(5,1,62,2,[2,61,10]), row(6,2,61,2),
                   row(7,2,61,2), row(8,2,63,2), dict(event="failed",reason="SIGTERM"))
        self.assertEqual((r["distinctGroundedTreads"],r["maxRiseAfterDescent"]), (2,2))
        self.assertEqual(r["times"]["resurfaced"],8)
        self.assertEqual(r["times"]["shoreToLowest"],3)
        self.assertEqual(r["terminal"],"SIGTERM")
        self.assertTrue(r["diagnosticOnly"])

    def test_pending_fractional_wet_and_disconnected_have_no_credit(self):
        for sample in [row(4,1,62.42), row(4,1,62,onGround=False), row(4,1,62,inWater=True),
                       row(4,1,62,vehicleObserved=False), row(4,2,62), row(7,1,62),
                       row(4,1,62,supplyMenus=["inventory"])]:
            r = report(row(3,0,63,pending=[1,62,10]),sample)
            self.assertEqual(r["peakDispatched"],1)
            self.assertEqual(r["distinctGroundedTreads"],0)
            self.assertIsNone(r["lowestTreadY"])

    def test_backtrack_does_not_imply_ascent_or_completion(self):
        rows = [row(3,0,63,pending=[1,62,10]),row(4,1,62.91),row(5,0,63)]
        for item in rows[1:]:
            item["stronghold"]["ocean"].update(backtracks=1,backtrack=[0,63,10])
        r = report(*rows)
        self.assertEqual((r["reportedBacktracks"],r["distinctBacktrackLandings"]),(1,1))
        self.assertEqual(r["maxRiseAfterDescent"],0)
        self.assertIsNone(r["lowestGroundedY"])
        self.assertEqual(r["terminal"],"incomplete")

    def test_pickup_miss_grouped_by_launch_not_repeated_status(self):
        samples = []
        for t,status in enumerate(["recovering","awaiting_pickup","timed_out","timed_out"],3):
            b = dict(active=False,lastLaunch=dict(tick=120),recovery=status,
                     recoveryTrace=dict(hullGone=t>3))
            samples.append(row(t,0,63,boat=b,phase="swimming_ashore"))
        r = report(*samples)
        self.assertEqual(r["intervals"]["swimmingPhase"],3)
        self.assertEqual(r["recoveries"],[dict(launchTick=120,status="timed_out",
                                            hullGone=True,at=5,observedSeconds=2)])

    def test_handoff_preserves_depth_without_turning_room_search_into_steps(self):
        later = row(6, 3, 61, 1)
        later["stronghold"]["ocean"].update(entrance=None, surface=None, roomSearch=1)
        r = report(row(3, 0, 63, 1, [1,62,10]), row(4, 1, 62, 2, [2,62,10]),
                   row(5, 2, 62, 2), later)
        self.assertEqual(r["peakDispatched"], 2)
        self.assertEqual(r["distinctLevelLandings"], 1)
        self.assertEqual(r["lowestTreadY"], 62)
        self.assertEqual(r["lowestGroundedY"], 61)

    def test_order_and_time_are_checked(self):
        for samples in [(row(5,1,63),row(5,0,63)), (row(1,1,63),),
                        (row(3,0,63,2),row(4,0,63,1))]:
            with self.assertRaises(ValueError):
                report(*samples)


if __name__ == "__main__":
    unittest.main()
