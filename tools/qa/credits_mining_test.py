"""Offline tests for exact sampled pick wear and mining approach evidence."""
import json
import unittest
from unittest.mock import patch

import credits


class MiningEvidence(unittest.TestCase):
    def setUp(self):
        self.state = dict(ticks=6771, selected=3, player=dict(position=[27.12, 46.5, 30.23]),
                          held=dict(item="minecraft:stone_pickaxe", durability_left=4, components="private"),
                          mining=dict(pos=[28,46,30], progress=.625, ticks=7),
                          looking_at=dict(kind="block", block=dict(pos=[28,47,30], block="minecraft:stone",
                                          face="west", loaded=True, distance=1.14, sign="private")))
        self.inventory = dict(selected=2, hotbar=[dict(slot=0, item=None),
                              dict(slot=1, item="minecraft:wooden_pickaxe", durability_left=18),
                              dict(slot=2, item="minecraft:stone_pickaxe", durability_left=3)],
                              main=[dict(slot=10, item="minecraft:stone_pickaxe", durability_left=131),
                                    dict(slot=12, item="minecraft:raw_iron")],
                              offhand=dict(slot=504, item="minecraft:iron_pickaxe", durability_left=0))
        self.nav = dict(task=dict(mine=["minecraft:iron_ore"], quantity=1, mined=0),
                        goal=dict(type="any", goals=[dict(type="block", pos=[30,45,29])]*4),
                        avoidedEdges=1, fruitlessReplans=2,
                        lastPlan=dict(start=[27,46,30], end=[30,45,29], moves=4, digCells=9,
                                      complete=True, expanded=27, reason="start", searchReason="goal",
                                      scaffoldPath=["private"]))
        self.campaign = dict(phase="gathering", mission=dict(next=dict(kind="gather", observedAt=[30,45,28])))

    def sample(self):
        with patch.object(credits, "control") as control, patch.object(credits, "native") as native, \
                patch.object(credits, "call") as call:
            data = credits.mining_telemetry(self.state, self.inventory, self.nav, self.campaign)
            for reader in (control, native, call):
                reader.assert_not_called()
        self.assertNotIn("private", json.dumps(data, allow_nan=False))
        return data

    def test_state_and_inventory_samples_have_independent_wear_and_selection(self):
        row = self.sample()
        self.assertEqual(row["inventorySelected"], 1)
        self.assertEqual([(p["slot"], p["left"]) for p in row["pickWear"]],
                         [(1,18),(2,3),(10,131),(40,0)])
        a = row["miningApproach"]
        self.assertEqual((a["tick"], a["selected"], a["heldLeft"]), (6771,2,4))
        self.assertEqual(a["position"], [27.12,46.5,30.23])

    def test_separate_pin_aim_active_dig_and_stance(self):
        a = self.sample()["miningApproach"]
        self.assertEqual(a["pin"], [30,45,28])
        self.assertEqual(a["block"]["pos"], [28,47,30])
        self.assertEqual(a["digging"], self.state["mining"])
        self.assertEqual(a["goal"], dict(type="any", candidates=4))
        self.assertEqual(a["lastPlan"]["end"], [30,45,29])
        self.assertEqual((a["lastPlan"]["digCells"], a["avoidedEdges"], a["fruitlessReplans"]), (9,1,2))

    def test_pickup_keeps_last_failed_plan_without_inventing_a_pin(self):
        self.campaign = dict(phase="checking_pickup", lastResult=dict(next=dict(observedAt=[1,2,3])))
        self.nav = dict(task="goto", goal=dict(type="block", pos=[31,45,28]),
                        lastPlan=dict(complete=False, searchReason="no_path", end=None))
        self.state.update(looking_at=dict(self.state["looking_at"], kind="entity"), mining=None)
        a = self.sample()["miningApproach"]
        self.assertNotIn("block", a)
        self.assertIsNone(a["pin"])
        self.assertIsNone(a["digging"])
        self.assertEqual(a["goal"]["pos"], [31,45,28])
        self.assertEqual(a["lastPlan"], self.nav["lastPlan"])

    def test_unobserved_wear_not_rated_and_no_stale_mission_details(self):
        self.campaign = dict(phase="smelting", lastResult=dict(strategy="stone_stair"))
        self.nav = dict(task=None)
        self.state = dict(player={}, screen="container")
        self.inventory = dict(hotbar=[dict(slot=0, item="minecraft:golden_pickaxe")])
        row = self.sample()
        self.assertIsNone(row["inventorySelected"])
        self.assertEqual(row["pickWear"], [dict(slot=0, item="golden_pickaxe", left=None)])
        self.assertNotIn("miningApproach", row)
        self.campaign["phase"] = "exploring"
        self.assertIsNone(self.sample()["miningApproach"]["heldLeft"])

    def test_absent_or_invalid_data_cannot_claim_a_tool_or_known_wear(self):
        self.state.update(held=None, selected=0, looking_at=None)
        self.inventory = dict(selected=True, main=[dict(slot=26, item="iron_pickaxe", durability_left=-1)])
        data = self.sample()
        self.assertIsNone(data["inventorySelected"])
        self.assertIsNone(data["pickWear"][0]["left"])
        self.assertIsNone(data["miningApproach"]["held"])
        self.assertIsNone(data["miningApproach"]["selected"])


if __name__ == "__main__":
    unittest.main()
