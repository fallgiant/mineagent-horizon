import unittest

from canopy_gate_lab import CUTS, NETHER, OVER, inspect, terrain, verify


class GateTest(unittest.TestCase):
    def setUp(self):
        self.cells = {}
        for line in terrain():
            *box, name = line.split()
            x, y, z, u, v, t = map(int, box)
            for i in range(x,u+1):
                for j in range(y,v+1):
                    for k in range(z,t+1):
                        self.assertNotIn((i,j,k), self.cells)
                        self.cells[i,j,k] = name.split("[")[0]
        self.rows = [
            dict(dim=dim, pos=pos, hp=20, cuts=cuts, ground=ground, tick=t, seconds=t/20)
            for t,(dim,pos,cuts,ground) in enumerate([
                (OVER, [0,112,3], [], True),
                (NETHER, [0,112,0], [], True),
                (NETHER, [-1,113,1], sorted(CUTS-{(-1,113,4)}), False),
                (NETHER, [-2,112,2], sorted(CUTS-{(-1,113,4)}), True),
                (NETHER, [-1,111,5], sorted(CUTS), True),
            ])
        ]

    def test_crop(self):
        self.assertTrue(all(self.cells[p] == "nether_wart_block" for p in CUTS))
        self.assertEqual(self.cells[-1,112,1], "nether_wart_block")
        self.assertNotIn((-1,111,1), self.cells)
        self.assertEqual(self.cells[-2,111,2], "nether_wart_block")
        self.assertEqual(self.cells[-1,110,5], "crimson_nylium")

    def test_edits(self):
        after = {p:v for p,v in self.cells.items() if p not in CUTS}
        self.assertEqual(inspect(self.cells,after), sorted(CUTS))
        after.pop((-1,112,1))
        with self.assertRaises(RuntimeError):
            inspect(self.cells, after)

    def test_cross_and_step(self):
        self.assertEqual(verify(self.rows)["landing"], 3)
        for index in [2,3,4]:
            with self.assertRaises(RuntimeError):
                verify(self.rows[:index]+self.rows[index+1:])

    def test_charged_requires_observed_release(self):
        rows=[self.rows[1], dict(self.rows[0],tick=0)] + [dict(row, tick=row["tick"]+15) for row in self.rows[1:]]
        self.assertTrue(verify(rows,True))
        rows[1]["pos"]=[.5,112,.5]
        with self.assertRaises(RuntimeError):
            verify(rows,True)

    def test_reject_damage_or_return(self):
        for key, value in [("hp",19), ("dim",OVER), ("ground",False), ("pos",[-.5,112,5.33])]:
            with self.assertRaises(RuntimeError):
                verify(self.rows[:-1]+[dict(self.rows[-1], **{key:value})])


if __name__=="__main__":
    unittest.main()
