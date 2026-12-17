"""Geometry and negative evidence tests, no game control."""
import copy
import hashlib
import unittest
from unittest.mock import patch

import iron_pocket_lab as lab


class Pocket(unittest.TestCase):
    def setUp(self):
        x,y,z = lab.X,lab.Y,lab.Z
        self.events = [
            dict(id=2,type="campaign_started"),
            dict(id=3,type="mission_ended",data=dict(
                next=dict(kind="scout",lookFor=["iron_ore","deepslate_iron_ore"],nearbyMatches=0),
                lastPlanSnapshot=dict(stage="armor",surveyLakes=False,block=[x,y,z],onGround=True)))]
        start = dict(tick=1,pos=lab.START,cursor=1,hp=20,food=20,ground=True,
                     wet=False,strategy=None,dest=None,items=lab.KIT.copy(),screen="playing")
        self.rows = [start]
        for t,p,strategy,dest in [
                (3,(x,y,z),"rejoin_ore_shaft",lab.BASE),
                (14,lab.BASE,"shaft_up",lab.PILLAR[4]),
                (43,lab.PILLAR[4],"shaft_up",lab.MOUTH),
                (61,lab.MOUTH,"change_stair_origin",lab.SIDE),
                (70,lab.SIDE,"change_stair_origin",lab.SIDE)]:
            pos = (p[0]+.5,p[1],p[2]+.5)
            self.rows.append(dict(start,tick=t,cursor=3,pos=pos,strategy=strategy,dest=dest))
        self.rows[-1]["items"] = dict(lab.KIT,cobblestone=223)
        self.seen = lab.fixture() | dict.fromkeys(lab.PILLAR,"cobblestone")

    def test_capture_hash_and_actual_setup_boxes(self):
        # Digest computed independently from all 1,875 records of O4-iron1.
        cells = lab.fixture()
        crop = {(x-lab.X,y-lab.Y,z-lab.Z):v for (x,y,z),v in cells.items()}
        self.assertEqual(hashlib.sha256(repr(sorted(crop.items())).encode()).hexdigest(),
                         "a0feaea3eeafd2c7d56d16266d543ccb95d8dfce1d17c7e6dff0629b30747d6e")
        rebuilt = {}
        for a,b,value in lab.boxes(cells):
            for x in range(a[0],b[0]+1):
                for y in range(a[1],b[1]+1):
                    for z in range(a[2],b[2]+1):
                        self.assertNotIn((x,y,z),rebuilt)
                        rebuilt[x,y,z] = value
        self.assertEqual(cells,rebuilt)
        self.assertFalse(set(lab.PILLAR+[lab.MOUTH,lab.SIDE]) & cells.keys())
        self.assertFalse(lab.GOAL["surveyLakes"])
        self.assertFalse({"x","y","z","lookFor","target","waypoints"} & lab.GOAL.keys())

    def test_recovery(self):
        proof = lab.verify(self.rows,self.events,self.seen)
        self.assertEqual(proof["ticks"],69)
        self.assertEqual(proof["blocks"],{"cobblestone":5})

    def test_reject_wrong_live_plan_even_with_complete_physical_recovery(self):
        for key,value in [("stage","eyes"),("surveyLakes",True),("block",[1,2,3]),("onGround",False),
                          ("lookFor",["water"]),("nearbyMatches",1),("seekLake",True),("kind","gather")]:
            events = copy.deepcopy(self.events)
            data = events[1]["data"]
            data["lastPlanSnapshot" if key in data["lastPlanSnapshot"] else "next"][key] = value
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                lab.verify(self.rows,events,self.seen)

    def test_missing_or_fabricated_evidence(self):
        for veto in ["reset","death","no_takeoff","wrong_goal","skipped_leg","teleport","drop",
                     "airborne","supplies","missing_support","cut_floor","lost_history","wet"]:
            rows,events,seen = copy.deepcopy((self.rows,self.events,self.seen))
            if veto=="reset": events.append(events[0])
            if veto=="death": events.append(dict(id=4,type="player_died"))
            if veto=="no_takeoff": rows[1]["strategy"]="surface_forage"
            if veto=="wrong_goal": rows[2]["dest"]=lab.SIDE
            if veto=="skipped_leg": del rows[3]
            if veto=="teleport": rows[3]["tick"]=rows[2]["tick"]
            if veto=="drop": rows[2]["hp"]=19
            if veto=="airborne": rows[-1]["ground"]=False
            if veto=="supplies": rows[-1]["items"]=lab.KIT
            if veto=="missing_support": seen.pop(lab.BASE)
            if veto=="cut_floor": seen.pop((lab.X,lab.Y-1,lab.Z))
            if veto=="lost_history": rows[2]["cursor"]=1
            if veto=="wet": rows[4]["wet"]=True
            with self.subTest(veto=veto), self.assertRaises(RuntimeError):
                lab.verify(rows,events,seen)

    def test_cancels_and_audits_even_when_observation_fails(self):
        calls = []
        def call(name,**kwargs):
            calls.append(name)
            if name=="agent.campaign_status" and "agent.campaign_start" in calls:
                raise RuntimeError("lost observation")
            if name=="game.get_state":
                return dict(instance=lab.field_lab.NAME,dead=False,creative=False,cursor=1,position=lab.START,
                            health=20,food=20,onGround=True,inWater=False,inventory=[])
            return dict(active=name=="agent.campaign_start")
        with patch.object(lab,"setup"),patch.object(lab,"emit"),patch.object(lab,"audit") as audit, \
                patch.object(lab,"observe",return_value=(1,"playing")), \
                patch.object(lab.mq,"call",side_effect=call),patch.object(lab.mq,"ctl",return_value={"last":1}), \
                patch.object(lab.field,"cmd") as cmd, self.assertRaisesRegex(RuntimeError,"lost observation"):
            lab.trial(None,1,lambda:False)
        self.assertEqual(calls[-1],"agent.campaign_cancel")
        audit.assert_called_once()
        cmd.assert_not_called()


if __name__=="__main__":
    unittest.main()
