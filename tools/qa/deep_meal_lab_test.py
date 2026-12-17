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
        rows[2].update(legs=0, strategy=None)
        rows.insert(3, dict(rows[2], tick=137))
        for r in rows[4:]:
            r["tick"] += 20
        with self.assertRaises(RuntimeError):
            m.verify(rows, epoch, page)

    def test_turn_during_descent_requires_original_support_and_real_cuts(self):
        route = [m.tread(-1), [-77,-5,1], [-77,-6,2], [-77,-7,3], [-76,-8,3], [-75,-9,3]]
        rows = [dict(pos=p, legs=1, ground=True) for p in route]
        before = {(x,y+h,z): "deepslate" for x,y,z in route
                  for h in range(-1,3) if h < 0 or (x,y,z) != tuple(route[0])}
        with patch.object(m.field,"expect"), patch.object(m,"require_test") as score:
            self.assertEqual(m.verify_terrain(rows, before)["route"], route)
            score.assert_called_once_with("if score @s dm_cut matches 15..18")
            with self.assertRaises(RuntimeError):
                m.verify_terrain(rows, {p:v for p,v in before.items() if p[2] != 2})
            with self.assertRaises(RuntimeError):
                m.verify_terrain(rows, {(x,y-1,z):"deepslate" for x,y,z in route})

    def test_idle_does_not_score(self):
        rows, epoch, page = example()
        with self.assertRaises(RuntimeError):
            m.verify(rows[:1], epoch, page)

    def test_one_campaign_no_steering(self):
        rows, epoch, page = example()
        calls = []
        blocks = [[x, y+h, z, "minecraft:deepslate"] for x,y,z in m.descent(rows)
                  for h in range(-1, 3) if h < 0 or y < m.START[1]]

        def call(method, **args):
            calls.append((method, args))
            return page if method == "agent.wait" else dict(active=method == "agent.campaign_start")

        with patch.object(m, "setup"), patch.object(m, "sample", side_effect=rows), \
                patch.object(m.mq, "call", side_effect=call), patch.object(m.mq, "ctl", return_value={"last": 0, "blocks": blocks}), \
                patch.object(m, "audit") as audit, patch.object(m.field_lab, "session"), \
                patch.object(m.field, "expect") as terrain, patch.object(m.field, "server_items") as items, \
                patch.object(m, "require_test") as score, patch.object(m, "emit"), patch.object(m.time, "sleep"):
            m.trial(None, epoch, lambda: False)
        self.assertEqual(calls, [("agent.campaign_start", m.GOAL), ("agent.campaign_cancel", {}),
                                 ("agent.wait", dict(after=50, all=True, limit=128))])
        audit.assert_called_once()
        self.assertEqual(terrain.call_count, 20)
        self.assertEqual(dict(c.args for c in items.call_args_list), m.LEFT)
        score.assert_any_call("if score @s dm_cut matches 12..15")
        score.assert_any_call("if score @s dm_hurt matches 0")


def surface_example():
    _, epoch, page = example()
    events = page["events"]
    events[4]["data"]["arguments"]["fuel"] = "minecraft:coal"
    events[6]["data"]["arguments"]["fuel"] = "minecraft:coal"
    del events[1:4]
    for i, event in enumerate(events, 51):
        event["id"] = i
    page["cursor"] = 54
    initial = {k: m.SURFACE_KIT.get(k,0) for k in m.SURFACE_LEFT}
    x, y, z = m.SURFACE_START
    rows = [dict(tick=100, pos=[x,y,z], ground=True, food=20, legs=0, strategy=None,
                 wet=False, cursor=50, misses=0, items=initial)]
    for i in range(12):
        rows.append(dict(rows[-1], tick=101+i*20, pos=[x+12*i,y,z], strategy="survey_bank",
                         cursor=51, misses=i+1))
        rows.append(dict(rows[-1], tick=111+i*20, pos=[x+12*i+6,y,z]))
    for d in range(5):
        rows.append(dict(rows[-1], tick=341+d*20, pos=[x+144+d,y-d,z], legs=1,
                         strategy="deep_lake_probe", cursor=54, destination=[x+148,y-4,z],
                         items=m.SURFACE_LEFT.copy()))
    return rows, epoch, page


class TestLateBank(unittest.TestCase):
    def test_funded_probe(self):
        self.assertEqual(sum((v+63)//64 for v in m.SURFACE_BAG.values())+len(m.SURFACE_PICKS), 31)
        self.assertFalse({"prepareSurfaceProbe", "lakeSearchLegs", "lookFor"} & m.SURFACE_GOAL.keys())
        proof = m.verify_surface(*surface_example())
        self.assertEqual(proof["reservedCoal"], 7)
        self.assertEqual(proof["misses"], 12)
        self.assertEqual(proof["landing"][1], 60)

    def test_rejects_unearned_or_unfunded_probe(self):
        for mutation in (
            lambda r,p: r[23].update(cursor=52),
            lambda r,p: r[23].update(pos=r[21]["pos"]),
            lambda r,p: r[1].update(misses=0),
            lambda r,p: r[25].update(cursor=53),
            lambda r,p: r[-1]["items"].update(coal=6),
            lambda r,p: r[-1]["items"].update(raw_iron=0),
            lambda r,p: r[-1]["items"].update(oak_log=0),
            lambda r,p: r[-1]["items"].update(oak_planks=1),
            lambda r,p: r[-1].update(ground=False),
            lambda r,p: p["events"][2]["data"].update(collectedOutput=2),
            lambda r,p: p.update(truncated=True),
        ):
            rows, epoch, page = surface_example()
            mutation(rows,page)
            with self.subTest(line=mutation.__code__.co_firstlineno), self.assertRaises(RuntimeError):
                m.verify_surface(rows,epoch,page)


if __name__ == "__main__":
    unittest.main()
