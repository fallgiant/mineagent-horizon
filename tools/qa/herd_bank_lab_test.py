"""Offline geometry and evidence checks, without game controls."""
from collections import Counter
from unittest.mock import patch
import unittest

import herd_bank_lab as lab


def replay():
    x,y,z = lab.START
    rows = [dict(pos=[x+.5-i,y+int(i>0),z+.5], ground=True, wet=False,
                 hp=lab.HP, food=12, tick=4*i, pork=2 if i==37 else 0,
                 pigs={7:39,8:40,9:41},cursor=(10 if not i else 11 if i<35 else 12))
            for i in range(38)]
    events = [dict(id=11,type="campaign_started",data={}),
              dict(id=12,type="combat_technique",data=dict(attack=True,targetId=8))]
    return rows, events


class HerdBank(unittest.TestCase):
    def test_translated_bank_and_extension(self):
        cells = lab.fixture()
        counts = Counter(cells.values())
        self.assertEqual([counts[n] for n in ("birch_log","birch_leaves","water","grass_block")],
                         [51,397,285,297])
        self.assertNotIn(lab.START,cells)
        self.assertEqual(cells[lab.at(3,-2,0)],"stone")
        self.assertEqual(cells[lab.at(3,3,0)],"birch_leaves")
        self.assertTrue(all(32 < lab.math.dist(lab.START,lab.at(x,0,z)) < 48 for x,z in lab.PIGS))
        for (x,y,z),name in cells.items():
            if name != "water":
                continue
            for a,b,c in [(1,0,0),(-1,0,0),(0,-1,0),(0,0,1),(0,0,-1)]:
                p = x+a,y+b,z+c
                if abs(p[0]-lab.ORIGIN[0])<=10 and abs(p[2]-lab.ORIGIN[2])<=10 and p[1]>=lab.ORIGIN[1]-6:
                    self.assertIn(p,cells)

    def test_cuboids_cover_every_cell_once(self):
        cells = lab.fixture()
        seen = {}
        for a,b,name in lab.layout(cells):
            for x in range(a[0],b[0]+1):
                for y in range(a[1],b[1]+1):
                    for z in range(a[2],b[2]+1):
                        self.assertNotIn((x,y,z),seen)
                        seen[x,y,z] = name.removesuffix("[persistent=true]")
        self.assertEqual(seen,cells)

    def test_requires_dry_real_progress_but_no_specific_strategy(self):
        rows,events = replay()
        self.assertEqual(lab.verify(rows,events)["pork"],2)
        for r in rows[1:]:
            r["pos"][2] += 1
        self.assertEqual(lab.verify(rows,events)["attacked"],[8])
        for case in ["spawn","swim","gap","teleport","hurt","early","handoff","empty","other"]:
            rows,events = replay()
            if case=="spawn":
                rows[0]["pigs"][7]=4
            if case=="swim":
                rows[6]["wet"]=True
            if case=="gap":
                del rows[3:14]
            if case=="teleport":
                rows[4]["pos"][0]-=8
            if case=="hurt":
                rows[17]["hp"]-=1
            if case=="early":
                for r in rows[1:]:
                    r["pork"]=1
            if case=="handoff":
                events.pop(0)
            if case=="empty":
                rows[-1]["pork"]=0
            if case=="other":
                events[-1]["data"]["targetId"]=25
            with self.subTest(case=case), self.assertRaises(RuntimeError):
                lab.verify(rows,events)

    def test_observation_rejects_missing_terrain(self):
        cells=lab.fixture()
        blocks=[[*p,"minecraft:"+name] for p,name in cells.items()]
        with patch.object(lab.mq,"ctl",return_value=dict(blocks=blocks)):
            lab.check_terrain(cells)
            blocks.pop()
            with self.assertRaises(RuntimeError):
                lab.check_terrain(cells)


if __name__=="__main__":
    unittest.main()
