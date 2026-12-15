"""Negative-Y FleetLab evidence checks. No game or control connection."""
import unittest
from unittest.mock import patch
import deep_lake_lab as d


def evidence():
    rows = []
    for t, step in enumerate([0,0,1,2,3,4,4,4,4,4]):
        rows.append(dict(tick=t*6, pos=[d.X+step,d.TOP-step,d.Z], hp=20, ground=True,
                         wet=False, air=300, lava=False, fire=False, count=int(t==9),
                         source="lava" if t<6 else "obsidian" if t<8 else "air",
                         cursor=10+int(t>=7)+int(t>=8),
                         strategy="deep_lake_probe" if 1<=t<=5 else None, legs=int(t>0)))
    page = dict(epoch="test", cursor=12, truncated=False, events=[
        dict(id=11,type="mission_step_started",data=dict(tool="baritone.mine", observedAt=d.SOURCE)),
        dict(id=12,type="block_mined",data=dict(pos=d.SOURCE))])
    return rows, page


class DeepLake(unittest.TestCase):
    def test_real_negative_coordinates_and_ordered_receipts(self):
        rows, page = evidence()
        self.assertEqual(d.BANK,-54)
        self.assertEqual(len(set(d.CUTS)),12)
        self.assertNotIn("obsidian",d.KIT)
        self.assertNotIn("target",d.GOAL)
        proof = d.verify(rows,"test",page)
        self.assertEqual(proof["obsidian"],1)
        self.assertEqual(proof["landingTick"],30)
        self.assertEqual(proof["cooledTick"],36)

    def test_missing_unsafe_and_discontinuous_samples(self):
        for index, key, value in [(0,"count",1),(0,"source","obsidian"),(2,"hp",19.5),
                                  (3,"wet",True),(3,"lava",True),(4,"fire",True),
                                  (4,"air",298),(4,"tick",99),(5,"ground",False),
                                  (3,"ground",False),(3,"cursor",3),(5,"legs",0),
                                  (7,"count",1),(9,"count",0),(9,"source","obsidian"),
                                  (9,"ground",False),(9,"wet",True)]:
            with self.subTest(index=index, key=key):
                rows, page = evidence()
                rows[index][key] = value
                with self.assertRaises(RuntimeError):
                    d.verify(rows,"test",page)

    def test_no_substitute_for_probe_cooling_or_native_break(self):
        for case in ["probe","conversion","wrong_pin","wrong_break","lost","empty","epoch","truncated"]:
            with self.subTest(case=case):
                rows, page = evidence()
                if case == "probe":
                    for row in rows:
                        row["strategy"]="change_bearing"
                if case == "conversion":
                    for row in rows[6:]:
                        row["source"]="air"
                if case == "wrong_pin":
                    page["events"][0]["data"]["observedAt"] = d.START
                if case == "wrong_break":
                    page["events"][1]["data"]["pos"] = d.START
                if case == "lost":
                    page["events"].pop()
                if case == "empty":
                    page["events"][1]["type"]="item_picked_up"
                if case == "epoch":
                    page["epoch"]="new"
                if case == "truncated":
                    page["truncated"]=True
                with self.assertRaises(RuntimeError):
                    d.verify(rows,"test",page)

    def test_campaign_must_stop_before_server_queries(self):
        rows,page = evidence()
        calls = []
        def native(tool,**args):
            calls.append(tool)
            return {"agent.campaign_start":{"active":True}, "agent.campaign_cancel":{"active":False},
                    "agent.wait":page}[tool]
        with patch.object(d,"setup"), patch.object(d,"sample",side_effect=rows), \
             patch.object(d,"playing_tick"), patch.object(d.field_lab,"session"), \
             patch.object(d.mq,"ctl",return_value={"last":0}), patch.object(d.mq,"call",side_effect=native), \
             patch.object(d,"emit"), patch.object(d.time,"sleep"), patch.object(d,"audit",side_effect=lambda _:calls.append("audit")), \
             patch.object(d,"require_test",side_effect=lambda text:calls.append(text)), \
             patch.object(d.field,"server_items",side_effect=lambda *_:calls.append("items")), \
             patch.object(d.field,"expect",side_effect=lambda *_:calls.append("expect")):
            self.assertEqual(d.trial(None,"test",lambda:False)["obsidian"],1)
        self.assertLess(calls.index("agent.campaign_cancel"),calls.index("items"))
        self.assertEqual(calls[calls.index("agent.campaign_cancel")+1],"audit")
        self.assertEqual(calls.count("expect"),18)
        for stat in ["if score @s deep_hurt matches 0", "if score @s deep_mined matches 1"]:
            self.assertLess(calls.index("agent.campaign_cancel"),calls.index(stat))


if __name__ == "__main__":
    unittest.main()
