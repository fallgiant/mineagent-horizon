"""Offline evidence rejection for the matched sprint comparison."""
import math
import unittest

import sprint_pair_lab as lab


def frames(pace):
    positions = [0,0]+[min(40,i*pace) for i in range(math.ceil(40/pace)+1)]+[40]*10
    return [dict(tick=100+i,position=[lab.START[0]+x,*lab.START[1:]], health=20,
                 on_ground=True,effects=False) for i,x in enumerate(positions)]


def history():
    return dict(cursor=8,epoch="E",truncated=False,events=[
        dict(id=7,type="navigation_started",data=dict(goal=lab.GOAL)),
        dict(id=8,type="navigation_arrived",data=dict(position=lab.END))])


def verify(allowed,pace,**changes):
    data = dict(allow=allowed,frames=frames(pace),stats=dict(sp_run=4000 if allowed else 0,
                sp_walk=0 if allowed else 4000),history=history(),after=6,epoch="E")
    return lab.verify(**dict(data,**changes))


class Sprint(unittest.TestCase):
    def test_paired(self):
        result = lab.compare(verify(True,.28),verify(False,.215))
        self.assertAlmostEqual(result["savedTicks"],32/.215-32/.28)
        self.assertEqual(len(result["walk"]["splits"]),8)

    def test_sprint_leaks_and_lost_receipts(self):
        for stats in (dict(sp_run=16,sp_walk=3984),dict(sp_run=0,sp_walk=0)):
            with self.assertRaises(RuntimeError):
                verify(False,.215,stats=stats)
        with self.assertRaises(RuntimeError):
            verify(True,.28,stats=dict(sp_run=3200,sp_walk=800))
        for key,val in (("truncated",True),("cursor",9),("epoch","foreign"),("events",[])):
            with self.assertRaises(RuntimeError):
                verify(True,.28,history=dict(history(),**{key:val}))

    def test_motion_failures(self):
        for key,val in dict(tick=0,on_ground=False,effects=True,health=18,
                            position=[lab.X+5,lab.Y,lab.Z+.8]).items():
            data = frames(.28)
            data[6][key]=val
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                verify(True,.28,frames=data)
        with self.assertRaises(RuntimeError):
            verify(False,.215,frames=frames(.215)[:-9])

    def test_interrupted_split_even_with_fast_average(self):
        data = frames(.28)
        for _ in range(5):
            data.insert(54,dict(data[53]))
        for i,f in enumerate(data):
            f["tick"]=100+i
        with self.assertRaisesRegex(RuntimeError,"Sprint interrupted"):
            verify(True,.28,frames=data)

    def test_reversed_or_negligible_gain(self):
        with self.assertRaises(RuntimeError):
            lab.compare(verify(False,.215),verify(True,.28))
        with self.assertRaises(RuntimeError):
            lab.compare(verify(True,.245),verify(False,.225))


if __name__=="__main__":
    unittest.main()
