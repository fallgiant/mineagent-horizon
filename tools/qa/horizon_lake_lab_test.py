"""Offline evidence mutations and sampled valley geometry."""
import unittest

import horizon_lake_lab as lab


def evidence(hidden=False):
    trace = dict(scanned=True, mode="cast", reads=10240, readDenied=False, origin=list(lab.START),
                 outcome="no_visible_source" if hidden else "approach", seeds=4,
                 horizon=True, horizonColumns=1876, horizonThin=1730, horizonRange=79.9,
                 nearestTested=63.5, nearestVisible=None if hidden else 66.5,
                 visibleSeeds=0 if hidden else 3, bank=None if hidden else list(lab.BANK),
                 dryRoutes=int(not hidden))
    rows = []
    for i in range(2 if hidden else 63):
        dz = max(0, i-1)
        rows.append(dict(tick=20+4*i, pos=list(lab.at(1,max(7-dz,0),-63+dz)),
                         ground=True, wet=False, air=300, hp=20, broken=0,
                         strategy="surface_forage" if hidden else "approach_bank",
                         goal=list(lab.at(1,0,-31)), trace=trace if i else None, cursor=min(i,1)))
    page = dict(epoch="E", truncated=False, cursor=1, events=[dict(id=1,type="campaign_started")])
    return rows, page


class Horizon(unittest.TestCase):
    def test_valley(self):
        cells = {}
        for a,b,name in lab.layout(False):
            size = 1
            for lo,hi in zip(a,b):
                size *= hi-lo+1
            self.assertTrue(1<=size<=32768)
            for x in range(a[0],b[0]+1):
                for y in range(a[1],b[1]+1):
                    for z in range(a[2],b[2]+1):
                        cells[lab.at(x,y,z)] = name
        self.assertEqual(lab.POOL, lab.edge.select(cells, "lava"))
        self.assertEqual(63,min(p[2]-lab.START[2] for p in lab.POOL))
        reads = 0
        for x in range(-32,33,2):
            for z in range(-32,33,2):
                if x*x+z*z <= 1024:
                    for depth in range(1,10):
                        reads += 1
                        if cells.get(lab.at(1+x,7-depth,-63+z), "air") != "air":
                            break
        self.assertGreater(reads,6200)
        # Even with zero overhead, the previous fixed depth sweep cannot
        # reach the first matching ring. Every earlier ray costs >=8 reads.
        count = sum(4 for r in range(24,63,3) for side in range(-r,r,3)
                    if 32**2 < r*r+side*side <= 80**2)
        self.assertGreater(reads+8*count,9000)

    def test_both_modes(self):
        for hidden in (True, False):
            rows,page = evidence(hidden)
            self.assertEqual(lab.verify(rows,"E",page,hidden)["hidden"],hidden)
            with self.assertRaises(RuntimeError):
                lab.verify(rows,"E",page,not hidden)

    def test_reject_bad_survey(self):
        for key,bad in dict(origin=list(lab.BANK), mode="cool", scanned=False, reads=12001,
                            readDenied=True, horizonRange=51, horizonThin=0, horizonColumns=2000,
                            nearestTested=41., visibleSeeds=0, bank=list(lab.START), dryRoutes=0).items():
            rows,page = evidence()
            rows[1]["trace"][key]=bad
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                lab.verify(rows,"E",page,False)

    def test_reject_bad_trip(self):
        for key,bad in dict(ground=False, wet=True, pos=list(lab.START), hp=19, air=297,
                            broken=1, cursor=0, tick=700).items():
            rows,page = evidence()
            rows[-1][key]=bad
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                lab.verify(rows,"E",page,False)

    def test_reject_lost_history_or_terrain_edits(self):
        for kind in ("block_mined", "block_placed", "player_died", "campaign_started", "stopped"):
            rows,page = evidence()
            page["events"].append(dict(id=2,type=kind))
            page["cursor"]=2
            with self.assertRaises(RuntimeError):
                lab.verify(rows,"E",page,False)
        for key,bad in dict(truncated=True,epoch="other",cursor=3,events=[]).items():
            rows,page = evidence()
            page[key]=bad
            with self.assertRaises(RuntimeError):
                lab.verify(rows,"E",page,False)


if __name__=="__main__":
    unittest.main()
