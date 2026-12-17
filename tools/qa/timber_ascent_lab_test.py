"""Offline evidence checks for the two-tread handle reserve regression."""
import json
import unittest

import timber_ascent_lab as lab


class TimberAscent(unittest.TestCase):
    def setUp(self):
        self.rows = [dict(pos=[lab.X+i,36+min(12,i),lab.Z], running=i>0, ground=True,
                          hp=20,air=300,wet=False,strategy="leave_stone_stair",picks=lab.PICKS,
                          tick=12*i, cursor=10+(0 if i==0 else 1 if i<=2 else 2 if i<13 else 4),
                          logs=int(i==13)) for i in range(14)]

        def decision(at, returning):
            return dict(next=dict(kind="scout", returnForHandles=returning, lookFor=["oak_log"]),
                        lastPlanSnapshot=dict(block=at))
        self.page = dict(epoch="e",truncated=False,cursor=14,events=[
            dict(id=11,type="mission_ended", data=decision(lab.START,True)),
            dict(id=12,type="mission_ended", data=decision(lab.LANDING,False)),
            dict(id=13,type="mission_step_started", data=dict(tool="baritone.mine",observedAt=lab.LOG)),
            dict(id=14,type="block_mined", data=dict(pos=lab.LOG))])

    def verify(self):
        return lab.verify(json.loads(json.dumps(self.rows)), "e", self.page)

    def test_threshold_crossing_and_log_receipt(self):
        proof = self.verify()
        self.assertEqual((proof["decision"],proof["renewed"],proof["pin"],proof["cut"]),(11,12,13,14))
        self.assertEqual(proof["elapsedTicks"],156)

    def test_missing_or_incorrect_initial_reserve(self):
        self.rows[0]["picks"] = {7:("stone_pickaxe",125),6:("wooden_pickaxe",56)}
        with self.assertRaises(RuntimeError):
            self.verify()

    def test_no_high_replan_or_iron_reversal(self):
        for change in [dict(kind="scout",lookFor=["iron_ore"]),dict(kind="wait")]:
            self.page["events"][1]["data"]["next"] = change
            with self.assertRaises(RuntimeError):
                self.verify()

    def test_missing_handle_commit(self):
        self.page["events"][0]["data"]["next"]["returnForHandles"] = False
        with self.assertRaises(RuntimeError):
            self.verify()

    def test_grounded_reversal_and_discontinuities(self):
        for i,changes in [(2,dict(ground=False)),(3,dict(pos=lab.START)),(3,dict(strategy="stone_stair")),
                          (5,dict(wet=True)),(9,dict(running=False)),(11,dict(tick=300)),(-1,dict(logs=0))]:
            old = self.rows[i]
            self.rows[i] = dict(old,**changes)
            with self.assertRaises(RuntimeError):
                self.verify()
            self.rows[i] = old

    def test_cut_must_be_pinned_and_before_stop(self):
        self.page["events"][2]["data"]["observedAt"] = lab.LANDING
        with self.assertRaises(RuntimeError):
            self.verify()
        self.page["events"][2]["data"]["observedAt"] = lab.LOG
        self.rows[-1]["cursor"] -= 1
        with self.assertRaises(RuntimeError):
            self.verify()

    def test_missing_or_foreign_history(self):
        for change in [dict(truncated=True),dict(epoch="other"),dict(cursor=13)]:
            with self.assertRaises(RuntimeError):
                lab.verify(self.rows, "e", dict(self.page,**change))


if __name__ == "__main__":
    unittest.main()
