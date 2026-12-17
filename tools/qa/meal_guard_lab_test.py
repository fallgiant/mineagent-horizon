"""Offline evidence and session checks. Never opens a game."""
import unittest
from unittest.mock import patch

import meal_guard_lab as lab


def trace():
    x, y, z = lab.ORIGIN
    rows = []
    for tick in range(0, 97, 2):
        bite = 4 <= tick < 16 or 60 <= tick < 92
        guard = 24 <= tick < 44
        away = max(0, min(tick-16, 42))*.24
        rows.append(dict(tick=tick, pos=[x-away,y,z], hp=20, yaw=-90, cursor=int(tick/12),
                         food=15 if tick < 92 else 20, meat=4 if tick < 92 else 3,
                         using=bite or guard, blocking=guard, slot=int(bite),
                         enemy=[x+10,y,z] if tick >= 10 else None,
                         shooter=7 if tick >= 10 else None, enemyHP=20 if tick >= 12 else None,
                         draw=14 <= tick < 34))
    history = [
        ("campaign_started", {}), ("mission_started", {}),
        ("job_started", dict(id="bite", tool="player.eat")),
        ("mission_step_started", dict(kind="eat")),
        ("job_completed", dict(id="bite", result=dict(ate=True, food=20))),
        ("ate", dict(food=20)), ("mission_step_verified", dict(kind="eat")),
        ("mission_ended", dict(complete=True)), ("campaign_ended", dict(complete=True)),
    ]
    page = dict(epoch="qa", cursor=len(history), truncated=False,
                events=[dict(type=t, data=d, id=i+1) for i, (t,d) in enumerate(history)])
    return rows, page


class MealGuard(unittest.TestCase):
    def test_one_real_interruption_and_one_finish(self):
        rows, page = trace()
        result = lab.verify(rows, page, "qa", True)
        self.assertEqual((result["releaseTick"], result["guardTick"], result["resumeTick"]),
                         (16, 24, 60))
        with self.assertRaisesRegex(RuntimeError, "shield absorption"):
            lab.verify(rows, page, "qa", False)

    def test_spawn_metadata_gap_must_resolve_on_the_original_skeleton(self):
        rows, page = trace()
        self.assertEqual(lab.verify(rows, page, "qa", True)["healthDelayTicks"], 2)
        for case in ("changed", "never", "late", "missing_again", "hurt"):
            rows, page = trace()
            for r in rows:
                tick = r["tick"]
                if case == "changed" and tick >= 12:
                    r["shooter"] = 8
                if case == "never" or case == "late" and tick < 20 or case == "missing_again" and tick == 14:
                    r["enemyHP"] = None
                if case == "hurt" and tick == 16:
                    r["enemyHP"] = 19
            with self.subTest(case=case), self.assertRaises(RuntimeError):
                lab.verify(rows, page, "qa", True)

    def test_no_credit_for_selected_food_without_actual_use_or_no_late_bite(self):
        for case in ("selected", "warmup", "no_draw", "wrong_way", "no_release",
                     "damaged", "early", "unseparated", "no_resume", "extra", "no_guard_use"):
            rows, page = trace()
            for r in rows:
                if case == "selected" and r["tick"] < 16:
                    r["using"] = False
                if case == "warmup":
                    r["blocking"] = False
                if case == "no_draw":
                    r["draw"] = False
                if case == "wrong_way":
                    r["yaw"] = 90
                if case == "no_release" and 16 <= r["tick"] < 24:
                    r["slot"] = 1
                if case == "damaged" and r["tick"] == 18:
                    r["hp"] = 17
                if case == "early" and r["tick"] >= 36:
                    r["meat"] = 3
                if case == "unseparated":
                    r["pos"] = list(lab.ORIGIN)
                if case == "no_resume" and r["tick"] > 44:
                    r["using"] = False
                if case == "extra" and r["tick"] == 30:
                    r["shooter"] = 8
                if case == "no_guard_use" and r["blocking"]:
                    r["using"] = False
            with self.subTest(case=case), self.assertRaises(RuntimeError):
                lab.verify(rows, page, "qa", True)

    def test_missing_or_different_job_fails(self):
        for case in ("truncated", "gap", "epoch", "failed", "restart", "receipt", "food"):
            rows, page = trace()
            if case == "truncated":
                page["truncated"] = True
            if case == "gap":
                del rows[15:22]
            if case == "epoch":
                page["epoch"] = "other"
            if case == "failed":
                page["events"][8]["data"]["complete"] = False
            if case == "restart":
                page["events"][4]["data"]["id"] = "again"
            if case == "receipt":
                page["events"][4]["data"]["result"]["ate"] = False
            if case == "food":
                rows[-1]["food"] = 15
            with self.subTest(case=case), self.assertRaises(RuntimeError):
                lab.verify(rows, page, "qa", True)

    def test_wrong_player_or_inventory_is_rejected(self):
        state = dict(inWorld=True, instance=lab.field_lab.NAME, player="CourseQA2",
                     dimension="minecraft:overworld", dead=False, creative=False, inWater=False,
                     screen=None, inventory=[dict(slot=i, item="minecraft:"+v, count=n)
                       for i,v,n in [(0,"stone_pickaxe",1),(1,lab.FOOD,4),
                                     (38,"iron_chestplate",1),(40,"shield",1)]],
                     entities=[], tick=1, position=lab.ORIGIN, health=20, yaw=0, food=15,
                     usingItem=True, blocking=False, selected=1, cursor=10)
        with patch.object(lab.mq, "call", return_value=state):
            self.assertTrue(lab.eating(lab.observe()))
            state["entities"] = [dict(id=41, type="minecraft:skeleton", player=False, hostile=True,
                                      health=None, usingItem=None, pos=[-20.5,124,.5])]
            row = lab.observe()
            self.assertEqual(row["shooter"], 41)
            self.assertIsNone(row["enemyHP"])
            state["player"] = "unexpected"
            with self.assertRaises(RuntimeError):
                lab.observe()
            state["player"] = "CourseQA2"
            state["inventory"].pop()
            with self.assertRaises(RuntimeError):
                lab.observe()


if __name__ == "__main__":
    unittest.main()
