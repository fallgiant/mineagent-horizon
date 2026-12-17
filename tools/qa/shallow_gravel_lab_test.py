"""Offline shallow gravel regression checks. No game or control sockets."""
import unittest
from unittest.mock import patch

import shallow_gravel_lab as lab


def evidence(case):
    target = list(lab.TARGET[case])
    rows = [dict(tick=100,cursor=10,ground=True,pos=[lab.X+.5,lab.Y,lab.Z+.5],
                 pin=None,strategy=None,wet=False,hp=20,air=300,gravel=0,flint=0)]
    for x,y,z in lab.stairs(case):
        rows.append(dict(rows[0],tick=rows[-1]["tick"]+12,cursor=11,
                         pos=[x+.5,y,z+.5],pin=target,strategy="cut_return_step",destination=[x,y,z]))
    rows.append(dict(rows[-1],tick=rows[-1]["tick"]+10,cursor=13,gravel=1))
    page = dict(epoch="qa",cursor=13,truncated=False,events=[
        dict(id=11,type="campaign_started"),
        dict(id=12,type="mission_step_started",data=dict(tool="baritone.mine",observedAt=target)),
        dict(id=13,type="block_mined",data=dict(pos=target))])
    return rows,page


class Shallow(unittest.TestCase):
    def test_single_water_source_changes_choice_and_protects_stair_supports(self):
        a,b = (lab.fixture(case) for case in ("dry","flooded"))
        self.assertEqual({p for p in a if a[p]!=b[p]},{lab.WATER})
        self.assertEqual(b[lab.WATER],"water")
        for case in lab.TARGET:
            cells=lab.excavated(case)
            for x,y,z in [lab.START,*lab.stairs(case)]:
                self.assertIn(cells[x,y-1,z],("grass_block","dirt","stone"))
                for h in range(y,y+3):
                    self.assertNotIn((x,h,z),cells)
            self.assertNotIn(lab.TARGET[case],cells)
            other=lab.NEAR if case=="flooded" else lab.FAR
            self.assertEqual(cells[other],"gravel")

    def test_both_drops_and_cases(self):
        for case in lab.TARGET:
            rows,page=evidence(case)
            self.assertEqual(lab.verify(case,rows,"qa",page)["drop"],"gravel")
            rows[-1].update(gravel=0,flint=1)
            self.assertEqual(lab.verify(case,rows,"qa",page)["drop"],"flint")

    def test_flooded_rejects_dry_shortcut_and_unpinned_progress(self):
        rows,page=evidence("dry")
        with self.assertRaises(RuntimeError):
            lab.verify("flooded",rows,"qa",page)
        for change in [dict(pin=list(lab.NEAR)),dict(destination=list(lab.NEAR)),
                       dict(pin=None),dict(wet=True),dict(hp=19),dict(air=295),dict(tick=250)]:
            rows,page=evidence("flooded")
            rows[1].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify("flooded",rows,"qa",page)

    def test_missing_pickup_and_corrupt_history(self):
        for change in [dict(gravel=0),dict(flint=1),dict(cursor=12)]:
            rows,page=evidence("dry")
            rows[-1].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify("dry",rows,"qa",page)
        for change in [dict(truncated=True),dict(epoch="stale"),dict(cursor=12)]:
            with self.assertRaises(RuntimeError):
                lab.verify("dry",rows[:-1],"qa",dict(page,**change))
        rows,page=evidence("dry")
        page["events"][-1]["data"]["pos"]=list(lab.FAR)
        with self.assertRaises(RuntimeError):
            lab.verify("dry",rows,"qa",page)

    def test_breached_flood_seal_or_broken_tread_fails(self):
        expected=lab.excavated("flooded")
        for cell in [lab.WATER,lab.NEAR,(lab.X,lab.Y-1,lab.Z),None]:
            cells=[[*p,"minecraft:"+name] for p,name in expected.items() if p!=cell]
            with patch.object(lab.mq,"ctl",return_value=dict(blocks=cells)):
                if cell is None:
                    lab.terrain(expected)
                else:
                    with self.assertRaises(RuntimeError):
                        lab.terrain(expected)

    def test_campaign_only_no_clicks_or_commands_before_stop(self):
        rows,page=evidence("flooded")
        calls=[]
        def native(tool,**args):
            calls.append((tool,args))
            if tool=="agent.wait":
                return page
            return dict(active=tool=="agent.campaign_start")
        def predicate(*args):
            self.assertIn(("agent.campaign_cancel",{}),calls)
        with patch.object(lab,"setup"),patch.object(lab,"audit"),patch.object(lab,"emit"), \
                patch.object(lab.mq,"ctl",return_value={"last":1}),patch.object(lab.mq,"call",native), \
                patch.object(lab,"sample",side_effect=rows),patch.object(lab.time,"sleep"), \
                patch.object(lab.field_lab,"session"),patch.object(lab,"terrain"), \
                patch.object(lab.field,"expect",predicate),patch.object(lab.field,"server_items",predicate):
            self.assertEqual(lab.trial(None,"qa",lambda:False,"flooded")["drop"],"gravel")
        self.assertEqual([name for name,_ in calls],
                         ["agent.campaign_start","agent.campaign_cancel","agent.wait"])
        self.assertEqual(calls[0][1],lab.GOAL)
        self.assertFalse({"target","waypoints","observedAt","mineWhileLit"} & set(lab.GOAL))


if __name__=="__main__":
    unittest.main()
