"""Offline replay evidence tests. No game process or control socket."""
from copy import deepcopy
import unittest
from unittest.mock import patch

import shaft_return_lab as lab
from shaft_return_lab import X,Y,Z,TOP,BOTTOM


def example():
    rows = []

    def row(y, strategy=None, kind=None, z=Z, running=True):
        rows.append(dict(pos=[X+.5,y,z+.5], tick=15+10*len(rows), cursor=3+int(bool(rows)),
                         running=running, strategy=strategy, move=dict(kind=kind), handles=y>=BOTTOM,
                         wet=False, air=300, ground=True, hp=20))

    row(Y,running=False)
    for y in range(Y,BOTTOM-1,-1):
        row(y,"shaft_down","downward")
    row(BOTTOM,"cut_return_step","ascend")
    for y in range(BOTTOM+1,TOP+1):
        row(y,"shaft_up","pillar",Z-1)
    row(TOP,z=Z-1,running=False)
    cells = lab.terrain()
    for y in range(BOTTOM,Y):
        del cells[X,y,Z]
    for y in range(BOTTOM+1,TOP):
        cells[X,y,Z-1] = "dirt"
    page = dict(epoch="same",cursor=4,truncated=False,events=[dict(type="campaign_started",id=4)])
    return rows,page,cells


class ShaftReturn(unittest.TestCase):
    def test_five_columns(self):
        self.assertEqual(len(lab.CAPS),12)
        self.assertEqual({(x-X,z-Z) for x,_,z in lab.CAPS},{(0,0),(1,0),(-1,0),(0,1)})
        self.assertTrue(all(y>Y+6 for (_,y,_),v in lab.CAPS.items() if v=="iron_ore"))
        rows,page,cells=example()
        proof=lab.verify(rows,"same",page,cells)
        self.assertEqual(proof["horizontalBlocks"],1)
        self.assertEqual(proof["returnTicks"],(TOP-BOTTOM+1)*10)
        self.assertNotIn("waypoints",lab.GOAL)

    def test_missing_cap_wall_or_pillar(self):
        rows,page,cells=example()
        for p in [*lab.CAPS,(X,TOP-1,Z-1),(X-1,Y,Z),(X,BOTTOM-1,Z)]:
            changed=cells.copy()
            del changed[p]
            with self.subTest(p=p),self.assertRaises(RuntimeError):
                lab.verify(rows,"same",page,changed)

    def test_motion_and_campaign_required(self):
        rows,page,cells=example()
        for i,change in [(10,dict(strategy=None)),(11,dict(pos=[X+1.5,BOTTOM+1,Z+.5])),
                         (-1,dict(running=True)),(1,dict(tick=1000)),(8,dict(hp=16)),
                         (20,dict(wet=True)),(4,dict(cursor=1))]:
            copy=deepcopy(rows)
            copy[i].update(change)
            with self.subTest(i=i),self.assertRaises(RuntimeError):
                lab.verify(copy,"same",page,cells)
        for key in ("handles","move","strategy"):
            with self.assertRaises(RuntimeError):
                lab.verify([{**r,key:None} for r in rows],"same",page,cells)
        for change in [dict(truncated=True),dict(epoch="other"),dict(cursor=9),
                       dict(events=[dict(type="navigation_started",id=4)])]:
            with self.assertRaises(RuntimeError):
                lab.verify(rows,"same",{**page,**change},cells)

    def test_matched_comparison_rejects_ties(self):
        new=dict(version="b",returnTicks=500,horizontalBlocks=1.1,columns=[0,1],rise=28)
        old=dict(version="a",returnTicks=612,horizontalBlocks=4.2,columns=[0,1,2],rise=28)
        self.assertEqual(lab.compare(old,new),dict(ticksSaved=112,horizontalSaved=3.1))
        for key in ("version","returnTicks","horizontalBlocks","columns"):
            with self.assertRaises(RuntimeError):
                lab.compare({**old,key:new[key]},new)

    def test_failed_baseline_never_counts_as_a_timing_win(self):
        candidate = dict(version="new", passed=True, capsPreserved=12)
        with patch.object(lab, "emit"), patch.object(lab, "compare") as compare, \
             patch.object(lab, "disposable", side_effect=RuntimeError("Ore or gravel cap disturbed")):
            result = lab.paired(candidate, "old", lambda: False)
        self.assertFalse(result["passed"])
        self.assertFalse(result["comparisonValid"])
        self.assertFalse(result["baselinePassed"])
        self.assertIsNone(result["comparison"])
        self.assertEqual(result["candidate"], candidate)
        self.assertIn("Ore or gravel cap disturbed", result["reason"])
        compare.assert_not_called()

    def test_valid_baseline_still_requires_both_improvements(self):
        candidate = dict(version="new", passed=True, rise=28, returnTicks=858,
                         horizontalBlocks=1., columns=[0,1])
        baseline = dict(candidate, version="old", returnTicks=981,
                        horizontalBlocks=3., columns=[0,1,2])
        with patch.object(lab, "emit"), patch.object(lab, "disposable", return_value=baseline):
            result = lab.paired(candidate, "old", lambda: False)
            self.assertTrue(result["comparisonValid"])
            self.assertEqual(result["comparison"]["ticksSaved"], 123)
            baseline["horizontalBlocks"] = 1.
            with self.assertRaises(RuntimeError):
                lab.paired(candidate, "old", lambda: False)

    def test_no_steering(self):
        rows,page,cells=example()
        calls=[]
        def call(tool,**args):
            calls.append(tool)
            return {"agent.campaign_start":dict(active=True),"agent.campaign_cancel":dict(active=False),
                    "agent.wait":page}[tool]
        with patch.object(lab,"setup"), patch.object(lab,"sample",side_effect=rows), \
             patch.object(lab,"observe",return_value=cells), patch.object(lab.mq,"call",side_effect=call), \
             patch.object(lab.mq,"ctl",return_value=dict(last=7,events=[])) as ctl, \
             patch.object(lab.field,"expect") as expect, patch.object(lab.time,"sleep"), \
             patch.object(lab,"emit") as emit:
            lab.trial(None,"same",None,True)
            self.assertEqual(calls,["agent.campaign_start","agent.campaign_cancel","agent.wait"])
            self.assertEqual({c.args[0] for c in ctl.call_args_list},{"events","input-log"})
            self.assertEqual(expect.call_count,len(lab.CAPS))
            emit.assert_called_once_with("history", candidate=True, page=page, capChanges=[])


if __name__=="__main__":
    unittest.main()
