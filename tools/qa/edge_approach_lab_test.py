"""Offline approach trace tests. No game controls."""
import ast
from copy import deepcopy
from inspect import getsource
from math import prod
import unittest

import edge_approach_lab as qa
from edge_cast_lab_test import evidence


def trace(case):
    _, stages, changes, events = evidence()
    first, live, lit, last = stages
    distance, height = qa.CASES[case]
    first.update(items=qa.KIT.copy(), pos=list(qa.start(case)))
    if case == "mixed":
        for stage in (first, live, lit):
            stage["lava"] = sorted(set(stage["lava"]) & qa.pool(case))
        first["plants"] = list(qa.PLANTS.values())
        live["plants"] = lit["plants"] = ["air", "air", "fern", "short_grass"]
        live["plan"]["trim"] = [dict(zip(("x","y","z"), qa.at(*p)), expected=name)
                                for p, name in qa.WORK.items()]
    rows = [first]
    for z in range(-distance, -2, 2):
        if case != "gully":
            y = int(z <= -15) + int(z <= -10)
            x = 1
        else:
            y = int(z <= -36) + int(z <= -26) + int(z <= -17)
            x = 4 if -34 <= z <= -28 else 1
        row = deepcopy(first)
        row.update(phase="exploring", strategy="approach_bank", tick=20 + 10*(z+distance),
                   seconds=.5 + (z+distance)/2, pos=list(qa.at(x,y,z)),
                   destination=qa.at(1, 0, -12 if z < -12 and case == "gully" else -2))
        rows.append(row)
    for stage in [live, lit, last]:
        stage["items"].pop("dirt", None)
        stage["items"].pop("iron_shovel", None)
        stage["items"]["cobblestone"] = 13
        stage["tick"] += 10*distance
        stage["seconds"] += distance/2
        if stage["phase"] == "speedcasting":
            stage["plan"]["plug"] = "cobblestone"
        rows.append(stage)
    if case == "mixed":
        dry = deepcopy(rows[-4])
        dry.update(tick=live["tick"]-12, seconds=live["seconds"]-.6, pos=list(qa.at(1,0,-2)),
                   phase="speedcasting", plan=live["plan"].copy(), strategy=None)
        cleared = deepcopy(dry)
        cleared.update(tick=dry["tick"]+6, seconds=dry["seconds"]+.3, plants=live["plants"].copy())
        rows[-3:-3] = [dry, cleared]
    changes[0]["tick"] += 10*distance
    return rows, changes, events


class Approach(unittest.TestCase):
    def test_all_cases_have_graded_terrain_and_exact_stock(self):
        self.assertEqual(qa.KIT["cobblestone"], 14)
        self.assertFalse(set(qa.KIT).intersection({"dirt", "iron_shovel"}))
        for case in qa.CASES:
            cells = {}
            for a, b, material in qa.layout(case):
                self.assertLessEqual(prod(hi-lo+1 for lo, hi in zip(a,b)), 32768)
                if material == "glass hollow":
                    continue
                for x in range(a[0], b[0]+1):
                    for y in range(a[1], b[1]+1):
                        for z in range(a[2], b[2]+1):
                            cells[qa.at(x,y,z)] = material
            qa.validate_start(case, cells)
            if case == "mixed":
                self.assertEqual(len(qa.pool(case)), 21)
                self.assertEqual(qa.scene(case, cells)["plants"], list(qa.PLANTS.values()))
                for p, _ in qa.mixed_blocks():
                    broken = cells.copy()
                    broken[qa.at(*p)] = "air"
                    with self.assertRaises(RuntimeError):
                        qa.validate_start(case, broken)
            x, y, z = qa.start(case)
            self.assertEqual(cells[x, y-1, z], "dirt")
            self.assertNotIn((x,y,z), cells)
            proof = qa.verify(case, *trace(case))
            self.assertEqual(len(proof["portal"]), 6)
            self.assertGreater(proof["entrySeconds"], proof["ignitionSeconds"])
            self.assertGreater(proof["sampledTravel"], qa.CASES[case][0]-3)

    def test_mixed_requires_planned_selective_trim_while_dry(self):
        proof = qa.verify("mixed", *trace("mixed"))
        self.assertLess(proof["trimSeconds"], proof["firstWaterSeconds"])
        self.assertEqual(len(proof["trimmed"]), 2)
        for fault in ("target", "species", "partial", "early", "collateral", "washed", "rectangle"):
            rows, changes, events = trace("mixed")
            if fault == "target":
                rows[-5]["plan"]["trim"][1]["x"] += 1
            elif fault == "species":
                rows[-5]["plan"]["trim"][0]["expected"] = "fern"
            elif fault == "partial":
                rows[-4]["plants"][1] = "fern"
            elif fault == "early":
                rows[2]["plants"][0] = "air"
            elif fault == "collateral":
                rows[-4]["plants"][2] = "air"
            elif fault == "washed":
                rows[-4]["water"] = [qa.at(1,0,-1)]
            else:
                rows[0]["lava"] = sorted(qa.edge.pool(0))
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                qa.verify("mixed", rows, changes, events)

    def test_dry_plug_can_coincide_with_clearance_sample(self):
        rows, changes, events = trace("mixed")
        plug = qa.at(1, -1, 0)
        rows[-4]["lava"].remove(plug)
        rows[-4]["scaffold"] = [plug]
        qa.verify("mixed", rows, changes, events)
        rows[-4]["scaffold"] = []
        with self.assertRaises(RuntimeError):
            qa.verify("mixed", rows, changes, events)

    def test_no_prepositioning_or_teleported_success(self):
        for case in qa.CASES:
            rows, changes, events = trace(case)
            with self.assertRaises(RuntimeError):
                qa.verify(case, rows[:2] + rows[-3:], changes, events)
            rows[0]["pos"] = list(qa.at(1,0,-2))
            with self.assertRaises(RuntimeError):
                qa.verify(case, rows, changes, events)

    def test_gully_scout_must_hand_off_to_bank(self):
        rows, changes, events = trace("gully")
        for row in rows[1:-3]:
            if row["pos"][2] < qa.at(1,0,-28)[2]:
                row.update(strategy="surface_forage", destination=qa.at(-2,2,-29))
            else:
                row["destination"] = qa.at(1,0,-2)
        qa.verify("gully", rows, changes, events)
        for i, key, value in [(4,"strategy",None), (5,"strategy","other"), (9,"destination",None),
                              (-5,"strategy","surface_forage")]:
            bad = deepcopy(rows)
            bad[i][key] = value
            with self.subTest(i=i), self.assertRaises(RuntimeError):
                qa.verify("gully", bad, changes, events)

    def test_require_bank_strategy_and_real_detour(self):
        for fault in ("strategy", "straight", "one_leg", "precast"):
            rows, changes, events = trace("gully")
            for row in rows[1:-3]:
                if fault == "strategy":
                    row["strategy"] = "survey_bank"
                elif fault == "straight":
                    row["pos"][0] = qa.at(1,0,0)[0]
                elif fault == "one_leg":
                    row["destination"] = qa.at(1,0,-2)
                else:
                    row["scaffold"] = [qa.at(0,0,0)]
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                qa.verify("gully", rows, changes, events)

    def test_no_conventional_portal_or_missing_transit(self):
        for fault in ("shovel", "dirt", "mining", "gap", "water", "bucket", "cast", "dim", "hurt"):
            rows, changes, events = trace("ridge")
            if fault == "shovel":
                rows[2]["items"]["stone_shovel"] = 1
            elif fault == "dirt":
                rows[-3]["plan"]["plug"] = "dirt"
            elif fault == "mining":
                events[0].update(type="mission_step_started", data={"tool":"baritone.mine"})
            elif fault == "gap":
                events.pop()
            elif fault == "water":
                rows[-3]["water"] = []
            elif fault == "bucket":
                rows[-1]["items"].pop("bucket")
            elif fault == "cast":
                rows[-3]["plan"]["compactEdge"] = False
            elif fault == "dim":
                changes.clear()
            else:
                rows[5]["hp"] = 19
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                qa.verify("ridge", rows, changes, events)

    def test_goal_only_start_and_read_only_sampling(self):
        self.assertEqual(qa.POLICY, qa.stair.POLICY | {"seconds":240, "speedcast":True})
        calls = [node for node in ast.walk(ast.parse(getsource(qa.trial))) if isinstance(node, ast.Call)]
        self.assertFalse(any(ast.unparse(n.func) in ("field.cmd", "field.tp", "field.supply") for n in calls))
        self.assertEqual({n.args[0].value for n in calls if ast.unparse(n.func) == "mq.call"},
                         {"agent.campaign_start", "agent.wait", "agent.campaign_status",
                          "agent.campaign_cancel", "baritone.get_status"})


if __name__ == "__main__":
    unittest.main()
