"""Replay the supplied interrupted-shaft receipts without launching Horizon."""
import math
import unittest
from unittest.mock import patch

import post_shaft_lab as lab
from deep_lake_lab_test import vein_trace


def trace(wet=False):
    first = dict(vein_trace()[0][0], pos=lab.START)
    rows = [first]
    page = dict(epoch="test",truncated=False,cursor=11,
                events=[dict(id=11,type="campaign_started")])
    if wet:
        rows.append(dict(first,tick=12,pos=[lab.MOUTH-1,lab.TOP+1,lab.Z],
                         strategy="cut_return_step",cursor=11))
        return rows,page
    for d in range(lab.DEPTH+1):
        row = dict(first,pos=list(lab.tread(d)),tick=10*d,cursor=11,
                   legs=(d+3)//4,strategy="deep_lake_probe")
        if d:
            rows.append(row)
        if d%4==0 and d<lab.DEPTH:
            rows.append(dict(row,tick=10*d+3,legs=d//4+1))
    pool = ["obsidian"]+["lava"]*9
    rows.append(dict(rows[-1],tick=rows[-1]["tick"]+5,pool=pool,
                     source=pool[lab.VEIN.index(lab.SOURCE)],strategy=None))
    return rows,page


class Shaft(unittest.TestCase):
    def test_interrupted_mine_has_separate_exit_and_intact_basin(self):
        for wet in (False, True):
            fills = list(lab.layout(wet))
            for a,b,_ in fills:
                sizes = [hi-lo+1 for lo,hi in zip(a,b)]
                self.assertGreater(min(sizes),0)
                self.assertLessEqual(math.prod(sizes),32768)
            def block(p):
                return next((kind for a,b,kind in reversed(fills)
                             if all(l<=v<=h for l,v,h in zip(a,p,b))),None)
            x,y,z = lab.START
            self.assertEqual(block((x,y+2,z)),"deepslate")
            self.assertEqual(block((x-1,y+1,z)),"air")
            self.assertEqual(block((x-1,y+2,z)),"air")
            self.assertEqual(block((x-2,-4,z-5)),"air")
            self.assertEqual(block((x-3,-4,z-3)),"dirt")
            self.assertEqual(block((x,50,z)),"gravel" if wet else "stone")
            self.assertEqual(block((x,62,z)),"water" if wet else "stone")
            self.assertEqual(block((x+1,63,z)),"air")
            for d in range(1,lab.DEPTH+1):
                u,v,w = lab.tread(d)
                for h in range(-1,3):
                    self.assertEqual(block((u,v+h,w)),"deepslate")
            for p in lab.VEIN:
                self.assertEqual(block(p),"lava")
            self.assertEqual(lab.tread(38),(lab.X+4,-54,z))
            self.assertGreaterEqual(lab.KIT["cobblestone"],144)
            self.assertNotIn("lakeSearchLegs",lab.GOAL)

    def test_full_bank_cooling(self):
        rows,page = trace()
        proof = lab.verify(rows,"test",page,False)
        self.assertEqual(proof["legs"],10)
        self.assertEqual(proof["cooled"],lab.VEIN[:1])

    def test_rejects_missing_or_unsafe_descent(self):
        for name in ("skipped","landing","damage","gap","teleport","premature",
                     "interruption","missing","history","not_cooled","reverse"):
            with self.subTest(name=name):
                rows,page = trace()
                if name=="skipped":
                    for row in rows:
                        if row["legs"]==6:
                            row["strategy"]=None
                if name=="landing":
                    for row in rows:
                        if row["pos"]==list(lab.tread(4)):
                            row["ground"]=False
                if name=="damage":
                    rows[8]["hp"]=19
                if name=="gap":
                    rows[7]["tick"]+=65
                if name=="teleport":
                    rows[5]["pos"]=list(lab.tread(11))
                if name=="premature":
                    rows[10]["pool"]=rows[-1]["pool"]
                if name=="interruption":
                    page["events"][0]["type"]="world_left"
                if name=="missing":
                    rows[-1]["pool"].pop()
                if name=="history":
                    page["events"]=[]
                if name=="not_cooled":
                    rows.pop()
                if name=="reverse":
                    rows[9]["strategy"]="cut_return_step"
                with self.assertRaises(RuntimeError):
                    lab.verify(rows,"test",page,False)

    def test_wet_cap_requires_alternative_without_probe(self):
        rows,page = trace(True)
        self.assertTrue(lab.verify(rows,"test",page,True)["refusedProbe"])
        for change in (dict(legs=1),dict(strategy="deep_lake_probe"),
                       dict(pos=lab.START),dict(wet=True),dict(strategy=None)):
            with self.assertRaises(RuntimeError):
                lab.verify([rows[0],dict(rows[-1],**change)],"test",page,True)

    def test_handoff_uses_goal_only_then_cancels_before_server_checks(self):
        for wet in (False,True):
            rows,page = trace(wet)
            calls = []
            def call(tool,**kwargs):
                calls.append(tool)
                if tool=="agent.campaign_start":
                    self.assertEqual(kwargs,lab.GOAL)
                    return dict(active=True)
                if tool=="agent.campaign_cancel":
                    return dict(active=False)
                self.assertEqual(tool,"agent.wait")
                return page
            def check_server(cmd):
                self.assertIn("agent.campaign_cancel",calls)
            def ctl(key, *args):
                if key == "blocks":
                    x,y,z = lab.tread(lab.DEPTH)
                    self.assertEqual(args,(x,y,z,x,y+2,z))
                    return dict(blocks=next(runoff))
                return dict(last=0)
            if not wet:
                rows.append(dict(rows[-1],tick=rows[-1]["tick"]+4))
            runoff = iter(([[*lab.tread(lab.DEPTH),"minecraft:water"]], []))
            with patch.object(lab,"setup"),patch.object(lab,"sample",side_effect=rows), \
                 patch.object(lab.field_lab,"session"),patch.object(lab,"emit"), \
                 patch.object(lab.mq,"ctl",side_effect=ctl), patch.object(lab.field,"counts",return_value={"water_bucket":1}), \
                 patch.object(lab.field,"server_items") as items, \
                 patch.object(lab.mq,"call",side_effect=call),patch.object(lab.time,"sleep"), \
                 patch.object(lab,"audit") as audit,patch.object(lab.field,"expect"), \
                 patch.object(lab,"require_test",side_effect=check_server) as score:
                proof = lab.trial(None,"test",lambda:False,wet)
                self.assertTrue(audit.called)
                score.assert_any_call("if score @s shaft_hurt matches 0")
                if not wet:
                    score.assert_any_call("if score @s shaft_rock matches 114")
                    items.assert_called_once_with("water_bucket",1)
                    self.assertEqual(proof["dryReturnTick"]-proof["coolingTick"],4)
                self.assertEqual(calls,["agent.campaign_start","agent.campaign_cancel","agent.wait"])

    def test_wet_pillar_needs_precise_arrival_and_server_support(self):
        rows,page = trace(True)
        rows.insert(1,dict(rows[0],tick=5,strategy="shaft_up"))
        rows[-1].update(strategy="shaft_up",pos=[lab.MOUTH,lab.TOP+1,lab.Z])
        rows.append(dict(rows[-1],tick=15))
        with self.assertRaises(RuntimeError):
            lab.verify(rows,"test",page,True)
        arrival = dict(id=12,type="navigation_arrived",data=dict(position=rows[-1]["pos"]))
        page["events"].append(arrival)
        page["cursor"] = 12
        self.assertEqual(lab.verify(rows,"test",page,True)["ascent"],"shaft_up")
        for material in ("cobblestone","cobbled_deepslate","air"):
            def ctl(k,*args):
                if k=="blocks":
                    return dict(blocks=[lab.START+["minecraft:"+material]])
                return dict(last=0)
            with patch.object(lab,"setup"),patch.object(lab,"sample",side_effect=rows), \
                 patch.object(lab.field_lab,"session"),patch.object(lab,"emit"), \
                 patch.object(lab.mq,"ctl",side_effect=ctl),patch.object(lab,"audit"), \
                 patch.object(lab.mq,"call",side_effect=[dict(active=True),dict(active=False),page]), \
                 patch.object(lab.time,"sleep"),patch.object(lab.field,"expect") as expect, \
                 patch.object(lab,"require_test") as score:
                if material=="air":
                    with self.assertRaises(RuntimeError):
                        lab.trial(None,"test",lambda:False,True)
                    continue
                proof = lab.trial(None,"test",lambda:False,True)
                self.assertEqual(proof["pillarSupport"],material)
                expect.assert_any_call(lab.START,material)
                expect.assert_any_call((lab.MOUTH,62,lab.Z),"water[level=0]")
                score.assert_any_call("if score @s shaft_rock matches 1")
