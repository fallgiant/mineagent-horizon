"""Offline tests for the two-flight probe evidence contract."""
from copy import deepcopy
import unittest
from unittest.mock import patch

import probe_pack_lab as lab
from probe_pack_lab import X,Z,TOP


def example():
    rows=[]
    def add(d,legs,free,cobble,cursor):
        rows.append(dict(tick=100+len(rows)*12,pos=[X+d,TOP-d,Z],cursor=cursor,ground=True,
                         hp=20,air=300,wet=False,legs=legs,strategy="deep_lake_probe" if legs else None,
                         free=free,cobble=cobble,rocks=[int(d>0)]*5,
                         cobbleSlots=[[j,64] for j in range(7,13) if cobble==397 or j!=11]+[[13,13]],
                         emptySlots=list(range(31,36)) if free==5 else [11] if free else []))
    add(0,0,5,397,8)
    for d in range(1,5):
        add(d,1,0,397,9)
    add(4,1,1,333,10)
    for d in range(4,9):
        add(d,2,1,333,10)
    events=[dict(type="campaign_started",id=9),
            dict(type="packing_discard_requested",id=10,data=dict(slot=11,item="minecraft:cobblestone",count=64))]
    return rows,dict(events=events,cursor=10,truncated=False,epoch="session")


class ProbePack(unittest.TestCase):
    def test_fixture_fills_exactly_on_first_flight(self):
        self.assertEqual(sum((n+63)//64 for n in lab.BAG.values()),31)
        self.assertFalse(set(lab.DROPS)&lab.BAG.keys())
        self.assertEqual(len(dict(lab.cuts())),24)
        self.assertEqual({k for p,k in lab.cuts() if p[0]<=X+3},set(lab.ROCK))
        self.assertNotIn("waypoints",lab.POLICY)
        rows,page=example()
        proof=lab.verify(rows,"session",page)
        self.assertEqual((proof["discardSlot"],proof["discardCount"],proof["endCobble"]),(11,64,333))

    def test_rejects_misattributed_stack_and_transient_pickup(self):
        for case in ("other_slot","wrong_request","repicked","occupied"):
            rows,page=example()
            if case=="other_slot":
                rows[5]["emptySlots"]=[10]
                rows[5]["cobbleSlots"]=[[11 if i==10 else i,n] for i,n in rows[5]["cobbleSlots"]]
            if case=="wrong_request":
                page["events"][1]["data"]["slot"]=10
            if case=="repicked":
                rows[7].update(cobble=397,free=0,emptySlots=[],cobbleSlots=rows[4]["cobbleSlots"])
            if case=="occupied":
                rows[5]["emptySlots"]=[13]
            with self.subTest(case=case),self.assertRaises(RuntimeError):
                lab.verify(rows,"session",page)

    def test_requires_real_pressure_and_sustained_descent(self):
        rows,page=example()
        for i,change in [(0,dict(free=4)),(2,dict(hp=19)),(3,dict(wet=True)),(5,dict(ground=False)),
                         (5,dict(pos=[X+3,TOP-3,Z])),(6,dict(free=0)),(-1,dict(cobble=397)),
                         (-1,dict(ground=False)),(7,dict(strategy="leave_stone_stair"))]:
            with self.subTest(i=i,change=change),self.assertRaises(RuntimeError):
                changed=deepcopy(rows)
                changed[i].update(change)
                lab.verify(changed,"session",page)
        for change in [dict(free=1),dict(rocks=[0]*5),dict(cursor=10)]:
            with self.assertRaises(RuntimeError):
                lab.verify([dict(r,**change) if r["free"]==0 else r for r in rows],"session",page)

    def test_rejects_unrelated_or_repeated_discard(self):
        rows,page=example()
        for change in [dict(count=1),dict(item="minecraft:coal"),dict(slot=0)]:
            bad=deepcopy(page)
            bad["events"][1]["data"].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify(rows,"session",bad)
        for change in [dict(epoch="other"),dict(truncated=True),dict(cursor=11),
                       dict(events=page["events"]+[dict(page["events"][1],id=11)],cursor=11)]:
            with self.assertRaises(RuntimeError):
                lab.verify(rows,"session",dict(page,**change))

    def test_server_receipts_follow_cancellation_and_audit(self):
        rows,page=example()
        calls=[]
        def call(tool,**args):
            calls.append(tool)
            return {"agent.campaign_start":dict(active=True),"agent.campaign_cancel":dict(active=False),
                    "agent.wait":page}[tool]
        def server(*args,**kwargs):
            calls.append("server")
        with patch.object(lab,"setup"),patch.object(lab,"sample",side_effect=rows), \
             patch.object(lab.mq,"call",side_effect=call),patch.object(lab.mq,"ctl",return_value={"last":0}), \
             patch.object(lab.field_lab,"session"),patch.object(lab,"audit",side_effect=lambda _:calls.append("audit")), \
             patch.object(lab,"emit"),patch.object(lab.time,"sleep"),patch.object(lab,"require_test",side_effect=server), \
             patch.object(lab.field,"cmd",side_effect=server), \
             patch.object(lab.field,"server_items",side_effect=server) as items, \
             patch.object(lab.field,"expect",side_effect=server) as blocks:
            lab.trial(None,"session",None)
            self.assertEqual(calls[:calls.index("server")],["agent.campaign_start","audit",
                             "agent.campaign_cancel","agent.wait","audit"])
            self.assertEqual(blocks.call_count,32)
            items.assert_any_call("cobblestone",333)
            items.assert_any_call("cobblestone",64,owner=f"entity {lab.RETURN_STAIR}",slots="contents")
            items.assert_any_call("cobblestone",64,owner=f"entity {lab.COBBLE_PILE}",slots="contents")
            self.assertIn("limit=1",lab.COBBLE_PILE)
            self.assertNotIn("stone",{k for _,k in lab.cuts()})

    def test_server_fails_on_split_or_missing_return_stack(self):
        for total,one in [(64,32),(63,63),(65,64),(0,0)]:
            def cmd(action):
                actual = one if "limit=1" in action else total
                return dict(chat=[f"Test passed. Count: {actual}"])
            with patch.object(lab.field,"cmd",side_effect=cmd),self.assertRaises(RuntimeError):
                for selector in (lab.RETURN_STAIR,lab.COBBLE_PILE):
                    lab.field.server_items("cobblestone",64,owner=f"entity {selector}",slots="contents")


if __name__=="__main__":
    unittest.main()
