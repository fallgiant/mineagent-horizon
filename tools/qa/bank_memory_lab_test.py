"""Offline checks for the supplied bank memory fixture and its verdict."""
from copy import deepcopy
import math
import unittest

import bank_memory_lab as qa


def trace():
    first = dict(pos=list(qa.START), items=qa.KIT.copy(), hay=True, shelf=True,
                 hp=20, dim=qa.stair.OVER, phase="idle", strategy=None, sources=24, rim=[])
    top = list(qa.at(1,6,-50))
    food = dict(first, pos=top, items=dict(qa.KIT, wheat=9), hay=False, phase="mission")
    trip = dict(food, phase="exploring", items=dict(qa.KIT,bread=3),
                strategy="approach_bank", destination=qa.at(1,2,-18))
    rows = [first, dict(first, phase="exploring", strategy="approach_field"), food, trip,
            dict(trip, pos=list(qa.at(1,4,-31))), dict(trip, pos=list(qa.START)),
            dict(trip, phase="speedcasting", strategy=None, pos=list(qa.at(1,0,-1)),
                 plan=dict(kind="speedcast",compactEdge=True), sources=22, rim=list(qa.RIM))]
    return [dict(row, tick=i*10, cursor=i, seconds=i*.5) for i,row in enumerate(rows)]


class Memory(unittest.TestCase):
    def test_complete(self):
        self.assertEqual(qa.verify(trace())["firstRimSeconds"], 3.)

    def test_incomplete_or_assisted(self):
        for i, updates in [(0,dict(items=dict(qa.KIT, bread=2))), (1,dict(strategy="survey_bank")),
                           (2,dict(hay=True)), (3,dict(items=qa.KIT)), (3,dict(pos=list(qa.START))),
                           (3,dict(strategy="surface_forage")), (3,dict(destination=qa.HAY)),
                           (3,dict(hay=True)), (3,dict(sources=23)), (4,dict(shelf=False)),
                           (4,dict(hp=19)), (4,dict(strategy="change_bearing")),
                           (4,dict(items=dict(qa.KIT, obsidian=1))), (5,dict(pos=list(qa.HAY))),
                           (6,dict(rim=[])), (6,dict(plan={"kind":"speedcast"}))]:
            with self.subTest(i=i,updates=updates), self.assertRaises(RuntimeError):
                rows = deepcopy(trace())
                rows[i].update(updates)
                qa.verify(rows)

    def test_real_sight_below_covered_columns(self):
        # Evaluate the actual fixture independently of the scorer. Each
        # post-food downward probe begins on solid rock above its source.
        grid = {}
        for a,b,id_ in qa.layout():
            volume = math.prod(q-p+1 for p,q in zip(a,b))
            self.assertLessEqual(volume,32768)
            if id_ == "glass hollow":
                continue
            for x in range(a[0],b[0]+1):
                for y in range(a[1],b[1]+1):
                    for z in range(a[2],b[2]+1):
                        grid[qa.at(x,y,z)] = id_
        for x,y,z in qa.edge.pool(0):
            self.assertEqual(grid[x,y,z],"lava")
            self.assertEqual(grid[x,qa.HAY[1]-1,z],"stone")
            self.assertTrue(all((x,h,z) not in grid for h in range(y+1,y+6)))

        def clear(eye,target):
            n = math.ceil(20*math.dist(eye,target))
            for i in range(n):
                p = tuple(math.floor(a+(b-a)*i/n) for a,b in zip(eye,target))
                if p == tuple(map(math.floor,target)):
                    return
                self.assertIn(grid.get(p), (None, "lava"), (eye, target, p))

        x,y,z = qa.START
        h,k,l = qa.HAY
        self.assertEqual(math.floor(y+1.62+.1*(z-l)),k)
        clear((x+.5,y+1.62,z+.5),(h+.5,k+.5,l+.5))
        for source in (qa.START, qa.at(1,6,-50), qa.at(1,6,-49)):
            eye = (source[0]+.5,source[1]+1.62,source[2]+.5)
            for p,height in ((qa.at(1,-1,2),.88),(qa.at(4,0,2),.5)):
                clear(eye,(p[0]+.5,p[1]+height,p[2]+.5))


if __name__ == "__main__":
    unittest.main()
