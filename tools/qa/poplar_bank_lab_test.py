"""Offline reconstruction and proof tests for the S19 poplar survey."""
from collections import Counter
import math
import unittest
from unittest.mock import patch

import poplar_bank_lab as qa


def trace(dx=-1, dz=0):
    rows = [dict(tick=10+5*d, pos=[qa.START[0]+dx*d, qa.START[1], qa.START[2]+dz*d],
                 hp=qa.HP, food=17, air=300, wet=False, ground=True, kit=dict(qa.ESSENTIAL),
                 strategy="survey_bank" if d else None, cursor=13 if d else 10,
                 target=["obsidian","lava"] if d else None) for d in range(12)]
    return rows, dict(epoch="test", cursor=13, truncated=False, events=[
        dict(id=11,type="campaign_started",data=dict(current=dict(qa.GOAL))),
        dict(id=12,type="mission_started",data=dict(goal="dragon")),
        dict(id=13,type="mission_ended",data=dict(goal="dragon",next=dict(
            kind="scout",lookFor=["obsidian","lava"],nearbyMatches=0)))])


class Poplar(unittest.TestCase):
    def test_crop_rebuilt_with_supports_and_leaf_states(self):
        cells = qa.fixture()
        rebuilt = {}
        for a,b,block in qa.layout(cells):
            name = block.removesuffix("[persistent=true]")
            if "_leaves" in block:
                self.assertTrue(block.endswith("[persistent=true]"))
            for y in range(a[1],b[1]+1):
                for x in range(a[0],b[0]+1):
                    for z in range(a[2],b[2]+1):
                        self.assertNotIn((x,y,z), rebuilt)
                        if name.startswith(("leaf_litter","short_grass","red_shrub")) and y>qa.ORIGIN[1]-6:
                            self.assertIn((x,y-1,z),rebuilt)
                        if name.startswith("shelf_mushroom"):
                            self.assertTrue(rebuilt[x+1,y,z].startswith("poplar_log"))
                        rebuilt[x,y,z] = name
        crop = {p:n for p,n in rebuilt.items() if abs(p[0]-qa.ORIGIN[0])<=10 and abs(p[2]-qa.ORIGIN[2])<=10}
        self.assertEqual(crop,cells)
        counts = Counter(v.split("[")[0] for v in cells.values())
        self.assertEqual((counts["leaf_litter"],counts["poplar_log"],counts["shelf_mushroom"]),(90,34,3))
        self.assertEqual(cells[qa.ORIGIN],"leaf_litter[facing=north,segment_amount=3]")
        self.assertEqual(cells[qa.at(0,3,0)], "red_poplar_leaves")
        self.assertEqual(cells[qa.at(-8,-6,-2)],"red_shrub")
        self.assertTrue(all(n=="stone" for p,n in rebuilt.items() if p not in crop))

    def test_kit_budget(self):
        self.assertEqual(sum(math.ceil(n/64) for n in qa.BAG.values())+len(qa.PICKS),34)
        self.assertEqual(qa.PICKS[4],("diamond_pickaxe",1561,1025))
        self.assertEqual(qa.KIT["stone_pickaxe"],2)
        self.assertEqual(qa.KIT["obsidian"],0)
        self.assertEqual(qa.KIT["water_bucket"],1)
        self.assertFalse(qa.GOAL["surveyLakes"])
        state = dict(inventory=[dict(item="minecraft:"+k,count=v) for k,v in qa.BAG.items()])
        self.assertEqual(qa.stock(state),qa.BAG)

    def test_any_direction_and_strategy(self):
        for dx,dz in [(1,0),(0,-1),(0,1),(-.8,-.6)]:
            rows,page = trace(dx,dz)
            rows[2]["strategy"]="leave_bank_pocket"
            self.assertGreaterEqual(qa.verify(rows,"test",page)["displacement"],10)

    def test_reject_transient_or_discontinuous_progress(self):
        for mode in ["brief","back","gear","jump","hurt","time","water","target","end","gap","late"]:
            with self.subTest(mode=mode), self.assertRaises(RuntimeError):
                rows,page = trace()
                if mode=="brief": rows.pop()
                if mode=="back": rows[9]["pos"][0]=qa.START[0]-7.9
                if mode=="gear": rows[3]["kit"]["diamond_pickaxe"]=0
                if mode=="jump": rows[2]["pos"][0]+=5
                if mode=="hurt": rows[7]["hp"]-=1
                if mode=="time": rows[4]["tick"]-=10
                if mode=="water": rows[5]["wet"]=True
                if mode=="target": rows[5]["target"]=["diamond_ore"]
                if mode=="end": rows[-1]["ground"]=False
                if mode=="gap": rows[5]["tick"]+=30
                if mode=="late":
                    rows[1:1]=[dict(rows[0],tick=10+i*20) for i in range(1,12)]
                    for r in rows[12:]: r["tick"]+=220
                qa.verify(rows,"test",page)

    def test_reject_missing_or_changed_search_history(self):
        for mode in ["epoch","audit","gap","wrong","late","missing","other","damage","restart"]:
            with self.subTest(mode=mode), self.assertRaises(RuntimeError):
                rows,page=trace()
                if mode=="epoch": page["epoch"]="wrong"
                if mode=="audit": page["truncated"]=True
                if mode=="gap": page["events"][1]["id"]=15
                if mode=="wrong": page["events"][2]["data"]["next"]["lookFor"]=["obsidian","water"]
                if mode=="late":
                    for row in rows[:4]: row["cursor"]=10
                if mode=="missing": page["events"][2]["type"]="unused"
                if mode=="other": page["events"][0]["data"]["current"]["goal"]="food"
                if mode in ("damage","restart"):
                    kind="player_hurt" if mode=="damage" else "campaign_ended"
                    page["events"].append(dict(id=14,type=kind))
                    page["cursor"]=14
                qa.verify(rows,"test",page)

    def test_handoff_invokes_no_game_commands(self):
        rows,page = trace()
        calls=[]
        def rpc(name, **kwargs):
            calls.append(name)
            return {"agent.campaign_start":{"active":True}, "agent.wait":page,
                    "agent.campaign_cancel":{"active":False}}[name]
        with patch.object(qa,"setup"), patch.object(qa,"sample",side_effect=rows), \
                patch.object(qa,"audit"), patch.object(qa,"emit"), patch.object(qa.time,"sleep"), \
                patch.object(qa.mq,"ctl",return_value={"last":0}), patch.object(qa.mq,"call",side_effect=rpc), \
                patch.object(qa.field,"cmd",side_effect=AssertionError):
            qa.trial(None,"test",lambda:False)
        self.assertEqual(calls,["agent.campaign_start","agent.wait","agent.campaign_cancel"])


if __name__=="__main__":
    unittest.main()
