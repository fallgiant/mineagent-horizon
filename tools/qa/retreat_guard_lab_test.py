"""Offline counterexamples for the ranged retreat replay."""
import unittest
from unittest.mock import patch

import retreat_guard_lab as lab


def trace():
    x, y, z = lab.ORIGIN
    rows = []
    for t in range(0, 181, 3):
        away = min(25, t*.2)
        rows.append(dict(tick=t, pos=[x-away,y+int(away>=11),z+min(2, t/25)],
                         yaw=-90, shooter=5, enemy=[x+8,y,z], hp=20,
                         using=6<=t<=33, blocking=12<=t<=33))
    return rows


class RetreatTest(unittest.TestCase):
    def test_confirmed_block_and_clean_miss_are_distinct(self):
        for blocked, arrow in [(True, False), (False, True)]:
            result = lab.verify(trace(), blocked, arrow)
            self.assertEqual(result["serverBlock"], blocked)
            self.assertEqual(result["serverArrow"], arrow)
            self.assertEqual(result["firstGuardTicks"], 12)
        with self.assertRaises(RuntimeError):
            lab.verify(trace(), False, False)

    def test_no_credit_for_warmup_backwards_or_stationary_shield(self):
        for case in ["warmup", "away", "stationary", "delayed"]:
            rows = trace()
            for r in rows:
                if case == "warmup":
                    r["blocking"] = False
                if case == "away":
                    r["yaw"] = 90
                if case == "stationary" and r["blocking"]:
                    r["pos"][0] = lab.ORIGIN[0]-4
                if case == "delayed":
                    r["using"] = r["blocking"] = r["tick"] > 50
            with self.subTest(case=case), self.assertRaises(RuntimeError):
                lab.verify(rows, True, True)

    def test_no_credit_for_uncertain_health_or_displacement(self):
        for case in ["gap", "teleport", "hit", "different", "flat", "short"]:
            rows = trace()
            if case == "gap":
                del rows[4:8]
            if case == "teleport":
                rows[5]["pos"][0] -= 6
            if case == "hit":
                rows[6]["hp"] = 17
            if case == "different":
                rows[7]["shooter"] = 6
            if case == "flat":
                for r in rows:
                    r["pos"][1] = lab.Y
            if case == "short":
                rows = rows[:27]
            with self.subTest(case=case), self.assertRaises(RuntimeError):
                lab.verify(rows, True, True)

    def test_angle_wrap_and_moving_target(self):
        r = trace()[0]
        r["yaw"] = 270
        self.assertAlmostEqual(lab.facing(r), 0)
        r["enemy"][0] -= 8
        r["enemy"][2] += 8
        self.assertAlmostEqual(lab.facing(r), 90)

    def test_observe_excludes_extra_hostile_or_missing_shield(self):
        mob = dict(id=5, type="minecraft:skeleton", health=20, hostile=True, usingItem=True, pos=[0,1,2])
        state = dict(inWorld=True, dead=False, creative=False, inWater=False, dimension="minecraft:overworld",
                     player="CourseQA2", inventory=[dict(slot=40,item="minecraft:shield"),
                     dict(slot=38,item="minecraft:iron_chestplate")], entities=[mob],
                     tick=8, position=[0,1,4], health=20, yaw=180, usingItem=True, blocking=True)
        with patch.object(lab.mq, "call", return_value=state):
            self.assertEqual(lab.observe()["shooter"], 5)
            state["entities"].append(dict(mob, id=6))
            with self.assertRaises(RuntimeError):
                lab.observe()
            state["entities"].pop()
            state["inventory"].pop(0)
            with self.assertRaises(RuntimeError):
                lab.observe()


if __name__ == "__main__":
    unittest.main()
