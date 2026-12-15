"""Offline sample diagnostics, no client or controller imports."""
import json
import unittest

import offshore_report as report

HEADER = dict(event="trial", case="offshore_pickup", fixture="boat_pickup", version="fixture", attempt=1)


def row(t, status, forward, depth, item=None, wet=True, stock=0):
    trace = dict(anchor=[1,170,-97.5], surfaceFetchTick=100 if t>=2 else None,
                 lastClickTick=87, hullGone=True, lastHull=[1,169.5,-96.3], nearbyItem=item)
    boat = dict(recovery=status, phase="Idle" if status in ("missed_drop","collected") else "Recover",
                recoveryTrace=trace, lastRecovery={"tick":106} if status=="collected" else None)
    return dict(event="water", elapsed=t, boat=boat, player=[1,170-depth,-97.5+forward],
                inWater=wet, onGround=not wet, oakBoats=stock)


class Replay(unittest.TestCase):
    def test_drift_and_sampled_turn(self):
        a = dict(id=17,position=[1,169.5,-96])
        b = dict(id=17,position=[.5,168,-95])
        result = report.summarize([
            HEADER, row(1,"awaiting_pickup",0,0,a,False),
            row(2,"surface_pickup",1,.4,a),
            row(2.2,"returning_dry",1.4,.7,b),
            row(2.4,"returning_dry",1.5,.5,b),
            row(2.6,"returning_dry",1,.1,b),
            row(3,"missed_drop",.1,0,b,False),
            row(3.2,"missed_drop",-.3,0,b,False),
            dict(event="shutdown",exitCode=0)])
        self.assertTrue(result["diagnosticOnly"])
        self.assertNotIn("passed",result)
        self.assertEqual(result["firstReturnSignal"]["afterFetchSeconds"],.2)
        self.assertEqual(result["furthestOut"]["seconds"],2.4)
        self.assertEqual(result["firstInwardMotion"]["seconds"],2.6)
        self.assertEqual(result["deepestPlayer"]["player"]["depth"],.7)
        self.assertEqual(result["deepestItem"]["item"]["depth"],2)
        self.assertEqual(result["nearestDuringFetch"]["gap"]["forward"],.5)
        self.assertEqual(result["furthestOut"]["player"]["beyondBank"],1.)
        self.assertEqual(result["items"][0]["drift"]["lateral"],-.5)
        self.assertEqual(result["items"][0]["drift"]["below"],1.5)
        self.assertEqual(result["items"][0]["observations"],5)
        self.assertNotIn("item",result["terminal"])
        self.assertEqual(result["terminal"]["seconds"],3)
        self.assertIsNone(result["collectionTicksAfterFetch"])
        self.assertNotIn("samples",result)

    def test_separate_attempts_and_native_receipt_without_score(self):
        rows = [HEADER, row(2,"surface_pickup",.1,0,wet=False),
                row(2.2,"returning_dry",.32,0,wet=False,stock=1),
                row(2.5,"collected",0,0,wet=False,stock=1), dict(event="shutdown",exitCode=0),
                dict(HEADER,attempt=2),dict(event="shutdown",exitCode=1)]
        a,b = report.reports(map(json.dumps, rows), samples=True)
        self.assertEqual(a["collectionTicksAfterFetch"],6)
        self.assertIsNone(a["firstWater"])
        self.assertEqual(a["firstGain"]["seconds"],2.2)
        self.assertFalse(a["sawPickupCheck"])
        self.assertEqual(len(a["samples"]),3)
        self.assertEqual(b["attempt"],2)
        self.assertIsNone(b["anchor"])
        self.assertIsNone(b["terminal"])
        self.assertIsNone(b["collectionTicksAfterFetch"])
        self.assertEqual(b["shutdownExit"],1)

    def test_distinct_item_tracks_missing_offsets_and_unfinished_attempt(self):
        rows = [HEADER, row(1,"awaiting_pickup",0,0,dict(id=1,position=[1,170,-96])),
                row(1.4,"awaiting_pickup",.2,0,dict(id=2,position=[1,169,-95]))]
        result = report.summarize(rows)
        self.assertIsNone(result["terminal"])
        self.assertIsNone(result["observedFetchSeconds"])
        self.assertIsNone(result["nearestDuringFetch"])
        self.assertEqual([d["drift"]["distance"] for d in result["items"]],[0,0])

    def test_reject_malformed_records(self):
        a = row(2,"surface_pickup",1,0)
        b = row(3,"returning_dry",2,0)
        b["boat"]["recoveryTrace"]["anchor"][0] += 1
        for rows in ([],[a],[HEADER,a,a],[HEADER,a,b],[HEADER,dict(a,player=[1,float("nan"),2])],
                     [dict(HEADER,case="other")]):
            with self.assertRaises(ValueError):
                list(report.reports(map(json.dumps,rows)))


if __name__ == "__main__":
    unittest.main()
