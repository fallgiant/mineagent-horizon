"""Offline rejection cases for the Nether return handoff."""
import time
import unittest
from unittest.mock import Mock, patch

import return_eye_lab as lab


class ReturnTests(unittest.TestCase):
    def setUp(self):
        self.t = lab.Return(None,None,990671)
        self.t.contact = self.t.crossed = False
        self.t.native = Mock(return_value={"active":True})
        self.t.counts = Mock(return_value=lab.GEAR)
        self.t.nether_guard = Mock()
        self.t.guard = Mock(return_value=self.state(lab.OVER, [.5,66,.5]))
        self.pages = []
        self.t.control = Mock(side_effect=self.control)
        emit = patch.object(lab.eye, "emit")
        self.emit = emit.start()
        self.addCleanup(emit.stop)

    @staticmethod
    def state(dim, pos):
        return dict(dimension=dim, player=dict(health=20, position=pos, flying=False),
                    gamemode="survival", screen="playing")

    def control(self, key, *args):
        if key == "state":
            return self.states.pop(0)
        if key == "status":
            return dict(server={"dimension":lab.OVER})
        if key == "command":
            return dict(chat=["Test passed"])
        return self.pages.pop(0)

    def page(self, *entries):
        self.pages.append(dict(last=len(entries),
            events=[dict(seq=i+1, **entry) for i,entry in enumerate(entries)]))

    def transit(self):
        self.states = [self.state(lab.NETHER,[.5,112,.5]),self.t.guard.return_value]
        self.page()
        self.page({"event":"dimension","from":lab.NETHER,"to":lab.OVER})
        with patch.object(lab.time,"sleep"):
            self.t.departure(time.monotonic(),10,{"events":0})

    def test_portal_with_raw_materials_then_uninterrupted_return(self):
        self.transit()
        self.assertEqual([c.args[0] for c in self.emit.call_args_list], ["contact","returned"])
        self.assertTrue(self.t.crossed)
        self.assertFalse(any(c.args[0]=="command" for c in self.t.control.call_args_list))
        self.assertEqual(lab.Return.policy, dict(goal="dragon", sightLimitedStronghold=True,
                                               allowBreak=False,allowPlace=False))

    def test_loss_of_raw_supplies_or_wrong_exit(self):
        self.t.counts.return_value = dict(ender_eye=14)
        with self.assertRaisesRegex(RuntimeError,"Changed supplies"):
            self.transit()
        self.pages.clear()
        self.t.counts.return_value = lab.GEAR
        self.t.guard.return_value = self.state(lab.OVER,[.5,72,.5])
        with self.assertRaisesRegex(RuntimeError,"Wrong return gate"):
            self.transit()

    def test_trace_rejects_unproven_repeated_or_wrong_crossing(self):
        cross = {"event":"dimension","from":lab.NETHER,"to":lab.OVER}
        for contact, items in [(False,[cross]),(True,[cross,cross]),(True,[dict(cross,to=lab.NETHER)]),
                               (True,[{"event":"death"}]),(True,[{"event":"teleport"}])]:
            self.t.contact,self.t.crossed = contact,False
            self.page(*items)
            with self.assertRaises(RuntimeError):
                self.t.transit_audit({"events":0})

    def test_no_commands_external_input_or_gaps(self):
        for origin,kind in [("game","command"),("user","move")]:
            self.page(dict(origin=origin,kind=kind))
            with self.assertRaises(RuntimeError):
                self.t.transit_audit({"input-log":0})
        self.page()
        self.pages[0]["last"]=1
        with self.assertRaises(RuntimeError):
            self.t.transit_audit({"events":0})

    def test_verified_craft_receipts_and_reserve(self):
        self.t.counts.return_value = dict(ender_eye=12)
        self.t.before_reference()
        self.assertEqual([c.args[1] for c in self.t.control.call_args_list], [
            "execute if score @s powder matches 14","execute if score @s eyes matches 14"])
        for bad in [dict(ender_eye=11),dict(ender_eye=14,blaze_rod=1)]:
            self.t.counts.return_value = bad
            with self.assertRaises(RuntimeError):
                self.t.before_reference()
        self.t.control.side_effect=None
        self.t.control.return_value=dict(chat=["Test failed"])
        with self.assertRaisesRegex(RuntimeError,"Missing server receipt"):
            self.t.before_reference()

    def test_replay_preserves_frozen_prediction_and_handoff_evidence(self):
        trace = {"input-log":0,"events":2}
        rows = [dict(event="trial",kit=lab.GEAR,seconds=6,maxError=32,seed="990671",
                     version="unit", **lab.Return.header),
                dict(event="contact",elapsed=.5, player=[.5,112,.5]),
                dict(event="returned",elapsed=1,player=[.5,66,.5],trace=trace)]
        origin = [0,66,0]
        for i in (1,2):
            for z in (0,3):
                rows.append(dict(event="eye",elapsed=i+1,player=origin,id=i,pos=[i,67,z]))
        solution = dict(readings=2,uncertainty=1,target=[0,320])
        rows += [dict(event="survey",elapsed=4,stronghold=solution),
                 dict(event="frozen",elapsed=4,origin=origin,movingIds=[1,2],**solution),
                 dict(event="crafted",powder=14,eyes=14,carried=12),
                 dict(event="stopped",trace=trace),
                 dict(event="reference",command=lab.eye.locate_command(origin),
                      chat=["The nearest stronghold is at [0, ~, 320] (320 blocks away)"]),
                 dict(event="score",reference=[0,320],provisional=True,errorBlocks=0,**solution),
                 dict(event="shutdown",exitCode=0),dict(event="passed",errorBlocks=0)]
        self.assertEqual(lab.audit_result(rows)["returnSeconds"],1)
        for idx, change in [(1,dict(player=[.5,112,3])),(2,dict(elapsed=3)),
                            (-6,dict(eyes=13)),(-7,dict(target=[32,320])),(-2,dict(exitCode=9))]:
            bad = rows.copy()
            bad[idx] = dict(rows[idx],**change)
            with self.assertRaises(RuntimeError):
                lab.audit_result(bad)

        rows[0].update(reach=True,seconds=120,campaign=lab.Travel.policy)
        rows[-5].update(player=[0,66,317], remaining=3)
        rows.insert(-4,dict(event="arrival_check",command=lab.boat.command([0,320]),
                            chat=["Test passed. Count: 1"]))
        ride = dict(phase="Sail", active=True, outcome="crossing", returning=False, id=3)
        water = [dict(event="water",elapsed=10+i,player=[0,66,30+10*i],
                      vehicleObserved=True,vehicle="oak_boat",vehicleId=3,
                      vehicleYaw=0,boat=ride,inWater=False) for i in range(4)]
        rows[-7:-7] = [
            dict(event="travel",elapsed=5,player=origin,remaining=320),
            *water,
            dict(event="arrived",elapsed=105,player=[0,66,317],observed=[0,66,317],remaining=3)]
        verdict = lab.audit_result(rows)
        self.assertEqual(verdict["netBlocksPerSecond"],3.17)
        self.assertEqual(verdict["bestRide"]["blocks"],30)
        water[1]["vehicleId"]=9
        self.assertIsNone(lab.audit_result(rows)["bestRide"])
        rows[-5]["chat"] = ["Test failed"]
        with self.assertRaises(RuntimeError):
            lab.audit_result(rows)

    def test_equip_menu_only_during_approach(self):
        state = self.state(lab.NETHER,[.5,112,.5])
        state["screen"] = "inventory"
        lab.traveler(state,"approach",inventory=True)
        for stage in ("handoff","arrival"):
            with self.assertRaises(RuntimeError):
                lab.traveler(state,stage)
        for screen in ("creative","gamemode-switcher","container"):
            with self.assertRaises(RuntimeError):
                lab.traveler(dict(state,screen=screen),"approach",inventory=True)
        state["player"]["flying"] = True
        with self.assertRaises(RuntimeError):
            lab.traveler(state,"approach",inventory=True)
