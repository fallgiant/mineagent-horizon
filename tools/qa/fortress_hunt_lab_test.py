import unittest

from fortress_hunt_lab import CASES,cage,point,local,geometry,verify


def replay(case):
    _,_,lane,rise,_,_=CASES[case]
    rows=[]
    for i,(x,y,z) in enumerate([(-30,112,0),(-22,112,lane),(-15,112,lane),(-6,112,0),
                                (1,112,1),(7,112+rise,1),(12,112+rise,0),(20,112+rise,0)]):
        pos=list(point(case,x,y,z))
        pos[0]+=.5
        pos[2]+=.5
        rows.append(dict(pos=pos,tick=20*i,elapsed=i,ground=True,hp=20,blazes=[cage(case)] if i>=6 else [],
                         attacks=int(i==7),rods=0,kind="fortress",action="baritone.goto"))
    return rows


class HuntTest(unittest.TestCase):
    def test_rotations(self):
        for case in CASES:
            rows=replay(case)
            self.assertEqual(local(case,rows[0]["pos"]),(-30,112,0))
            self.assertEqual(verify(case,rows)["rods"],0)
            self.assertEqual(sum("spawner{" in cmd for cmd in geometry(case)),1)
            self.assertFalse(any("summon" in cmd for cmd in geometry(case)))

    def test_invalid_trial(self):
        for case in CASES:
            for index,key,value in [(0,"rods",1),(0,"blazes",[cage(case)]),(3,"hp",0),
                                    (4,"tick",90),(6,"blazes",[[0,112,0]]),(7,"attacks",0)]:
                rows=replay(case)
                rows[index][key]=value
                with self.assertRaises(RuntimeError):
                    verify(case,rows)

    def test_no_gap_shortcut(self):
        rows=replay("rise")
        rows[2]["pos"]=[-14.5,112,.5]
        with self.assertRaises(RuntimeError):
            verify("rise",rows)
