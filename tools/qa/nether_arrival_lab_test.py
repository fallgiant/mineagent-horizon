"""No game control. Verify both supplied arrival orientations and failure paths."""
import unittest
from unittest.mock import patch

import nether_arrival_lab as lab


def trace(d=1):
    rows=[]
    for tick,z,cuts,eyes in [(0,1,0,0),(5,1,1,0),(10,1,2,0),(15,2,2,0),(20,3,2,14),
                             (25,2,2,14),(30,1,2,14),(35,0,2,14),(50,0,2,14),(60,0,None,14)]:
        rows.append(dict(dim=lab.OVER if cuts is None else lab.NETHER, tick=tick,
                         pos=[.5,lab.Y,d*z+.5],cuts=cuts,eyes=eyes,rock=min(2,cuts or 2) if tick else 0))
    return rows


class ArrivalEvidence(unittest.TestCase):
    def test_both_orientations(self):
        for d in (-1,1):
            cells=lab.geometry(d)
            self.assertEqual(lab.inspect(cells,d),0)
            for count in (1,2):
                del cells[0,lab.Y+count-1,d*2]
                self.assertEqual(lab.inspect(cells,d),count)
            result=lab.verify(trace(d),[20],d)
            self.assertEqual(result["cache"],14)
            self.assertEqual(result["mined"],2)
            self.assertTrue(result["naturalReturn"] and result["stagedArrival"])

    def test_only_exact_cut_accepted(self):
        for key in [(0,lab.Y-1,0),(0,lab.Y,0),(1,lab.Y,1),(0,lab.Y+2,2)]:
            cells=lab.geometry(1)
            del cells[key]
            with self.assertRaises(RuntimeError):
                lab.inspect(cells,1)
        for key,value in [((0,lab.Y,2),"air"),((0,lab.Y,3),"lava")]:
            cells=lab.geometry(1)
            cells[key]=value
            with self.assertRaises(RuntimeError):
                lab.inspect(cells,1)

    def test_must_exit_collect_and_return_in_order(self):
        for index,delta in [(0,dict(cuts=1)),(2,dict(eyes=14)),(3,dict(tick=43)),
                            (4,dict(pos=[.5,lab.Y,2.5])),(5,dict(cuts=1)),(6,dict(eyes=0)),
                            (7,dict(pos=[.5,lab.Y,1.5])),(8,dict(pos=[.5,lab.Y,1.5])),
                            (9,dict(pos=[5,lab.Y,0])),(9,dict(eyes=13))]:
            rows=trace()
            rows[index].update(delta)
            with self.subTest(index=index,delta=delta),self.assertRaises(RuntimeError):
                lab.verify(rows,[20],1)
        for transitions in ([],[10,12]):
            with self.assertRaises(RuntimeError):
                lab.verify(trace(),transitions,1)

    def test_intervention_or_unverified_change_invalidates_result(self):
        for name,event in [("events",dict(event="teleport")),("events",dict(event="user-input")),
                           ("events",dict(event="dimension",**{"from":lab.OVER,"to":lab.NETHER})),
                           ("events",dict(event="screen",to="creative")),
                           ("input-log",dict(origin="game",kind="command")),
                           ("input-log",dict(origin="external",kind="mouse")),
                           ("events",dict(event="movement",seq=5))]:
            with patch.object(lab.mq,"ctl",return_value={"events":[{"seq":1,**event}],"last":1}), \
                    self.subTest(event=event),self.assertRaises(RuntimeError):
                lab.audit({name:0},[])

    def test_no_commands_until_confirmed_stop_and_exact_statistics(self):
        runner=object.__new__(lab.Arrival)
        runner.epoch="epoch"
        runner.sign=1
        runner.proc=None
        runner.playing=False
        actions=[]
        def call(name,**args):
            actions.append(name)
            if name=="agent.campaign_start":
                self.assertEqual(args,lab.POLICY)
            return {"active":name=="agent.campaign_start"}
        def command(cmd,dim,expected):
            self.assertFalse(runner.playing)
            self.assertEqual(dim,lab.OVER)
            actions.append((cmd,expected))
        def audit(cursors,events):
            if not events:
                events.append(20)
        with patch.object(runner,"prepare"), patch.object(runner,"snapshot",side_effect=trace()), \
                patch.object(lab,"session"), patch.object(lab,"audit",side_effect=audit), \
                patch.object(runner,"command",side_effect=command), patch.object(lab,"emit"), \
                patch.object(lab.mq,"call",side_effect=call), patch.object(lab.mq,"ctl",return_value={"last":0}):
            runner.execute()
        self.assertEqual(actions[:2],["agent.campaign_start","agent.campaign_cancel"])
        for name,stat,n in lab.SCORES:
            self.assertIn((f"execute if score @s {name} matches {n}","Test passed"),actions)
        self.assertIn(("execute if items entity @s container.* ender_eye","Test passed. Count: 14"),actions)

    def test_wrong_instance_fails_before_setup(self):
        with patch("nether_field.INSTANCE","mineagent-credits-7"),self.assertRaises(RuntimeError):
            lab.Arrival(None,"bad",lambda:False,1)


if __name__=="__main__":
    unittest.main()
