"""Offline replay reconstruction, capture checks and route-independent scoring."""
from collections import Counter
from unittest.mock import patch
import math
import unittest

import diamond_shore_lab as qa


def trace(dx=-1,dz=0):
    rows = [dict(tick=40+7*d, pos=[qa.START[0]+dx*d,qa.START[1],qa.START[2]+dz*d],
                 hp=20, air=300, wet=False, ground=True, strategy="survey_bank" if d else None,
                 cursor=11 if d else 10) for d in range(11)]
    return rows, dict(epoch="test", cursor=11, truncated=False, events=[
        dict(id=11,type="mission_ended",data=dict(next=dict(kind="scout",
             lookFor=["obsidian","lava"], nearbyMatches=0)))])


class Shore(unittest.TestCase):
    def test_terrain_is_supported_and_stable(self):
        cells = qa.fixture()
        rebuilt = {}
        for a,b,state in qa.layout(cells):
            name = state.removesuffix("[persistent=true]")
            for y in range(a[1],b[1]+1):
                for x in range(a[0],b[0]+1):
                    for z in range(a[2],b[2]+1):
                        self.assertNotIn((x,y,z),rebuilt)
                        if name in ("sand","gravel") and y>qa.ORIGIN[1]-6:
                            self.assertIn((x,y-1,z),rebuilt)
                        if name.startswith(("wildflowers","short_grass")):
                            self.assertEqual(rebuilt[x,y-1,z],"grass_block")
                        rebuilt[x,y,z] = name
        self.assertEqual(rebuilt,cells)
        counts = Counter(v.split("[")[0] for v in cells.values())
        self.assertEqual((counts["water"],counts["wildflowers"],counts["birch_leaves"]),(428,18,101))
        self.assertEqual(cells[qa.at(0,-1,0)],"grass_block")
        self.assertNotIn(qa.at(-1,-1,0),cells)
        for (x,y,z),name in cells.items():
            if name == "water":
                for dx,dy,dz in [(1,0,0),(-1,0,0),(0,0,1),(0,0,-1),(0,-1,0)]:
                    p = (x+dx,y+dy,z+dz)
                    if abs(p[0]-qa.ORIGIN[0])<=10 and abs(p[2]-qa.ORIGIN[2])<=10 and p[1]>=qa.ORIGIN[1]-6:
                        self.assertIn(p,cells)

    def test_inventory_and_plan(self):
        self.assertEqual(sum(math.ceil(n/64) for n in qa.BAG.values())+len(qa.PICKS),33)
        self.assertEqual(len(qa.pit.GEAR),5)
        self.assertEqual(qa.PICKS[8],("diamond_pickaxe",1561,1478))
        self.assertEqual((qa.BAG["water_bucket"],qa.BAG["bucket"]),(1,1))
        self.assertNotIn("obsidian",qa.BAG)
        self.assertTrue(qa.GOAL["freshWorld"] and qa.GOAL["fastStart"])
        self.assertFalse(qa.GOAL["surveyLakes"])
        with patch.object(qa.field, "cmd"), patch.object(qa.field, "server_items"), \
             patch.object(qa.field, "give"), patch.object(qa.mq,"call") as call:
            call.return_value={"inventory":[{"slot":i} for i in range(33)]}
            qa.supply()
            call.return_value["inventory"].append({"slot":33})
            with self.assertRaisesRegex(RuntimeError,"three free"):
                qa.supply()

    def test_accepts_multiple_strategies_and_headings(self):
        for x,z in [(-1,0),(0,-1),(-.8,-.6)]:
            rows,page=trace(x,z)
            rows[2]["strategy"]="leave_bank_pocket"
            self.assertGreaterEqual(qa.verify(rows,"test",page)["displacement"],10)

    def test_disallow_teleports_wet_moves_stalls_and_short_travel(self):
        for mode in ["teleport","wet","damage","slow","ground","late","short","missing","reset"]:
            with self.subTest(mode=mode), self.assertRaises(RuntimeError):
                rows,page=trace()
                if mode=="teleport": rows[5]["pos"][2]+=6
                if mode=="wet": rows[2]["wet"]=True
                if mode=="damage": rows[4]["hp"]=18
                if mode=="ground": rows[-1]["ground"]=False
                if mode=="slow": rows[4]["tick"]+=40
                if mode=="late":
                    rows[1:1]=[dict(rows[0],tick=40+i*20) for i in range(1,12)]
                    for r in rows[12:]: r["tick"]+=220
                if mode=="short": rows.pop()
                if mode=="missing":
                    for r in rows[6:-1]:r["ground"]=False
                if mode=="reset": rows[8]["cursor"]=9
                qa.verify(rows,"test",page)

    def test_history(self):
        for mode in ["epoch","truncated","gap","other","late","wrong","damage"]:
            with self.subTest(mode=mode), self.assertRaises(RuntimeError):
                rows,page=trace()
                if mode=="epoch":page["epoch"]="changed"
                if mode=="truncated":page["truncated"]=True
                if mode=="gap":page["events"][0]["id"]=10
                if mode=="other":page["events"][0]["data"]["next"]["lookFor"]=["water"]
                if mode=="late":
                    for r in rows[:4]:r["cursor"]=10
                if mode=="wrong":page["events"][0]["data"]["next"]["seekLake"]=True
                if mode=="damage":
                    page["events"].append(dict(id=12,type="player_hurt"))
                    page["cursor"]=12
                qa.verify(rows,"test",page)


if __name__=="__main__":
    unittest.main()
