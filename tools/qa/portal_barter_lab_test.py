import unittest

import portal_barter_lab as lab


def trace(case="west", eye=False):
    d, target = lab.CASES[case]
    rows = []

    def add(z, tick, x=0, dim=lab.NETHER, merchant=None, completed=False, **inv):
        rows.append(dict(dim=dim, pos=[x+.5,112,z+.5], tick=tick, seconds=tick/20,
                         inv=inv, merchant=merchant, hp=20, dead=False, completed=completed))

    add(4,1,dim=lab.OVER)
    add(0,12,dim=lab.OVER)
    add(0,35,dim=lab.OVER)
    add(0,90)
    add(10,112,gold_nugget=11)
    for z, tick in [(10,123),(19,143),(24,157),(31,175),(39,196)]:
        add(z,tick,x=d*3,gold_nugget=2,gold_ingot=1,blaze_powder=1)
    if target:
        for tick in range(214,335,20):
            add(43,tick,x=d*3,gold_nugget=2,blaze_powder=1,merchant=2.)
        if eye:
            add(43,340,x=d*3,gold_nugget=2,ender_eye=1,ender_pearl=2,completed=True)
        else:
            add(43,340,x=d*3,gold_nugget=2,blaze_powder=1,leather=3)
    return rows


class Verification(unittest.TestCase):
    def test_mirrored_rolls(self):
        for case in ("west", "east"):
            for eye in (False, True):
                result = lab.verify(case, trace(case, eye), [301])
                self.assertEqual(result["eye"], eye)
                self.assertEqual(result["nuggets"], 11)
                self.assertEqual(result["pickups"], {"ender_pearl":3} if eye else {"leather":3})

    def test_no_merchant(self):
        control = trace("empty")
        self.assertEqual(lab.verify("empty",control,[1])["outcome"], "no_trader")
        control[-1]["inv"].pop("gold_ingot")
        with self.assertRaises(RuntimeError):
            lab.verify("empty", control, [1])

    def test_no_claim_for_staged_arrival(self):
        for events in ([], [1,2]):
            with self.assertRaises(RuntimeError):
                lab.verify("west",trace(),events)
        rows = trace()
        with self.assertRaises(RuntimeError):
            lab.verify("west", rows[3:], [1])

    def test_rejects_unverified_resources_and_interventions(self):
        for idx, change in [(0, dict(inv={"gold_ingot":1})), (4, dict(inv={"gold_nugget":7})),
                            (7, dict(pos=[0.5,112,24.5])), (10, dict(merchant=6)),
                            (12, dict(hp=17)), (13, dict(dead=True)), (-1, dict(completed=True)),
                            (-1, dict(inv={"gold_nugget":2,"blaze_powder":1}))]:
            rows = trace()
            rows[idx].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify("west",rows,[1])

    def test_pickup_during_crafting_consumes_exactly_nine(self):
        rows = trace()
        rows[4]["inv"]["gold_nugget"] = 9
        for row in rows[5:]:
            row["inv"]["gold_nugget"] = 5
        result = lab.verify("west", rows, [1])
        self.assertEqual(result["nuggets"], 14)
        self.assertEqual(result["peakCarried"], 9)
        rows[4]["inv"]["gold_nugget"] = 15
        with self.assertRaises(RuntimeError):
            lab.verify("west", rows, [1])

    def test_exact_ore_cuts(self):
        cells = {(x,y,z):"nether_gold_ore" for x, lo, hi in ((4,5,17),(-4,6,16))
                 for y in (112,113) for z in range(lo,hi)}
        self.assertFalse(lab.audit_vein("west",cells))
        del cells[(4,112,14)]
        self.assertEqual(lab.audit_vein("west",cells), [(4,112,14)])
        cells[(4,112,14)] = "netherrack"
        with self.assertRaises(RuntimeError):
            lab.audit_vein("west",cells)

    def test_policy_has_no_routing_hints(self):
        self.assertEqual([step["goal"] for step in lab.STAGES], ["portal","eyes"])
        self.assertTrue(all(set(step) <= {"goal","count","freshWorld","allowBreak","allowPlace"}
                            for step in lab.STAGES))
        self.assertFalse(any(s.startswith(("gold_ingot","gold_nugget","ender_")) for s in lab.GEAR.values()))
        self.assertNotEqual(lab.terrain("west"),lab.terrain("east"))


if __name__ == "__main__":
    unittest.main()
