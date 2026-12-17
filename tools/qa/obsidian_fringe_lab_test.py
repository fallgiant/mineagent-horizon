"""Offline evidence checks for the supplied deep-bank pickup."""
import unittest
from unittest.mock import call, patch
import obsidian_fringe_lab as d


def trace():
    first = dict(tick=10, cursor=3, pos=d.START, ground=True, count=0, hp=20, air=300,
                 wet=False, lava=False, fire=False, mask="obsidian", hazard="lava[level=0]",
                 target="obsidian", base="stone")
    rows = [first, dict(first, tick=29, cursor=5, pos=[d.X+6,d.BANK,d.Z]),
            dict(first, tick=54, cursor=6, pos=[d.X+12,d.BANK,d.Z], target="air"),
            dict(first, tick=60, cursor=6, pos=d.TARGET, target="air", count=1)]
    events = [dict(type="campaign_started", id=4),
              dict(type="mission_step_started", id=5, data=dict(tool="baritone.mine",
                   observedAt=d.TARGET, verify=[dict(kind="inventory", item="minecraft:obsidian", count=1)])),
              dict(type="block_mined", id=6, data=dict(pos=d.TARGET))]
    return rows, dict(epoch="e", events=events, cursor=6, truncated=False)


class Fringe(unittest.TestCase):
    def test_unassisted_first_pickup(self):
        rows, page = trace()
        self.assertEqual(d.verify(rows, "e", page)["cut"], 6)
        self.assertEqual(d.TARGET[0]-d.START[0], 13)
        self.assertNotIn("obsidian", d.KIT)

    def test_reject_changed_world_or_unsafe_sample(self):
        for i, key, value in [(0,"count",1), (0,"target","air"), (1,"mask","air"),
                              (1,"hazard","lava[level=1]"), (2,"hazard",None), (2,"base","lava"),
                              (1,"wet",True), (1,"lava",True), (1,"hp",19), (1,"count",1),
                              (1,"tick",45), (3,"ground",False), (3,"pos",d.START),
                              (3,"count",0), (3,"target","obsidian")]:
            with self.subTest(i=i, key=key, value=value), self.assertRaises(RuntimeError):
                rows, page = trace()
                rows[i][key] = value
                d.verify(rows, "e", page)

    def test_reject_bad_receipts(self):
        for fault in ("epoch", "truncated", "gap", "pin", "substitution", "goal", "death", "extra"):
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                rows, page = trace()
                events = page["events"]
                if fault in ("epoch", "truncated"):
                    page[fault] = True
                elif fault == "gap":
                    events.pop(1)
                elif fault == "pin":
                    events[1]["data"]["observedAt"] = d.MASK
                elif fault == "substitution":
                    events[2]["data"]["pos"] = d.MASK
                elif fault == "goal":
                    events[1]["data"]["verify"][0]["count"] = 2
                else:
                    page["cursor"] += 1
                    events.append(dict(id=7, type="player_died" if fault=="death" else "block_mined"))
                d.verify(rows, "e", page)

    def test_server_proof_and_single_unsteered_campaign(self):
        rows, page = trace()
        with patch.object(d, "setup"), patch.object(d, "sample", side_effect=rows), \
             patch.object(d, "playing_tick"), patch.object(d.field_lab, "session"), \
             patch.object(d, "emit"), patch.object(d.time, "sleep"), patch.object(d, "audit"), \
             patch.object(d.mq, "ctl", return_value={"last":0}), \
             patch.object(d.mq, "call", side_effect=[{"active":True},{"active":False},page]) as bridge, \
             patch.object(d.field, "expect") as blocks, patch.object(d, "require_test") as score, \
             patch.object(d.field, "server_items") as items:
            result = d.trial(None, "e", lambda: False)
            self.assertEqual(result["serverMined"], 1)
            self.assertEqual(bridge.call_args_list, [call("agent.campaign_start", **d.GOAL),
                             call("agent.campaign_cancel"), call("agent.wait", after=3, all=True, limit=128)])
            blocks.assert_has_calls([call(d.MASK,"obsidian"), call(d.LAVA,"lava[level=0]"),
                                     call(d.TARGET,"air"), call(d.BASE,"stone")])
            score.assert_has_calls([call("if score @s fringe_hurt matches 0"),
                                    call("if score @s fringe_mined matches 1")])
            items.assert_any_call("obsidian", 1)


if __name__ == "__main__":
    unittest.main()
