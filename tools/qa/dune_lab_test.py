import copy
import math
import unittest
from unittest.mock import call, patch

import dune_lab as lab


def descent(case):
    rows=[]
    for i in range(21):
        depth=max(0,i-2)
        rows.append(dict(tick=i*15,cursor=int(i>0),pos=[lab.X+.5+depth,lab.Y-depth,lab.Z+.5],
                         ground=True,wet=False,hp=20,food=lab.FOOD[case] if i==0 else 17,table=1,
                         rabbit=0,rabbits=len(lab.RABBITS) if case=="hungry" else 0,
                         stone=3 if i==19 else 0,pick=int(i==20)))
    return rows,[dict(id=1,type="campaign_started")]


class TestDune(unittest.TestCase):
    def test_native_campaign_decision(self):
        self.assertIsNone(lab.decision(dict(phase="mission"))["strategy"])
        sample=lab.decision(dict(phase="exploring",lastResult=dict(strategy="stone_stair",
            duneStair=True,destination=[0,100,0],next=dict(kind="scout",lookFor=["stone"]))))
        self.assertEqual(sample,dict(phase="exploring",strategy="stone_stair",duneStair=True,
                                     destination=[0,100,0],step="scout",targets=["stone"]))

    def test_funded_descent(self):
        for case in lab.FOOD:
            proof=lab.verify(case,*descent(case))
            self.assertEqual(proof["ticks"],300)
            self.assertEqual(proof["minFood"],lab.FOOD[case])

    def test_terrain_has_no_free_stone(self):
        fills=list(lab.layout())
        for a,b,block in fills:
            self.assertLessEqual(math.prod(b[i]-a[i]+1 for i in range(3)),32768)
            if block=="stone":
                self.assertLessEqual(b[1],lab.Y-17)
        for depth in range(1,24):
            materials=[name for a,b,name in fills if a[1]<=lab.Y-depth<=b[1]]
            self.assertEqual(materials,["sand" if depth<=4 else "sandstone" if depth<=16 else "stone"])

    def test_hunger_and_safety_evidence(self):
        for i,change in [(0,dict(food=17)),(0,dict(rabbits=0)),(0,dict(rabbit=1)),(0,dict(pick=1)),
                         (3,dict(food=10)),(6,dict(hp=19)),(7,dict(wet=True)),(9,dict(tick=2000)),
                         (12,dict(pos=[0,0,0])),(19,dict(stone=0)),(20,dict(table=0)),(20,dict(pick=0))]:
            rows,events=descent("hungry")
            rows[i].update(change)
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                lab.verify("hungry",rows,events)

    def test_missing_and_interrupted_history(self):
        rows,events=descent("healthy")
        for broken in ([],[dict(id=2,type="campaign_started")],[dict(id=1,type="campaign_ended")]):
            with self.assertRaises(RuntimeError):
                lab.verify("healthy",rows,broken)
        for reason in ("campaign_started","world_left","campaign_ended","player_died"):
            modified=copy.deepcopy(rows)
            modified[-1]["cursor"]=2
            with self.assertRaises(RuntimeError):
                lab.verify("healthy",modified,events+[dict(id=2,type=reason)])

    def test_server_proof_requires_all_stats_and_items(self):
        for case in lab.FOOD:
            with patch.object(lab,"require_test") as probe, patch.object(lab.field,"server_items") as items:
                lab.receipts(case)
                self.assertEqual(probe.call_count,len(lab.STATS))
                for name in ("dn_eat","dn_kill","dn_drop"):
                    probe.assert_any_call("if score @s "+name+" matches "+("2.." if case=="hungry" else "0"))
                probe.assert_any_call("if score @s dn_hurt matches 0")
                probe.assert_any_call("if score @s dn_stone matches 3..")
                self.assertEqual(items.call_args_list,[call("stone_pickaxe",1),call("crafting_table",1)])


if __name__=="__main__":
    unittest.main()
