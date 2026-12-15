"""Offline evidence tests only."""
import unittest
from unittest.mock import patch
import pillager_meal_lab as lab


def fixture(food=10, escape=False):
    x,y,z=lab.ORIGIN
    rows=[]
    for i in range(25):
        # Circle the first wall, eat, then rejoin the mission.
        dx=min(10,i)+max(i-18,0)
        rows.append(dict(tick=100+i*5, pos=[x-dx,y,z+min(3,i*.5)], hp=20,
                         food=food+6 if i>=18 else food, meat=1 if i>=18 else 2,
                         eating=12<=i<18, mob=31, raider=[x+9-min(i*.3,3 if escape else 6),y,z],
                         phase="mission" if i>=18 else "evading_mobs",cursor=4 if i>=18 else 1))
    if escape:
        for i,row in enumerate(rows):
            row["pos"][0] = x-min(16,i*1.5)
    page=dict(epoch="new",truncated=False,cursor=4,events=[
        dict(id=2,type="campaign_started"),dict(id=3,type="retreat_meal",data=dict(slot=0)),
        dict(id=4,type="ate",data=dict(food=food+6))])
    damage=dict(available=True,scope="setup_to_stop",method="paired_drains",possiblyTruncated=False,records=[])
    return rows,page,damage


class Chase(unittest.TestCase):
    def test_both_food_starts(self):
        for food in (10,13):
            for escape in (False,True):
                rows,page,hits=fixture(food,escape)
                proof=lab.verify(rows,page,"new",hits,food)
                self.assertEqual(proof["outcome"],"escaped" if escape else "resumed")
                self.assertEqual(proof["serverMeals"],1)

    def test_reject_missing_meal_or_pressure(self):
        for i,delta in ((0,dict(food=13)),(0,dict(meat=1)),(0,dict(hp=19)),
                        (3,dict(mob=32)),(14,dict(eating=False)),(18,dict(food=10)),
                        (6,dict(tick=300)),(22,dict(hp=18)),(-1,dict(phase="evading_mobs"))):
            rows,page,hits=fixture()
            rows[i].update(delta)
            with self.subTest(i=i,delta=delta),self.assertRaises(RuntimeError):
                lab.verify(rows,page,"new",hits,10)
        for key in ("raider","phase"):
            rows,page,hits=fixture()
            for row in rows:
                row[key]=rows[0]["raider"] if key=="raider" else "mission"
            with self.assertRaises(RuntimeError):
                lab.verify(rows,page,"new",hits,10)

    def test_parked_without_escape_is_not_motion(self):
        rows,page,hits=fixture()
        for row in rows[18:]:
            row["pos"]=rows[18]["pos"]
        self.assertIsNone(lab.outcome(rows))
        with self.assertRaises(RuntimeError):
            lab.verify(rows,page,"new",hits,10)

    def test_missing_or_dangerous_receipts(self):
        rows,page,hits=fixture()
        for delta in [dict(available=False),dict(scope="other"),dict(possiblyTruncated=True),
                      dict(records=[dict(source="fall",taken=1)]),
                      dict(records=[dict(source="arrow",taken=7)])]:
            with self.assertRaises(RuntimeError):
                lab.verify(rows,page,"new",dict(hits,**delta),10)
        for delta in [dict(truncated=True),dict(epoch="wrong"),dict(events=page["events"][1:])]:
            with self.assertRaises(RuntimeError):
                lab.verify(rows,dict(page,**delta),"new",hits,10)

    def test_hits_are_counted(self):
        rows,page,hits=fixture()
        hits["records"]=[dict(source="minecraft:arrow",taken=3.42)]
        for row in rows[5:]:
            row["hp"]=16.58
        proof=lab.verify(rows,page,"new",hits,10)
        self.assertEqual(proof["damageTenths"],34)

    def test_live_contract(self):
        rows,page,hits=fixture()
        baseline=dict(setup=dict(available=True,possiblyTruncated=False,records=[dict(taken=1,health=19)]))
        order=[]

        def call(name,**kw):
            order.append(name)
            return page if name=="agent.wait" else dict(active=name=="agent.campaign_start")

        def command(cmd):
            order.append(cmd)
            return "Summoned Pillager" if cmd.startswith("summon") else "Test passed. Count: 1"

        with patch.object(lab.field_lab,"session"),patch.object(lab,"prepare"),patch.object(lab,"emit"), \
             patch.object(lab,"damage_baseline",return_value=baseline),patch.object(lab,"server_line",side_effect=command), \
             patch.object(lab.field,"ctl",side_effect=AssertionError),patch.object(lab.field,"cmd",side_effect=command),patch.object(lab.field,"server_items") as items, \
             patch.object(lab.mq,"ctl",return_value=dict(last=1)),patch.object(lab.mq,"call",side_effect=call), \
             patch.object(lab,"observe",side_effect=rows),patch.object(lab,"audit") as audit, \
             patch.object(lab,"stopped_hurts",side_effect=lambda *a: order.append("damage") or hits), \
             patch.object(lab,"server_food") as food,patch.object(lab,"require_test") as receipt, \
             patch.object(lab,"read_data",return_value=20):
            lab.trial(None,"new",lambda:False,10)
        i=order.index("agent.campaign_start")
        self.assertEqual(order[i:i+3],["agent.campaign_start","agent.campaign_cancel","damage"])
        audit.assert_called_once()
        food.assert_called_once_with(16)
        items.assert_any_call("cooked_mutton",1)
        receipt.assert_any_call("if score @s chase_hurt matches 10")
        receipt.assert_any_call("if score @s chase_ate matches 1")


if __name__=="__main__":
    unittest.main()
