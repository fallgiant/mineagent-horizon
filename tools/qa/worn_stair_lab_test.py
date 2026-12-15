"""Offline rejection checks for the supplied worn-pick escape course."""
import json
import unittest
from unittest.mock import patch

import worn_stair_lab as lab
from worn_stair_lab import X,Y,Z,TOP,PICKS


class WornStair(unittest.TestCase):
    def setUp(self):
        iron = {2:PICKS[2]}
        timber = {8:PICKS[8]}
        tools = [PICKS,{**PICKS,7:("stone_pickaxe",2)},{**iron,**timber,7:PICKS[14]},{**iron,**timber,7:("stone_pickaxe",1)},
                 {**iron,**timber},{**iron,8:("wooden_pickaxe",1)},iron,iron,iron,iron]
        self.rows = []
        for i,(dx,dy) in enumerate([(0,0),(0,0),(1,1),(1,1),(2,2),(3,3),(4,4),(5,5),(7,5),(9,5)]):
            self.rows.append(dict(pos=[X+dx,Y+dy,Z],picks=tools[i],tick=10*i,
                                  ground=True,hp=20,wet=False,air=300,running=i>0,
                                  strategy="cut_return_step" if 1<=i<7 else None,
                                  logs=int(i==9),cursor=12 if i==9 else 10))
        self.rows += [dict(self.rows[-1],tick=t,running=False) for t in (95,105)]
        self.log = [X+11,TOP,Z]
        self.page = dict(epoch="e",cursor=12,truncated=False,events=[
            dict(id=11,type="mission_step_started",data=dict(tool="baritone.mine",observedAt=self.log)),
            dict(id=12,type="block_mined",data=dict(pos=self.log))])

    def verify(self):
        return lab.verify(json.loads(json.dumps(self.rows)),"e",self.page)

    def test_verified_mirrored_climbs_and_server_checks(self):
        for sign in (1,-1):
            for row in self.rows:
                row["pos"][0] = X+sign*abs(row["pos"][0]-X)
            self.log[0] = X+sign*11
            proof = self.verify()
            self.assertEqual(len(proof["treads"]),4)
            with patch.object(lab.field,"expect") as expect, patch.object(lab.field,"server_items") as items, \
                    patch.object(lab.field,"cmd", return_value=dict(chat=["Test passed"])) as cmd:
                lab.receipts(proof)
                items.assert_any_call("iron_pickaxe[minecraft:damage=247]",1)
                items.assert_any_call("oak_log",1)
                expect.assert_any_call(tuple(self.log),"air")
                for x,y,z in proof["treads"]:
                    expect.assert_any_call((x,y-1,z),"stone")
                cmd.return_value = dict(chat=["Test failed"])
                with self.assertRaises(RuntimeError):
                    lab.receipts(proof)

    def test_tool_preservation_and_trajectory_fail_closed(self):
        for i,change in [
            (0,dict(logs=1)), (0,dict(picks={2:PICKS[2]})),
            (3,dict(picks={2:("iron_pickaxe",2),7:PICKS[7],8:PICKS[8]})),
            (3,dict(picks={2:PICKS[2],7:PICKS[7],8:("wooden_pickaxe",1)})),
            (3,dict(picks={2:PICKS[2],7:PICKS[7],8:("wooden_pickaxe",None)})),
            (4,dict(wet=True)), (4,dict(ground=False)), (4,dict(pos=[X+4,Y+2,Z])),
            (5,dict(tick=300)), (5,dict(picks={2:PICKS[2]})), (9,dict(logs=0)), (-1,dict(ground=False)), (-1,dict(tick=102))]:
            with self.subTest(i=i,change=change), patch.dict(self.rows[i],change), self.assertRaises(RuntimeError):
                self.verify()
        for i in (2,3):
            self.rows[i]["picks"][14] = self.rows[i]["picks"].pop(7)
        with self.assertRaisesRegex(RuntimeError,"swap"):
            self.verify()

    def test_missing_or_wrong_pin_and_discontinuous_history(self):
        for change in [dict(truncated=True),dict(epoch="other"),dict(cursor=13),
                       dict(events=self.page["events"][1:])]:
            with patch.dict(self.page,change),self.assertRaises(RuntimeError):
                self.verify()
        self.page["events"][0]["data"]["observedAt"] = [X-11,TOP,Z]
        with self.assertRaisesRegex(RuntimeError,"pinned"):
            self.verify()


if __name__ == "__main__":
    unittest.main()
