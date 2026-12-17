"""Offline regression tests for the supplied survival pocket replay."""
from collections import Counter
import itertools
import unittest
from unittest.mock import patch

import portal_pit_lab as pit


def proof():
    start = dict(tick=7, seconds=0, cursor=12, hp=20, food=15, screen="playing",
                 pos=list(pit.ORIGIN), escaped=False, dim=pit.stair.OVER, flint_and_steel=1, obsidian=10)
    open_air = dict(start, tick=47, seconds=2, cursor=13, pos=list(pit.at(0,0,3)), escaped=True)
    gate = dict(open_air, tick=507, seconds=25, cursor=14, obsidian=0)
    last = dict(gate, tick=611, seconds=30, cursor=15, dim=pit.stair.NETHER, pos=[20, 64, -2])
    cells = {pit.at(x, y, 4): "obsidian" for x in (-1,0,1,2)
             for y in ((-1,3) if x in (0,1) else (0,1,2))}
    cells.update({pit.at(x, y, 4): "nether_portal" for x in (0,1) for y in range(3)})
    lit = dict(pit.stair.gate(cells), tick=507, cursor=14, seconds=25)
    changes = [dict(event="dimension", tick=608, **{"from":pit.stair.OVER, "to":pit.stair.NETHER})]
    events = [dict(id=i, type="mission_started") for i in (13,14,15)]
    return [start, open_air, gate, last], lit, changes, events


class PortalPit(unittest.TestCase):
    def test_reconstruction_is_lossless_and_gravel_supported(self):
        expected, built = pit.fixture(), {}
        commands = list(pit.boxes(expected))
        self.assertLess(len(commands), 600)
        for a, b, block in commands:
            for point in itertools.product(*(range(i,j+1) for i,j in zip(a,b))):
                self.assertNotIn(point, built)
                if block in ("leaf_litter", "gravel"):
                    x,y,z = point
                    self.assertIn((x, y-1, z), built)
                built[point] = block
        self.assertEqual(expected, built)
        self.assertEqual(Counter(built.values()),
                         dict(stone=2784, dirt=696, grass_block=270, oak_leaves=133, gravel=96,
                              leaf_litter=87, birch_leaves=20, copper_ore=11, oak_log=11, coal_ore=8, birch_log=1))

    def test_pocket_and_open_stance_are_not_interchangeable(self):
        cells = pit.fixture()
        self.assertNotIn(pit.ORIGIN, cells)
        self.assertNotIn(pit.at(0,1,0), cells)
        self.assertEqual(cells[pit.at(0,2,0)], "dirt")
        for z in range(3):
            self.assertEqual(cells[pit.at(0,-1,z)], "gravel")
            self.assertFalse(pit.escaped(pit.at(0,0,z), cells))
        self.assertTrue(pit.escaped(pit.at(0,0,3), cells))
        cells[pit.at(0,2,3)] = "stone"
        self.assertFalse(pit.escaped(pit.at(0,0,3), cells))
        self.assertFalse(pit.escaped(pit.at(9,0,9), {}))

    def test_supplied_pick_wear_and_pack_pressure(self):
        with patch.object(pit.field, "cmd") as cmd, patch.object(pit.field, "give") as give, \
             patch.object(pit.field, "server_items") as receipt:
            pit.kit()
        self.assertEqual(len(pit.PICKS)+sum((n+63)//64 for n in pit.BAG.values()),30)
        self.assertEqual(len(pit.GEAR),5)
        self.assertEqual(sum(call.args[1] for call in give.call_args_list if call.args[0]=="cobblestone"),218)
        self.assertTrue(all(0 < call.args[1] <= 64 for call in give.call_args_list))
        receipt.assert_any_call("obsidian",10)
        receipt.assert_any_call("flint_and_steel",1)
        receipt.assert_any_call("diamond_pickaxe[minecraft:damage=83]",1,slots="hotbar.0")
        receipt.assert_any_call("stone_pickaxe[minecraft:damage=128]",1,slots="inventory.2")
        self.assertFalse(any("gamemode" in c.args[0] for c in cmd.call_args_list))

    def test_must_escape_light_and_cross_in_order(self):
        result = pit.verify(*proof())
        self.assertEqual(result["escapeSeconds"],2)
        self.assertEqual(result["entryTicks"],604)
        self.assertEqual(len(result["gate"]["frame"]),10)
        for case in ("start", "hunger", "extra", "unseen", "late", "missing", "wrong_tick", "never_lit",
                     "damage", "end", "menu", "death", "gap", "dimension", "duplicate", "early"):
            rows, lit, changes, events = proof()
            if case == "start":
                rows[0]["pos"] = list(pit.at(0,0,3))
            elif case == "hunger":
                rows[0]["food"] = 20
            elif case == "extra":
                rows[1]["obsidian"] = 11
            elif case == "unseen":
                rows[1]["escaped"] = False
            elif case == "late":
                rows[1]["tick"] = lit["tick"]
            elif case == "missing":
                lit["frame"].pop()
            elif case == "wrong_tick":
                lit["tick"] = 505
            elif case == "never_lit":
                lit = None
            elif case == "damage":
                rows[1]["hp"] = 18
            elif case == "end":
                rows[-1]["dim"] = pit.stair.OVER
            elif case == "menu":
                rows[-1]["screen"] = "loading"
            elif case == "death":
                events[0]["type"] = "player_died"
            elif case == "gap":
                events.pop()
            elif case == "dimension":
                changes.clear()
            elif case == "duplicate":
                changes.extend(changes)
            elif case == "early":
                changes[0]["tick"] = lit["tick"]
            with self.subTest(case=case), self.assertRaises(RuntimeError):
                pit.verify(rows, lit, changes, events)

    def test_full_trial_sends_no_commands_after_handoff(self):
        rows, lit, changes, events = proof()
        actions = []
        def native(tool, **kwargs):
            actions.append(tool)
            if tool == "agent.campaign_start":
                self.assertEqual(kwargs, pit.POLICY)
                return {"active": True}
            if tool == "agent.wait":
                return dict(epoch="qa", truncated=False, cursor=15, events=events)
            if tool == "agent.campaign_cancel":
                return {"active": False}
            self.fail(tool)
        def control(stream, *args):
            self.assertIn(stream, ("events","input-log"))
            return {"last":0}
        def audit(_cursors, seen):
            if actions[-1] == "agent.campaign_cancel":
                seen.extend(changes)
        gate = {tuple(p): name for k,name in (("frame","obsidian"),("portal","nether_portal")) for p in lit[k]}
        with patch.object(pit,"setup"), patch.object(pit,"emit"), patch.object(pit.time,"sleep"), \
             patch.object(pit.stair,"sample",side_effect=rows), patch.object(pit.stair,"audit",side_effect=audit), \
             patch.object(pit.field,"player",return_value={"food":15}), patch.object(pit.field,"cmd") as cmd, \
             patch.object(pit,"observe",side_effect=[pit.fixture(),gate]), \
             patch.object(pit.mq,"call",side_effect=native), patch.object(pit.mq,"ctl",side_effect=control):
            self.assertEqual(pit.trial(None,"qa")["entryTicks"],604)
            cmd.assert_not_called()
        self.assertEqual(actions, ["agent.campaign_start","agent.wait","agent.campaign_cancel"])

    def test_never_launch_against_an_unrelated_instance(self):
        with patch.object(pit.field, "INSTANCE", "unrelated"), patch.object(pit.lab, "launch") as launch:
            with self.assertRaises(RuntimeError):
                pit.run("unused")
            launch.assert_not_called()


if __name__ == "__main__":
    unittest.main()
