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


def vein_trace():
    rows, page = evidence()
    rows = rows[:6]
    for r in rows:
        r["pool"] = ["lava"]*10
    page["events"] = []
    cells = ["lava"]*10
    for n,pos in enumerate(d.VEIN,1):
        count = [dict(kind="inventory",item="minecraft:obsidian",count=n)]
        page["events"].extend([
            dict(id=9+n*2,type="mission_step_started",
                 data=dict(tool="baritone.mine",observedAt=pos,verify=count)),
            dict(id=10+n*2,type="block_mined",data=dict(pos=pos))])
        if n in (1,6):
            cells[n-1:n+4] = ["obsidian"]*5
        for opened in (False,True):
            if opened:
                cells[n-1] = "air"
            rows.append(dict(rows[-1],tick=rows[-1]["tick"]+8,
                             pool=cells.copy(),source=cells[d.VEIN.index(d.SOURCE)],
                             cursor=9+n*2+int(opened),count=n-1+int(opened)))
    page["cursor"] = rows[-1]["cursor"]
    return rows,page


class DeepLake(unittest.TestCase):
    def test_vein_tracks_each_source_through_two_pours_and_ten_replans(self):
        rows,page = vein_trace()
        result = d.verify(rows,"test",page,vein=True)
        self.assertEqual(result["obsidian"],10)
        self.assertEqual(len(result["receipts"]),10)
        self.assertEqual(len({r["cooled"] for r in result["receipts"]}),2)
        self.assertEqual([r["position"] for r in result["receipts"]],list(map(tuple,d.VEIN)))
        with self.assertRaises(RuntimeError):
            d.verify(rows,"test",page)

    def test_vein_rejects_premature_missing_and_duplicate_receipts(self):
        for case in ["converted","lost","substitute","reused","skipped","wrong_count",
                     "damage","premature","no_pool","replan"]:
            with self.subTest(case=case):
                rows,page = vein_trace()
                events = page["events"]
                if case == "converted":
                    rows[0]["pool"][-1]="obsidian"
                if case == "lost":
                    rows[-1]["count"]=9
                if case == "substitute":
                    events[-1]["data"]["pos"]=d.START
                if case == "reused":
                    events[-1]["data"]["pos"]=events[-2]["data"]["observedAt"]=d.VEIN[0]
                if case == "skipped":
                    rows[6]["pool"][0]="lava"
                if case == "wrong_count":
                    events[8]["data"]["verify"][0]["count"]=2
                if case == "damage":
                    rows[20]["hp"]=19
                if case == "premature":
                    rows[-2]["count"]=10
                if case == "no_pool":
                    rows[12]["pool"].pop()
                if case == "replan":
                    events[-2]["type"]="mission_step_verified"
                with self.assertRaises(RuntimeError):
                    d.verify(rows,"test",page,vein=True)

    def test_vein_requires_server_counts_and_sufficient_budget(self):
        rows,page = vein_trace()
        captures = []
        def call(tool,**kwargs):
            if tool == "agent.campaign_start":
                self.assertEqual(kwargs,dict(d.GOAL,seconds=420))
                self.assertNotIn("target",kwargs)
                return dict(active=True)
            if tool == "agent.campaign_cancel":
                return dict(active=False)
            self.assertEqual(tool,"agent.wait")
            return page
        with patch.object(d,"setup"),patch.object(d,"sample",side_effect=rows), \
             patch.object(d,"playing_tick"),patch.object(d.field_lab,"session"), \
             patch.object(d.mq,"ctl",return_value={"last":0}),patch.object(d.mq,"call",side_effect=call), \
             patch.object(d,"emit"), patch.object(d.time,"sleep"), patch.object(d,"audit"), \
             patch.object(d,"require_test",side_effect=captures.append), \
             patch.object(d.field,"server_items",side_effect=lambda *args:captures.append(args)), \
             patch.object(d.field,"expect",side_effect=lambda *args:captures.append(args)):
            proof = d.trial(None,"test",lambda:False,True,lens=True)
            self.assertEqual(proof["serverMined"],10)
            self.assertEqual(proof["dirtMined"],2)
        self.assertIn("if score @s deep_soil matches 2",captures)
        for x,y,z in d.LENS:
            self.assertIn((x,y,z), d.CUTS)
            self.assertIn(((x,y,z),"air"), captures)
            for side in (-1,1):
                self.assertIn(((x,y,z+side),"dirt"), captures)
        self.assertIn("if score @s deep_mined matches 10",captures)
        self.assertIn(("obsidian",10),captures)
        for p in d.VEIN:
            self.assertIn((tuple(p),"air"),captures)
        self.assertEqual(d.GOAL["seconds"],120)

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
