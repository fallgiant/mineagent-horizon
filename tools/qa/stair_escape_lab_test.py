"""Offline evidence tests for the supplied gravel pocket."""
import unittest
from copy import deepcopy
from unittest.mock import patch

import stair_escape_lab as lab
from stair_escape_lab import X, Y, Z, ORIGIN, ORE


class StairEscape(unittest.TestCase):
    def setUp(self):
        self.ore = [X-7, Y-9, Z]
        self.rows = [dict(tick=10+i*5, pos=[X-d,Y-max(d-1,0),Z], hp=20, wet=False, air=300,
                          cursor=4+(2 if d==7 else 0), ground=True, bypass=i==1,
                          strategy="cut_return_step" if i==1 else None, raw=int(d==7))
                     for i,d in enumerate([0,0,*range(1,8)])]
        self.page = dict(epoch="e",cursor=6,truncated=False,events=[
            dict(id=5,type="mission_step_started",data=dict(tool="baritone.mine",observedAt=self.ore)),
            dict(id=6,type="block_mined",data=dict(pos=self.ore))])

    def test_capture_and_supplies(self):
        cells = lab.terrain()
        self.assertEqual(len(cells),1859)
        self.assertEqual(list(cells.values()).count("gravel"),110)
        self.assertEqual(cells[X,Y,Z],"air")
        self.assertEqual(cells[X,Y,Z-1],"stone")
        self.assertEqual(cells[X,Y+1,Z-1],"air")
        for dx,dz in lab.AXES:
            self.assertEqual(cells[X+dx,Y-2,Z+dz],"gravel")
        self.assertEqual(len(ORE),12)
        self.assertTrue(all((x-X)**2+(y-Y)**2+(z-Z)**2>110 for x,y,z in ORE))
        self.assertNotIn("raw_iron",lab.KIT)
        self.assertNotIn("iron_ore",cells.values())
        self.assertNotIn("observedAt",lab.POLICY)

    def test_proof(self):
        result=lab.verify(self.rows,"e",self.page)
        self.assertEqual(result["ore"],self.ore)
        self.assertEqual(result["level"],[X-1,Y,Z])

    def test_following_pin_can_be_pending_but_never_mined(self):
        other = [X+7, Y-9, Z]
        page = deepcopy(self.page)
        page["cursor"] = 7
        page["events"].append(dict(id=7, type="mission_step_started",
                                   data=dict(tool="baritone.mine", observedAt=other)))
        self.assertEqual(lab.verify(self.rows,"e",page)["pending"], other)
        page["cursor"] = 8
        page["events"].append(dict(id=8,type="block_mined",data=dict(pos=other)))
        with self.assertRaises(RuntimeError):
            lab.verify(self.rows,"e",page)

    def test_reject_discontinuous_or_unsafe(self):
        for i,key,value in [(0,"raw",1),(1,"bypass",False),(1,"strategy","stone_stair"),
                            (2,"ground",False),(4,"wet",True),(4,"hp",18),(4,"air",290),
                            (4,"tick",80),(4,"pos",[X,Y-7,Z]),(-1,"raw",0),(-1,"ground",False)]:
            with self.subTest(i=i,key=key):
                rows=deepcopy(self.rows)
                rows[i][key]=value
                with self.assertRaises(RuntimeError):
                    lab.verify(rows,"e",self.page)

    def test_reject_wrong_receipt_or_missing_events(self):
        for delta in [dict(epoch="changed"),dict(truncated=True),dict(cursor=5),dict(events=[])]:
            with self.assertRaises(RuntimeError):
                lab.verify(self.rows,"e",dict(self.page,**delta))
        for i,key in [(0,"observedAt"),(1,"pos")]:
            page=deepcopy(self.page)
            page["events"][i]["data"][key]=ORIGIN
            with self.assertRaises(RuntimeError):
                lab.verify(self.rows,"e",page)

    def test_server_receipts_required_after_stop(self):
        for failure in ("expect","server_items"):
            with patch.object(lab,"setup"),patch.object(lab,"playing_tick"),patch.object(lab,"audit"), \
                    patch.object(lab.field_lab,"session"),patch.object(lab,"sample",side_effect=self.rows), \
                    patch.object(lab.mq,"ctl",return_value={"last":0}),patch.object(lab.time,"sleep"), \
                    patch.object(lab.mq,"call",side_effect=[{"active":True},{"active":False},self.page]), \
                    patch.object(lab.field,"expect"),patch.object(lab.field,"server_items"):
                getattr(lab.field,failure).side_effect=RuntimeError("missing receipt")
                with self.assertRaisesRegex(RuntimeError,"missing receipt"):
                    lab.trial(None,"e",lambda:False)
