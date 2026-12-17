"""Offline layout, trajectory and receipt tests. No game controls."""
from math import prod
import unittest
from unittest.mock import patch

import post_diamond_lab as lab
from deep_lake_lab_test import vein_trace


def evidence():
    tail, page = vein_trace()
    rows = []
    for d in range(lab.DEPTH+1):
        row = dict(tail[0], pos=list(lab.tread(d)), tick=10*d, legs=(d+3)//4,
                   strategy="deep_lake_probe" if d else None)
        rows.append(row)
        if d%4 == 0 and d < lab.DEPTH:
            rows.append(dict(row, tick=row["tick"]+3, legs=d//4+1, strategy="deep_lake_probe"))
    for i, r in enumerate(tail[6:],1):
        rows.append(dict(r, tick=rows[-1]["tick"]+8, legs=12, strategy=None,
                         pos=[lab.X+4+min(i,4),lab.BANK,lab.Z]))
    return rows, page


class TestDeepMine(unittest.TestCase):
    def test_enclosed_start_without_a_predug_descent(self):
        cells = {}
        for low, high, value in lab.layout():
            self.assertLessEqual(prod(b-a+1 for a,b in zip(low,high)),32768)
            for x in range(low[0],high[0]+1):
                for y in range(low[1],high[1]+1):
                    for z in range(low[2],high[2]+1):
                        cells[x,y,z] = value
        self.assertEqual(lab.TOP, -6)
        self.assertEqual(lab.tread(48), (lab.X+4,-54,lab.Z))
        self.assertEqual([cells[lab.MOUTH,lab.TOP+h,lab.Z] for h in (3,4)], ["deepslate"]*2)
        self.assertEqual({p for p,c in cells.items() if c == "lava"}, set(map(tuple,lab.VEIN)))
        self.assertNotIn("obsidian", cells.values())
        self.assertNotIn("obsidian",lab.KIT)
        self.assertEqual(lab.GOAL, dict(lab.deep.GOAL, seconds=660, fastStart=True))
        for d in range(-6,49):
            x,y,z = lab.tread(d)
            self.assertEqual(cells[x,y-1,z],"deepslate")
            self.assertEqual([cells[x,y+h,z] for h in range(3)], ["air" if d <= 0 else "deepslate"]*3)
            if d > 0:
                self.assertEqual(cells[x,y,z-1], "calcite")
                self.assertEqual(cells[x,y,z+1], "calcite")

    def test_every_return_step_requires_support_and_headroom(self):
        with patch.object(lab, "require_test") as verify:
            lab.check_stairs(True)
        self.assertEqual(verify.call_count, 55)
        for d, call in enumerate(verify.call_args_list, -6):
            x,y,z = lab.tread(d)
            self.assertIn(f"if block {x} {y-1} {z} minecraft:deepslate", call.args[0])
            for h in range(3):
                self.assertIn(f"if block {x} {y+h} {z} minecraft:air", call.args[0])

    def test_require_all_legs_and_pinned_drops(self):
        rows, page = evidence()
        proof = lab.verify(rows,"test",page)
        self.assertEqual(proof["legs"],12)
        self.assertEqual(proof["obsidian"],10)
        self.assertEqual(proof["descentTicks"],480)

    def test_reject_upward_or_unobserved_travel(self):
        for case in ("surface","shaft","upper_stair","side","missing","wet","jump","airborne","damage","late"):
            rows,page = evidence()
            if case == "surface":
                rows[1]["pos"] = list(lab.tread(-1))
            if case == "shaft":
                rows[2]["strategy"] = "shaft_up"
            if case == "upper_stair":
                rows[2]["strategy"] = "leave_stone_stair"
            if case == "side":
                rows[10]["pos"] = [lab.MOUTH+8,lab.TOP-8,lab.Z+1]
            if case == "missing":
                for row in rows:
                    if row["legs"] == 5:
                        row["strategy"] = None
            if case == "wet":
                rows[4]["wet"] = True
            if case == "jump":
                del rows[4:9]
            if case == "airborne":
                for row in rows:
                    if row["pos"] == list(lab.tread(8)):
                        row["ground"] = False
            if case == "damage":
                rows[18]["hp"] = 19
            if case == "late":
                rows[-1]["tick"] += 90
            with self.subTest(case=case), self.assertRaises(RuntimeError):
                lab.verify(rows,"test",page)

    def test_reject_incomplete_receipts(self):
        for case in ("forged","pin","gap","cut","wrong_world","truncated","missing_drop"):
            rows,page = evidence()
            if case == "forged":
                rows[0]["pool"] = ["obsidian"]*10
            if case == "pin":
                page["events"][0]["data"]["observedAt"] = lab.START
            if case == "gap":
                page["events"].pop()
            if case == "cut":
                page["events"][7]["type"] = "player_hurt"
            if case == "wrong_world":
                page["epoch"] = "other"
            if case == "truncated":
                page["truncated"] = True
            if case == "missing_drop":
                rows.pop()
            with self.subTest(case=case), self.assertRaises(RuntimeError):
                lab.verify(rows,"test",page)


if __name__ == "__main__":
    unittest.main()
