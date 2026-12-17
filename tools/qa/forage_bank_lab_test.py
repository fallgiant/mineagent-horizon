"""Offline replay geometry and evidence tests. No game controls."""
from collections import Counter
from unittest.mock import patch
import unittest

import forage_bank_lab as lab


def trace():
    rows = [dict(tick=30+7*d, pos=list(lab.at(0,0,d)), hp=20, air=300, wet=False,
                 ground=True, strategy="surface_forage" if d else None, cursor=11 if d else 10)
            for d in range(9)]
    return rows, dict(epoch="test",cursor=11,truncated=False,events=[
        dict(id=11,type="mission_ended",data=dict(next=dict(kind="forage")))])


class ForageBank(unittest.TestCase):
    def test_rebuild_with_supported_falling_blocks_and_litter(self):
        cells = lab.fixture()
        rebuilt = {}
        for a,b,state in lab.layout(cells):
            value = state.removesuffix("[persistent=true]")
            for y in range(a[1],b[1]+1):
                for x in range(a[0],b[0]+1):
                    for z in range(a[2],b[2]+1):
                        if value in ("sand","gravel") and y>lab.ORIGIN[1]-6:
                            self.assertIn((x,y-1,z),rebuilt)
                        if value.startswith("leaf_litter"):
                            self.assertIn(rebuilt[x,y-1,z],("grass_block","sand","gravel","dirt"))
                        self.assertNotIn((x,y,z),rebuilt)
                        rebuilt[x,y,z] = value
        self.assertEqual(rebuilt,cells)
        counts = Counter(v.split("[")[0] for v in cells.values())
        self.assertEqual(counts["water"],672)
        self.assertEqual(counts["leaf_litter"],112)
        self.assertEqual(cells[lab.ORIGIN],"leaf_litter[facing=south,segment_amount=3]")
        self.assertEqual(cells[lab.at(0,2,0)],"oak_leaves")
        self.assertEqual(cells[lab.at(2,-1,0)],"water")

    def test_kit(self):
        self.assertEqual(len(lab.BAG)+len(lab.PICKS)+len(lab.pit.GEAR),34)
        self.assertEqual(sum((n+63)//64 for n in lab.BAG.values())+len(lab.PICKS),32)
        self.assertEqual(lab.BAG["obsidian"],3)
        self.assertEqual({i:v[2] for i,v in lab.PICKS.items()}, {0:6,4:1499,9:56,12:210})
        self.assertEqual(lab.POLICY["goal"],"credits")

    def test_dry_exit(self):
        rows,page = trace()
        proof = lab.verify(rows,"test",page)
        self.assertEqual(proof["displacement"],8)
        self.assertEqual(proof["exitTicks"],56)

    def test_no_credit_for_stalls_or_unsafe_progress(self):
        for fault in ("backtrack","stall","teleport","jump","wet","hurt","late","expired","no_goal","gap"):
            rows,page = trace()
            if fault=="backtrack":
                rows[-1]["pos"] = rows[5]["pos"]
            elif fault=="stall":
                for r in rows:
                    r["pos"] = list(lab.ORIGIN)
            elif fault=="teleport":
                rows = rows[:1]+rows[-2:]
            elif fault=="jump":
                rows[-1]["ground"] = False
            elif fault=="wet":
                rows[4]["wet"] = True
            elif fault=="hurt":
                rows[5]["hp"] = 19
            elif fault=="late":
                rows[3]["tick"] += 50
            elif fault=="expired":
                page["epoch"] = "different"
            elif fault=="no_goal":
                page["events"][0]["data"]["next"]["kind"] = "scout"
            elif fault=="gap":
                page["events"].clear()
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                lab.verify(rows,"test",page)

    def test_only_credits_handoff_and_read_only_observation(self):
        rows,page = trace()
        def call(tool,**args):
            if tool == "agent.campaign_start":
                self.assertEqual(args,lab.POLICY)
                return dict(active=True)
            if tool == "agent.wait":
                return page
            self.assertEqual(tool,"agent.campaign_cancel")
            return dict(active=False)
        with patch.object(lab,"setup"), patch.object(lab.stair,"sample",side_effect=rows), \
             patch.object(lab.mq,"call",side_effect=call), patch.object(lab.mq,"ctl",return_value={"last":0}), \
             patch.object(lab,"observe",return_value=lab.fixture()), patch.object(lab,"audit"), \
             patch.object(lab.field_lab,"session"), patch.object(lab.time,"sleep"), patch.object(lab,"emit"), \
             patch.object(lab,"require_test") as score, patch.object(lab.field,"expect") as support:
            lab.trial(None,"test",lambda:False)
        score.assert_called_once_with("if score @s bank_hurt matches 0")
        support.assert_called_once_with(lab.at(0,-1,8),"gravel")


if __name__=="__main__":
    unittest.main()
