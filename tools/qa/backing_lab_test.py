"""Offline evidence and high-TPS handoff checks for the supplied lava bank."""
import os
import unittest
from unittest.mock import call, patch

import backing_lab as b


def trace():
    start = dict(tick=4, cursor=3, pos=b.START, hp=20, air=300, ground=True, wet=False, lava=False,
                 fire=False, count=0, anchor="stone", source="lava", support="lava[level=0]")
    placed = dict(start, tick=12, cursor=4, support="cobblestone")
    cooled = dict(placed, tick=25, cursor=5, source="obsidian")
    rows = [start, placed, cooled, dict(cooled, tick=47, cursor=6, source="air"),
            dict(cooled, tick=52, cursor=6, source="air", count=1, pos=b.SOURCE)]
    events = [dict(id=4, type="campaign_started"),
              dict(id=5, type="mission_step_started", data=dict(tool="baritone.mine",
                   observedAt=b.SOURCE, verify=[dict(kind="inventory", item="minecraft:obsidian", count=1)])),
              dict(id=6, type="block_mined", data=dict(pos=b.SOURCE))]
    return rows, dict(epoch="test", cursor=6, events=events, truncated=False)


class Backing(unittest.TestCase):
    def test_two_deep_replacement_then_dry_pickup(self):
        rows, page = trace()
        proof = b.verify(rows, "test", page)
        self.assertEqual((proof["supportTick"], proof["cooledTick"], proof["cut"]), (12,25,6))
        self.assertNotIn("obsidian", b.KIT)
        self.assertNotIn("observedAt", b.GOAL)
        self.assertEqual(b.GOAL["goal"], "portal")
        # At high TPS the first supported observation may already be solid above.
        del rows[1]
        self.assertEqual(b.verify(rows, "test", page)["supportTick"], 25)

    def test_reject_unsupported_loss_of_anchor_lava_contact_or_no_cooling(self):
        for i, key, value in [(0,"support","stone"), (0,"source","lava[level=1]"), (0,"count",1),
                              (1,"support","stone"), (1,"source","air"), (1,"pos",b.SOURCE),
                              (1,"fire",True), (1,"hp",19), (1,"lava",True), (1,"air",299),
                              (2,"anchor","air"), (2,"support","lava"), (2,"source","air"),
                              (2,"tick",48), (3,"support","air"), (3,"count",2), (4,"count",0),
                              (4,"ground",False), (4,"wet",True), (4,"source","obsidian")]:
            with self.subTest(i=i, key=key, value=value), self.assertRaises(RuntimeError):
                rows, page = trace()
                rows[i][key] = value
                b.verify(rows, "test", page)

    def test_reject_missing_mine_or_swapped_pin(self):
        for fault in ("pin", "cut", "truncated", "epoch", "gap"):
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                rows, page = trace()
                if fault == "pin":
                    page["events"][1]["data"]["observedAt"] = b.SUPPORT
                elif fault == "cut":
                    page["events"][2]["data"]["pos"] = b.ANCHOR
                elif fault == "gap":
                    page["events"].pop(1)
                else:
                    page[fault] = True
                b.verify(rows, "test", page)

    def test_server_requires_pickup_placement_bucket_and_cargo(self):
        with patch.object(b.field, "expect") as blocks, patch.object(b, "require_test") as score, \
                patch.object(b.field, "server_items") as items:
            b.server_check(False)
            b.server_check(True)
            blocks.assert_has_calls([call(b.ANCHOR,"stone"), call(b.SUPPORT,"lava[level=0]"),
                                     call(b.SOURCE,"lava[level=0]"), call(b.ANCHOR,"stone"),
                                     call(b.SUPPORT,"cobblestone"), call(b.SOURCE,"air")])
            items.assert_any_call("water_bucket", 1)
            items.assert_any_call("cobblestone", 31)
            items.assert_any_call("obsidian", 1)
            for stat in ("placed", "mined", "pickup"):
                score.assert_any_call(f"if score @s bank_{stat} matches 1")
            score.assert_any_call("if score @s bank_hurt matches 0")

    @patch.dict(os.environ, {"MINEAGENT_QA_TPS": "100"})
    def test_accelerate_before_audit_then_single_campaign(self):
        rows, page = trace()
        order = []
        state = dict(integrated=True, inWorld=True, frozen=False, confirmedFrozen=False,
                     awaitingConfirmation=False, rate=100, confirmedRate=100,
                     botClockScale=5, clientTickMillis=10)
        replies = iter([state, {"sent":["/tick rate 100"]}, state, {"active":True}, {"active":False}, page])

        def native(name, **args):
            order.append(name)
            return next(replies)

        with patch.object(b, "setup"), patch.object(b, "sample", side_effect=rows), \
                patch.object(b, "playing_tick"), patch.object(b.field_lab, "session"), \
                patch.object(b, "emit"), patch.object(b.time, "sleep") as sleep, patch.object(b, "audit") as audit, \
                patch.object(b.mq, "ctl", side_effect=lambda k: order.append(k) or {"last":0}), \
                patch.object(b.mq, "call", side_effect=native) as bridge, patch.object(b, "server_check") as server:
            proof = b.trial(None, "test", lambda: False)
            self.assertEqual(proof["speed"], dict(rate=100, multiplier=5))
            self.assertEqual(order, ["mineagent.game_speed"]*3 + ["input-log","events",
                                     "agent.campaign_start","agent.campaign_cancel","agent.wait"])
            bridge.assert_any_call("agent.campaign_start", **b.GOAL)
            sleep.assert_called_with(.005)
            audit.assert_called_once_with({"input-log":0, "events":0})
            server.assert_called_once_with(True)


if __name__ == "__main__":
    unittest.main()
