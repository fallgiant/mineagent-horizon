"""Offline fixture and receipt validation, with no gameplay."""
from copy import deepcopy
import unittest
from unittest.mock import patch

import retreat_meal_lab as lab
import rest_lab


def fixture():
    x,y,z=lab.ORIGIN
    rows=[]
    for i in range(19):
        eaten=i==18
        step=min(i,10)*1.38
        targets={id:[x+4+(id-1)*.7-.56*i,y,z+(-1 if id==1 else 1)] for id in (1,2)}
        rows.append(dict(tick=50+i*5,pos=[x-step,y,z],hp=lab.HP,food=20 if eaten else 15,
                         eating=11<=i<=17,pork=0 if eaten else 1,zombies=targets,
                         phase="evading_mobs" if 0<i<10 else "waiting",
                         cursor=10 if i==0 else 13 if eaten else 12 if i>=11 else 11))
    page=dict(epoch="fresh",truncated=False,cursor=13,events=[
        dict(id=11,type="campaign_started",data={}),
        dict(id=12,type="retreat_meal",data=dict(slot=0,food=15)),
        dict(id=13,type="ate",data=dict(food=20))])
    damage=dict(available=True,scope="setup_to_stop",method="paired_drains",possiblyTruncated=False,records=[])
    return rows,page,damage


class RetreatMeal(unittest.TestCase):
    def test_pursuit_and_meal(self):
        rows,page,damage=fixture()
        proof=lab.verify(rows,page,"fresh",damage)
        self.assertLess(proof["gapTicks"],proof["firstUseTicks"])
        self.assertGreater(proof["peakSeparation"],11)
        self.assertEqual(proof["foodAfter"],20)

    def test_reject_teleport_no_pressure_or_incomplete_eating(self):
        for i,delta in [(0,dict(hp=20)),(0,dict(food=14)),(0,dict(pork=2)),
                        (2,dict(eating=True)),(8,dict(pos=lab.ORIGIN)),(9,dict(zombies={})),
                        (12,dict(hp=10)),(16,dict(tick=300)),(-1,dict(pork=1)),(-1,dict(food=15))]:
            rows,page,damage=fixture()
            rows[i].update(delta)
            with self.subTest(i=i,delta=delta),self.assertRaises(RuntimeError):
                lab.verify(rows,page,"fresh",damage)

    def test_reject_no_evasion_and_motionless_mobs(self):
        for key,value in [("phase","idle"),("eating",False),("zombies",fixture()[0][0]["zombies"])]:
            rows,page,damage=fixture()
            for row in rows:
                row[key]=value
            with self.subTest(key=key),self.assertRaises(RuntimeError):
                lab.verify(rows,page,"fresh",damage)

    def test_missing_or_damaging_server_history(self):
        rows,page,damage=fixture()
        for delta in [dict(available=False),dict(method="clock_filter"),dict(scope="unbounded_host_buffer"),dict(possiblyTruncated=True),
                      dict(records=[dict(taken=.01)])]:
            with self.assertRaises(RuntimeError):
                lab.verify(rows,page,"fresh",dict(damage,**delta))

    def test_reject_broken_campaign_or_incomplete_events(self):
        rows,page,damage=fixture()
        for delta in [dict(epoch="changed"),dict(truncated=True),dict(cursor=15)]:
            with self.assertRaises(RuntimeError):
                lab.verify(rows,dict(page,**delta),"fresh",damage)
        for i,name in [(0,"block_placed"),(0,"player_died"),(1,"food"),(2,"eat_failed")]:
            modified=deepcopy(page)
            modified["events"][i]["type"]=name
            with self.assertRaises(RuntimeError):
                lab.verify(rows,modified,"fresh",damage)

    def test_rejected_inputs_are_sanitized_and_still_fail_closed(self):
        for stream,entry,kind,origin in [
            ("input-log",dict(origin="agent",kind="command",line="simulation"),"command","agent"),
            ("input-log",dict(origin="game",kind="command"),"command","game"),
            ("input-log",dict(origin="private",kind="private"),"unknown","unknown"),
            ("events",dict(event="user-input",input="motion"),"motion","user"),
        ]:
            entry.update(seq=2,tick=42,key="private",x=35,y=40)
            cursors={stream:1}
            with patch.object(lab.mq,"ctl",return_value=dict(last=2,events=[entry])), \
                    patch.object(rest_lab,"emit") as emit,self.assertRaises(RuntimeError):
                lab.audit(cursors)
            emit.assert_called_once_with("rejected_input",source=stream,origin=origin,kind=kind,seq=2,tick=42)
            self.assertEqual(cursors,{stream:1})

    def test_failed_damage_control_rejects_before_pursuit(self):
        for setup in [dict(available=False), dict(available=True,possiblyTruncated=False,records=[]),
                      dict(available=True,possiblyTruncated=False,records=[dict(taken=1,health=lab.HP)])]:
            with patch.object(lab.field_lab,"session"),patch.object(lab,"prepare"), \
                    patch.object(lab,"damage_baseline",return_value=dict(worldTick=1,setup=setup)), \
                    patch.object(lab,"spawn") as spawn,self.assertRaisesRegex(RuntimeError,"setup damage control"):
                lab.trial(None,"epoch",lambda:False)
            spawn.assert_not_called()

    def test_no_commands_while_running_and_poststop_receipts(self):
        rows,page,damage=fixture()
        controls=[]
        order=[]
        baseline=dict(worldTick=182174,setup=dict(available=True,possiblyTruncated=False,
                                                 records=[dict(taken=7.28,health=lab.HP)]))
        samples=iter(rows)
        def observe(*args):
            order.append("observe")
            return next(samples)
        def ctl(key):
            order.append(key)
            return dict(last=0)
        def call(tool,**kw):
            controls.append(tool)
            if tool=="agent.wait":
                return page
            return {"active":tool=="agent.campaign_start"}
        with patch.object(lab.field_lab,"session"),patch.object(lab,"prepare"),patch.object(lab,"spawn"), \
                patch.object(lab,"observe",side_effect=observe),patch.object(lab,"damage_baseline",side_effect=lambda epoch:order.append("drain") or baseline), \
                patch.object(lab.mq,"ctl",side_effect=ctl),patch.object(lab,"emit"), \
                patch.object(lab.mq,"call",side_effect=call),patch.object(lab,"audit") as audit, \
                patch.object(lab,"stopped_hurts",return_value=damage) as hurts,patch.object(lab,"server_food") as food, \
                patch.object(lab.field,"server_items") as items,patch.object(lab,"require_test") as receipt, \
                patch.object(lab,"server_line",return_value="Test passed. Count: 2"), \
                patch.object(lab,"read_data",return_value=lab.HP):
            proof=lab.trial(None,"fresh",lambda:False)
        self.assertEqual(controls,["agent.campaign_start","agent.campaign_cancel","agent.wait"])
        self.assertEqual(order,["drain","input-log","events"]+["observe"]*len(rows))
        audit.assert_called_once()
        hurts.assert_called_once_with(baseline,"fresh")
        receipt.assert_any_call("if score @s meal_hurt matches 73")
        items.assert_any_call("cooked_porkchop",0)
        items.assert_any_call("shield",1,slots="weapon.offhand")
        food.assert_called_once_with(20)
        receipt.assert_any_call("if score @s meal_pork matches 1")
        self.assertEqual(proof["serverMeals"],1)
