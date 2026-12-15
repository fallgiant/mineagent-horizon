"""Offline proof tests for the supplied Series 8 snow fixture."""
from copy import deepcopy
import unittest
from unittest.mock import patch

import snow_stair_lab as lab
from snow_stair_lab import X, Y, Z, GRASS, SNOW


class SnowStair(unittest.TestCase):
    def setUp(self):
        self.page = dict(epoch="e", cursor=8, truncated=False, events=[
            dict(type="campaign_started", id=7), dict(type="campaign_cancelled", id=8)])
        self.rows = [dict(tick=i*6, running=1 <= i <= 4, pos=[X, Y-d, Z+d],
                          ground=True, hp=20, air=300, wet=False,
                          cursor=6+(i>0)+(i>4), strategy="stone_stair" if 1<=i<=4 else None,
                          broken=2*d if i<=4 else 0)
                     for i,d in enumerate((0,0,1,2,3,3,3,3))]

    def test_capture(self):
        c = lab.terrain()
        self.assertEqual(len(c), 1859)
        self.assertEqual(list(c.values()).count(SNOW), 140)
        for x in [X, X-4]:
            self.assertEqual(c[x,Y,Z], SNOW)
            self.assertEqual(c[x,Y-1,Z], GRASS)
        self.assertEqual(c[X,Y,Z-1], GRASS)
        self.assertEqual(c[X,Y,Z+1], SNOW)
        self.assertNotIn("iron_ore", c.values())
        self.assertFalse(any(k.endswith("_shovel") for k in lab.KIT))
        self.assertEqual(lab.KIT["cooked_rabbit"], 1)
        self.assertEqual(lab.KIT["rabbit"], 1)
        self.assertTrue(lab.GOAL["allowBreak"])
        self.assertNotIn("observedAt", lab.GOAL)

    def test_multiple_directions_and_server_proof(self):
        for dx,dz in [(1,0),(-1,0),(0,1)]:
            rows = deepcopy(self.rows)
            for row in rows:
                d = Y-row["pos"][1]
                row["pos"] = [X+dx*d,Y-d,Z+dz*d]
            proof = lab.verify(rows, "e", self.page)
            self.assertEqual(proof["heldTicks"], 12)
            with patch.object(lab.field, "expect") as expect:
                lab.receipts(proof)
                self.assertEqual(expect.call_count,10)
                expect.assert_any_call((X,Y-1,Z), GRASS)
                expect.assert_any_call((X+dx,Y,Z+dz), "air")
                expect.assert_any_call((X+dx,Y-1,Z+dz), "air")
                expect.assert_any_call((X+dx,Y-2,Z+dz), "dirt")

    def test_no_shortcuts(self):
        for i,key,value in [(0,"pos",[X-4,Y,Z]),(1,"hp",19),(2,"ground",False),
                            (2,"wet",True),(2,"air",297),(2,"pos",[X+1,Y-1,Z+1]),
                            (3,"cursor",3),(3,"tick",65),(4,"ground",False),
                            (5,"pos",[X,Y-3,Z+4]),(6,"ground",False),(-1,"tick",39)]:
            with self.subTest(i=i,key=key):
                rows=deepcopy(self.rows)
                rows[i][key]=value
                with self.assertRaises(RuntimeError):
                    lab.verify(rows,"e",self.page)
        for key,value in [("broken",0),("strategy","change_stair_origin")]:
            with self.assertRaises(RuntimeError):
                lab.verify([dict(r,**{key:value}) for r in self.rows],"e",self.page)
        # The north face is raised grass. A dry descent through it does not
        # demonstrate passage through a layer of snow at the feet.
        with self.assertRaises(RuntimeError):
            lab.verify([dict(r,pos=[X,r["pos"][1],2*Z-r["pos"][2]]) for r in self.rows],"e",self.page)

    def test_reject_frozen_landing(self):
        rows = deepcopy(self.rows)
        for row in rows[5:]:
            row["tick"] = rows[5]["tick"]
        with self.assertRaisesRegex(RuntimeError, "stable stop"):
            lab.verify(rows, "e", self.page)

    def test_history(self):
        for change in [dict(truncated=True),dict(epoch="other"),dict(cursor=7),dict(events=[]),
                       dict(events=[self.page["events"][0],dict(id=8,type="block_placed")])]:
            with self.assertRaises(RuntimeError):
                lab.verify(self.rows,"e",dict(self.page,**change))

    def test_trial_requires_server_and_audit_after_stop(self):
        for failure in ("audit","server"):
            with patch.object(lab,"setup"),patch.object(lab,"playing_tick"), \
                    patch.object(lab.field_lab,"session"),patch.object(lab.field,"ticks",side_effect=AssertionError("command during audit")), \
                    patch.object(lab.time,"sleep"),patch.object(lab,"sample",side_effect=self.rows), \
                    patch.object(lab.mq,"ctl",return_value={"last":0}), \
                    patch.object(lab.mq,"call",side_effect=[{"active":True},{"active":False},self.page]) as call, \
                    patch.object(lab,"audit",side_effect=RuntimeError("audit") if failure=="audit" else None), \
                    patch.object(lab.field,"expect",side_effect=RuntimeError("server")):
                with self.assertRaisesRegex(RuntimeError,failure):
                    lab.trial(None,"e",lambda:False)
                self.assertEqual([c.args[0] for c in call.call_args_list],
                                 ["agent.campaign_start","agent.campaign_cancel","agent.wait"])


if __name__ == "__main__":
    unittest.main()
