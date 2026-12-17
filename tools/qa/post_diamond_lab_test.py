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


def transition(ascend=False):
    pickup = evidence()[0][-1]
    rows = []
    tick = pickup["tick"]
    path = [lab.tread(d) for d in range(lab.DEPTH, -1, -4)] if ascend else [lab.tread(lab.DEPTH)]
    for p in path:
        tick += 16
        rows.append(dict(tick=tick, pos=list(p), hp=20, cursor=pickup["cursor"],
                         dim=lab.stair.OVER, screen="playing", obsidian=10, flint_and_steel=1))
    x,y,z = path[-1]
    cells = {(x+i,y+h,z+2): "nether_portal" if i in (0,1) and h in range(3) else "obsidian"
             for i in range(-1,3) for h in range(-1,4) if h in range(3) or i in (0,1)}
    rows.append(dict(rows[-1], tick=tick+20, obsidian=0, gate=lab.stair.gate(cells),
                     cursor=pickup["cursor"]+1))
    for dt in (30, 60, 90):
        rows.append(dict(rows[-1], tick=tick+dt, pos=[x,y,z+2], gate=None))
    rows.append(dict(rows[-1], tick=tick+120, pos=[-4,68,1], dim=lab.stair.NETHER))
    changes = [dict(event="dimension", tick=tick+105, to=lab.stair.NETHER, **{"from":lab.stair.OVER})]
    events = [dict(id=pickup["cursor"]+1, type="mission_step_verified")]
    return pickup, rows, changes, events


class TestDeepMine(unittest.TestCase):
    def test_shelf_has_ten_coolable_sources_and_one_protected_trap(self):
        cells = {}
        for low, high, value in lab.layout(shelf=True):
            for x in range(max(lab.X+5,low[0]),high[0]+1):
                for y in range(low[1],high[1]+1):
                    for z in range(low[2],high[2]+1):
                        cells[x,y,z] = value
        self.assertEqual({p for p,b in cells.items() if b == "lava"},
                         set(map(tuple,lab.VEIN)) | {lab.TRAP})
        self.assertEqual({p for p,b in cells.items() if b == "obsidian"}, {lab.LID})
        for x,y,z in lab.VEIN:
            self.assertEqual([cells[x,y+h,z] for h in range(-1,5)],
                             ["stone","lava","air","air","calcite","calcite"])
            del cells[x,y,z]
        self.assertLess(lab.LID[0], min(x for x,y,z in lab.VEIN))
        for fault in ["none","roof","base","shore","flow","lid","unmined","water","bucket","duplicate"]:
            blocks = cells.copy()
            if fault == "roof":
                del blocks[min(lab.ROOF)]
            if fault == "base":
                blocks[lab.X+8,lab.BANK-2,lab.Z] = "water"
            if fault == "shore":
                del blocks[lab.X+5,lab.BANK-1,lab.Z]
            if fault == "flow":
                blocks[lab.TRAP] = "lava[level=1]"
            if fault == "lid":
                del blocks[lab.LID]
            if fault in ("unmined","water"):
                blocks[tuple(lab.VEIN[3])] = "obsidian" if fault == "unmined" else "water"
            rows = [[*p,"minecraft:"+b] for p,b in blocks.items() if b != "air"]
            if fault == "duplicate":
                rows.append(rows[0])
            with self.subTest(fault=fault), patch.object(lab.mq,"ctl",return_value={"blocks":rows}), \
                 patch.object(lab.field,"counts",return_value={"diamond_pickaxe":1,"water_bucket":int(fault!="bucket")}), \
                 patch.object(lab,"emit"):
                if fault == "none":
                    lab.shelf_audit("pickup")
                else:
                    with self.assertRaises(RuntimeError):
                        lab.shelf_audit("pickup")

    def test_only_the_preexisting_lava_lid_is_omitted_from_gate_count(self):
        gate = transition()[1][-5]["gate"]
        scene = {tuple(p):"obsidian" for p in gate["frame"]}
        scene.update({tuple(p):"nether_portal" for p in gate["portal"]})
        scene.update({lab.LID:"obsidian", lab.TRAP:"lava[level=0]"})
        def observe():
            blocks = [[*p,"minecraft:"+value] for p,value in scene.items()]
            with patch.object(lab.mq,"ctl",return_value={"blocks":blocks}):
                return lab.observe_gate(lab.tread(lab.DEPTH), shelf=True)
        self.assertEqual(observe(),gate)
        scene[lab.X+8,lab.BANK-1,lab.Z] = "obsidian"
        self.assertIsNone(observe())
        del scene[lab.X+8,lab.BANK-1,lab.Z]
        del scene[tuple(gate["frame"][0])]
        self.assertIsNone(observe())
        del scene[lab.LID]
        with self.assertRaises(RuntimeError):
            observe()

    def test_shelf_continues_with_same_campaign_and_audits_after_cancellation(self):
        descent, page = evidence()
        pickup, rows, changes, events = transition()
        gate = rows[-5].pop("gate")
        calls, inspections = [], []

        def call(tool, **args):
            calls.append(tool)
            if tool == "agent.campaign_start":
                self.assertEqual(args,dict(lab.GOAL,seconds=960))
                return {"active":True}
            if tool == "agent.wait":
                if args["after"] == descent[0]["cursor"]:
                    return page
                self.assertEqual(args["after"],pickup["cursor"])
                return dict(epoch="test", truncated=False, events=events, cursor=events[-1]["id"])
            self.assertEqual(tool, "agent.campaign_cancel")
            return {"active":False}

        def inspect(phase):
            self.assertNotIn("agent.campaign_cancel",calls)
            inspections.append(phase)

        def score(*args):
            self.assertEqual(calls[-1],"agent.campaign_cancel")

        def audit(cursors, recorded):
            if not recorded:
                recorded.extend(changes)

        with patch.object(lab,"setup"), patch.object(lab.deep,"sample",side_effect=descent), \
             patch.object(lab.mq,"ctl",return_value={"last":0}), patch.object(lab.mq,"call",side_effect=call), \
             patch.object(lab.stair,"sample",side_effect=rows+[rows[-1]]), patch.object(lab.stair,"audit",side_effect=audit), \
             patch.object(lab,"shelf_audit",side_effect=inspect), patch.object(lab,"observe_gate",return_value=gate), \
             patch.object(lab,"audit"), patch.object(lab,"emit"), patch.object(lab.time,"sleep"), \
             patch.object(lab,"require_test",side_effect=score) as scores, patch.object(lab.field,"server_items",side_effect=score):
            proof=lab.trial(None,"test",lambda:False,shelf=True)
        self.assertEqual(calls,["agent.campaign_start","agent.wait","agent.wait","agent.campaign_cancel"])
        self.assertEqual(inspections,["start","cooling","pickup","ignition"])
        self.assertEqual((proof["shelf"],proof["serverMined"],proof["serverDamageTenths"]),(True,10,0))
        self.assertIn("if score @s pd_roof matches 0 if score @s pd_floor matches 0",
                      [c.args[0] for c in scores.call_args_list])

    def test_transit_allows_mine_side_build_or_actual_return(self):
        for ascend in (False, True):
            proof = lab.verify_transit(*transition(ascend))
            self.assertEqual(proof["highestReturnY"], lab.TOP if ascend else lab.BANK)
            self.assertLess(proof["entryTick"], proof["transition"]["tick"])
            self.assertEqual(len(proof["gate"]["frame"]), 10)

    def test_reject_unaudited_or_pretend_transit(self):
        for fault in ("hp","events","gain","port","never_entered","jump","arrival","early","death","extra"):
            pickup, rows, changes, events = transition(True)
            if fault == "hp":
                rows[2]["hp"] = 19
            elif fault == "events":
                events.clear()
            elif fault == "gain":
                rows[1]["obsidian"] = 9
            elif fault == "port":
                rows[-5]["gate"]["frame"].pop()
            elif fault == "never_entered":
                for r in rows[-4:-1]:
                    r["pos"] = rows[-5]["pos"]
            elif fault == "jump":
                del rows[3:10]
            elif fault == "arrival":
                rows[-1]["dim"] = lab.stair.OVER
            elif fault == "early":
                changes[0]["tick"] = rows[-5]["tick"]
            elif fault == "death":
                events[0]["type"] = "player_died"
            elif fault == "extra":
                changes.extend(changes)
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                lab.verify_transit(pickup, rows, changes, events)

    def test_follow_only_checks_server_after_cancellation(self):
        pickup, rows, changes, events = transition()
        gate = rows[-5].pop("gate")
        calls = []

        def call(tool, **args):
            calls.append(tool)
            if tool == "agent.wait":
                return dict(epoch="test", truncated=False, events=events, cursor=events[-1]["id"])
            self.assertEqual(tool, "agent.campaign_cancel")
            return dict(active=False)

        def score(predicate):
            self.assertEqual(calls[-1], "agent.campaign_cancel")

        def audit(cursors, recorded):
            if calls and not recorded:
                recorded.extend(changes)

        with patch.object(lab.stair, "sample", side_effect=rows+[rows[-1]]), \
             patch.object(lab.stair, "audit", side_effect=audit), \
             patch.object(lab.mq, "call", side_effect=call), \
             patch.object(lab, "observe_gate", return_value=gate), \
             patch.object(lab, "require_test", side_effect=score) as scores, \
             patch.object(lab.field, "server_items") as items, \
             patch.object(lab, "emit"), patch.object(lab.time,"sleep"):
            proof = lab.follow(None, "test", lambda:False, {}, pickup, float("inf"))
        self.assertEqual(calls, ["agent.wait","agent.campaign_cancel"])
        self.assertEqual(scores.call_count, 3)
        items.assert_called_once_with("obsidian",0)
        self.assertEqual(proof["arrival"], rows[-1]["pos"])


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
