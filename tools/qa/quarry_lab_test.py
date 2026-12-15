"""Offline tests for the supplied low-stone mission evidence."""
import unittest
from unittest.mock import patch

import quarry_lab as q
from quarry_lab import X, Z, TOP, START


def evidence(depth=3, sign=-1):
    target, _ = q.fixture(depth,sign)
    stance = [X+sign,target[1]+1,Z+1]
    pin = dict(observedAt=target,tool="baritone.mine")
    page = dict(epoch="e",cursor=8,truncated=False,events=[
        dict(type="mission_step_started",id=6,data=pin),
        dict(type="block_mined",id=7,data=dict(pos=target)),
        dict(type="mission_step_verified",id=8,data=pin)])
    result = dict(active=False,complete=True,steps=1,phase="completed",origin=START)
    route = [START,[X,TOP-1,Z+1],stance,stance,target,target,target]
    rows = [dict(tick=i*6,pos=pos,count=int(i>=4),cursor=cursor,ground=True,hp=20,wet=False,air=300)
            for i,(pos,cursor) in enumerate(zip(route,[5,6,6,7,8,8,8]))]
    return rows,4,result,"e",page,depth,sign


class Quarry(unittest.TestCase):
    def test_valid_both_drops_and_receipts(self):
        for depth,sign in [(2,1),(3,-1)]:
            proof=q.verify(*evidence(depth,sign))
            target,floors=q.fixture(depth,sign)
            self.assertEqual(proof["target"],target)
            self.assertEqual(proof["heldTicks"],12)
            self.assertEqual(floors[X+sign,Z+1],target[1])
            self.assertEqual(floors[X,Z],TOP-1)
            self.assertNotIn("observedAt",q.GOAL)
            with patch.object(q.field,"expect") as blocks,patch.object(q.field,"server_items") as items:
                q.receipts(proof,floors)
                items.assert_any_call("cobblestone",1)
                blocks.assert_any_call(target,"air")
                blocks.assert_any_call((X,TOP-1,Z),"smooth_stone")
                blocks.assert_any_call((X+sign,target[1]-1,Z),"smooth_stone")

    def test_reject_upper_ledge_swing_or_unstable_landing(self):
        for index,key,value in [(0,"count",1),(1,"hp",19),(1,"wet",True),(2,"ground",False),
                                (2,"cursor",7),(2,"count",1),(2,"pos",[X,TOP-1,Z+1]),
                                (3,"air",299),(4,"count",0),(5,"ground",False),(6,"tick",32),
                                (6,"count",0),(6,"pos",[X-1,TOP-3,Z+1])]:
            with self.subTest(index=index,key=key):
                args=evidence()
                args[0][index][key]=value
                with self.assertRaises(RuntimeError):
                    q.verify(*args)

    def test_reject_alternate_source_incomplete_or_malformed_history(self):
        for case in ["epoch","gap","wrong_pin","wrong_source","missing","not_verified","second_break"]:
            args=evidence()
            page=args[4]
            if case=="epoch":
                page["epoch"]="other"
            if case=="gap":
                page["events"][1]["id"]=9
            if case=="wrong_pin":
                page["events"][0]["data"]["observedAt"]=START
            if case=="wrong_source":
                page["events"][1]["data"]["pos"]=START
            if case=="missing":
                page["truncated"]=True
            if case=="not_verified":
                args[2]["complete"]=False
            if case=="second_break":
                page["cursor"]=9
                page["events"].append(dict(type="block_mined",id=9,data=dict(pos=START)))
            with self.subTest(case=case),self.assertRaises(RuntimeError):
                q.verify(*args)

    def test_trial_keeps_commands_out_of_observation_and_requires_post_stop_audit(self):
        for fail in ("audit","server"):
            rows,_,result,_,page,depth,sign=evidence()
            calls=[dict(active=True)]*4+[result,page]
            with patch.object(q,"setup"),patch.object(q,"sample",side_effect=rows), \
                    patch.object(q.field_lab,"session"),patch.object(q.time,"sleep"), \
                    patch.object(q.field,"ticks",side_effect=AssertionError("simulated time")), \
                    patch.object(q.field,"cmd",side_effect=AssertionError("command")), \
                    patch.object(q.mq,"ctl",return_value=dict(last=1)), \
                    patch.object(q.mq,"call",side_effect=calls), \
                    patch.object(q,"audit",side_effect=RuntimeError("audit") if fail=="audit" else None), \
                    patch.object(q.field,"server_items",side_effect=RuntimeError("server")):
                with self.assertRaisesRegex(RuntimeError,fail):
                    q.case(None,"e",lambda:False,depth,sign)


if __name__ == "__main__":
    unittest.main()
