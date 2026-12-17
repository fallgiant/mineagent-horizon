"""Offline evidence checks for the disposable deep ration handoff."""
import copy
import unittest
from unittest.mock import patch

import deep_meal_lab as m


def example():
    craft = dict(tool=m.field.CRAFT, portalMeal=True, deepMealBoards=True,
                 arguments=dict(item="minecraft:oak_planks", count=4))
    smelt = dict(tool=m.field.SMELT, portalMeal=True,
                 arguments=dict(input="minecraft:beef", output="minecraft:cooked_beef",
                                count=1, privateFurnace=True, cleanupAfter=True, fuel="minecraft:oak_planks"))
    made = dict(phase="completed", cleanupComplete=True,
                completed=[dict(item="minecraft:oak_planks", requestedGain=4, verifiedGain=4)])
    cooked = dict(input="minecraft:beef", output="minecraft:cooked_beef", requestedOutput=1,
                  collectedOutput=1, phase="cleaned", ownedStations=[], placedByHelper=True)
    events = [dict(type=t, id=i, data=copy.deepcopy(data)) for i, (t, data) in enumerate([
        ("campaign_started", {}), ("mission_step_started", craft), ("crafting_completed", made),
        ("mission_step_verified", craft), ("mission_step_started", smelt),
        ("furnace_completed", cooked), ("mission_step_verified", smelt)], 51)]
    rows = [dict(tick=100, pos=m.tread(0), ground=True, food=20, legs=0, strategy=None,
                 wet=False, cursor=50, items={k: m.KIT.get(k, 0) for k in m.LEFT})]
    for d in range(5):
        rows.append(dict(tick=120+d*20, pos=m.tread(d), ground=True, food=20, legs=1,
                         strategy="deep_lake_probe", wet=False, cursor=57, items=m.LEFT.copy()))
    return rows, "epoch", dict(events=events, cursor=57, epoch="epoch", truncated=False)


class TestDeepMeal(unittest.TestCase):
    def test_receipts(self):
        self.assertEqual(m.verify(*example()), dict(boardReceipt=53, mealReceipt=56,
                         probeTick=120, descentTicks=80, landing=m.tread(4)))

    def test_kit_and_terrain(self):
        self.assertEqual(len(m.KIT), 29)
        self.assertEqual(sum((v+63)//64 for v in m.BAG.values())+len(m.PICKS), 28)
        self.assertEqual(m.START[1], -5)
        self.assertEqual(set(m.PICKS), {0, 2, 8, 9, 24})
        self.assertNotIn("stick", m.KIT)
        self.assertNotIn("cooked_beef", m.KIT)
        self.assertEqual(m.GOAL["goal"], "credits")
        self.assertFalse({"lookFor", "destination", "target", "position", "prepareDeepMeal"} & m.GOAL.keys())

        def block(p):
            return next(k for a, b, k in reversed(list(m.layout()))
                        if all(lo <= c <= hi for lo, c, hi in zip(a, p, b)))

        for d in range(-5, 5):
            x, y, z = m.tread(d)
            self.assertEqual(block((x, y-1, z)), "deepslate")
            for h in range(3):
                self.assertEqual(block((x, y+h, z)), "air" if d <= 0 else "deepslate")
        x, y, z = m.START
        self.assertEqual(block((x, y, z+1)), "air")
        self.assertEqual(block((x, y-1, z+1)), "calcite")
        for h in (3, 4):
            self.assertEqual(block((x, y+h, z)), "deepslate")

    def test_rejects_false_positives(self):
        for mutation in (
            lambda r, p: p.update(epoch="changed"),
            lambda r, p: p.update(truncated=True),
            lambda r, p: p["events"].pop(3),
            lambda r, p: p["events"][2]["data"]["completed"][0].update(verifiedGain=3),
            lambda r, p: p["events"][5]["data"].update(ownedStations=["furnace"]),
            lambda r, p: p["events"][5]["data"].update(collectedOutput=2),
            lambda r, p: p["events"][4]["data"]["arguments"].update(fuel="minecraft:stick"),
            lambda r, p: r[1].update(cursor=56),
            lambda r, p: r[1].update(strategy="shaft_up"),
            lambda r, p: r[1].update(pos=m.tread(-1)),
            lambda r, p: r[2].update(wet=True),
            lambda r, p: r[2].update(tick=240),
            lambda r, p: r[-1]["items"].update(oak_planks=4),
            lambda r, p: r[-1]["items"].update(beef=1),
            lambda r, p: r[-1]["items"].update(furnace=0),
            lambda r, p: r[-1].update(ground=False),
            lambda r, p: r.pop(),
        ):
            rows, epoch, page = example()
            mutation(rows, page)
            with self.subTest(line=mutation.__code__.co_firstlineno), self.assertRaises(RuntimeError):
                m.verify(rows, epoch, page)

    def test_pickup_jump_requires_station_receipt_then_prompt_return(self):
        rows, epoch, page = example()
        row = dict(rows[0], pos=[m.START[0], m.START[1]+1, m.Z], ground=False,
                   tick=105, cursor=55, items=dict(m.LEFT, furnace=0))
        rows.insert(1, row)
        with self.assertRaises(RuntimeError):
            m.verify(rows, epoch, page)
        page["events"][5]["data"]["position"] = ", ".join(map(str, m.tread(-1)))
        rows.insert(2, dict(rows[2], tick=113, pos=m.tread(-1)))
        self.assertEqual(m.verify(rows, epoch, page)["landing"], m.tread(4))
        rows.insert(3, dict(rows[2], tick=137))
        for r in rows[4:]:
            r["tick"] += 20
        with self.assertRaises(RuntimeError):
            m.verify(rows, epoch, page)

    def test_idle_does_not_score(self):
        rows, epoch, page = example()
        with self.assertRaises(RuntimeError):
            m.verify(rows[:1], epoch, page)

    def test_one_campaign_no_steering(self):
        rows, epoch, page = example()
        calls = []

        def call(method, **args):
            calls.append((method, args))
            return page if method == "agent.wait" else dict(active=method == "agent.campaign_start")

        with patch.object(m, "setup"), patch.object(m, "sample", side_effect=rows), \
                patch.object(m.mq, "call", side_effect=call), patch.object(m.mq, "ctl", return_value={"last": 0}), \
                patch.object(m, "audit") as audit, patch.object(m.field_lab, "session"), \
                patch.object(m, "stairs") as stairs, patch.object(m.field, "server_items") as items, \
                patch.object(m, "require_test") as score, patch.object(m, "emit"), patch.object(m.time, "sleep"):
            m.trial(None, epoch, lambda: False)
        self.assertEqual(calls, [("agent.campaign_start", m.GOAL), ("agent.campaign_cancel", {}),
                                 ("agent.wait", dict(after=50, all=True, limit=128))])
        audit.assert_called_once()
        stairs.assert_called_once_with(True)
        self.assertEqual(dict(c.args for c in items.call_args_list), m.LEFT)
        score.assert_any_call("if score @s dm_cut matches 12")
        score.assert_any_call("if score @s dm_hurt matches 0")


if __name__ == "__main__":
    unittest.main()
