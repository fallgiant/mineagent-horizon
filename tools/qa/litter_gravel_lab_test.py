"""Offline replay and evidence checks, no desktop or game."""
import math
import unittest
from unittest.mock import patch

import litter_gravel_lab as lab


class Gravel(unittest.TestCase):
    def setUp(self):
        x,y,z = lab.X,lab.Y,lab.Z
        self.p = [x-2,y-1,z+1]
        start = dict(tick=10,screen="playing",cursor=2,pos=lab.START,ground=True,hp=20,wet=False,
                     food=17,items=lab.KIT.copy(),rolls=None)
        self.rows = [start,dict(start,tick=36,cursor=6,items={"flint_and_steel":1})]
        self.events = [dict(type="campaign_started",id=3),
                       dict(type="mission_step_started",id=4,data=dict(tool="baritone.mine",observedAt=self.p)),
                       dict(type="block_mined",id=5,data=dict(pos=self.p)),
                       dict(type="mission_step_verified",id=6,
                            data=dict(tool="crafting.craft",arguments=dict(item="minecraft:flint_and_steel")))]

    def test_ready_gather_must_pin_nearby_gravel_and_verify_flint(self):
        cells = lab.fixture()
        pin = dict(kind="gather",tool="baritone.mine",observedAt=[-35,105,3],forFlint=True,
                   arguments=dict(blocks=["minecraft:gravel"],quantity=1),
                   verify=[dict(kind="inventory",item="minecraft:flint",count=1)])
        self.assertTrue(lab.gravel_opportunity(pin,cells))
        for change in (dict(verify=[]),dict(forFlint=False),dict(arguments={}),
                       dict(observedAt=[lab.X,lab.Y,lab.Z]),dict(tool="other")):
            self.assertFalse(lab.gravel_opportunity(dict(pin,**change),cells))

    def test_original_seam_and_litter_survive_layout(self):
        cells = lab.fixture()
        center = (lab.X,lab.Y,lab.Z)
        self.assertEqual(sum(math.dist(center,p)<=6 and b=="gravel" for p,b in cells.items()),29)
        self.assertEqual(sum(b.startswith("leaf_litter[") for b in cells.values()),144)
        self.assertEqual(cells[tuple(self.p)],"gravel")
        seen = {}
        for (x,y,z),(a,b,c),name in lab.boxes(cells):
            for i in range(x,a+1):
                for j in range(y,b+1):
                    for k in range(z,c+1):
                        self.assertNotIn((i,j,k),seen)
                        seen[i,j,k] = name
        self.assertEqual(seen,cells)

    def test_fresh_flint_or_rerolls_require_the_same_verified_craft(self):
        for rolls in (0,3,17):
            self.rows[-1]["rolls"] = dict(verifiedBreaks=rolls)
            self.assertEqual(lab.verify(self.rows,self.events)["seam"],tuple(self.p))
        for i in range(len(self.events)):
            with self.assertRaises(RuntimeError):
                lab.verify(self.rows,self.events[:i]+self.events[i+1:])

    def test_reject_off_crop_mining_or_substitution(self):
        self.events[2]["data"]["pos"] = [lab.X-3,lab.Y-1,lab.Z+1]
        with self.assertRaises(RuntimeError):
            lab.verify(self.rows,self.events)
        self.p[:] = [lab.X,lab.Y,lab.Z]
        self.events[2]["data"]["pos"] = self.p
        with self.assertRaises(RuntimeError):
            lab.verify(self.rows,self.events)

    def test_reject_gifts_damage_gaps_or_unconfirmed_tool(self):
        a,b = self.rows
        for rows in ([dict(a,items=dict(lab.KIT,flint=1)),b],[a,dict(b,hp=19)],
                     [a,dict(b,items={"flint":1})],[a,dict(b,tick=80)],
                     [a,dict(b,cursor=5)],[a,dict(b,items={"flint_and_steel":1,"iron_ingot":1})]):
            with self.assertRaises(RuntimeError):
                lab.verify(rows,self.events)

    def test_server_checks_only_after_cancel_and_final_input_audit(self):
        order = []
        def call(tool,**kwargs):
            order.append(tool)
            if tool=="game.get_state":
                row = self.rows[order.count(tool)-1]
                return dict(instance=lab.field_lab.NAME,dead=False,creative=False,inventory=[
                    dict(item=k,count=v) for k,v in row["items"].items()],health=20,food=17,
                    position=lab.START,onGround=True,inWater=False,cursor=row["cursor"])
            if tool=="agent.campaign_status":
                return dict(active=order.count(tool)>1,creativeSeen=False,respawns=0)
            self.assertIn(tool,["agent.campaign_start","agent.campaign_cancel"])
            return dict(active=tool=="agent.campaign_start")
        def extend(events,*args):
            events.extend(self.events)
            return 6
        with patch.object(lab,"setup"), patch.object(lab,"playing_tick"), patch.object(lab,"emit"), \
                patch.object(lab,"extend",side_effect=extend), patch.object(lab.mq,"call",side_effect=call), \
                patch.object(lab,"observe",side_effect=[(10,"playing"),(36,"playing")]), \
                patch.object(lab.mq,"ctl",return_value={"last":3}), \
                patch.object(lab,"audit",side_effect=lambda c:order.append("audit")), \
                patch.object(lab,"require_test",side_effect=order.append), \
                patch.object(lab.field,"server_items") as stock:
            lab.trial(None,"epoch",lambda:False)
            stock.assert_any_call("flint_and_steel",1)
        i = order.index("agent.campaign_cancel")
        self.assertEqual(order[i+1],"audit")
        self.assertIn("if score @s lg_gain matches 1..",order[i+2:])
        self.assertIn("if score @s lg_cut matches 1..",order[i+2:])
