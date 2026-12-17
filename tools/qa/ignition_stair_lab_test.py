"""Offline evidence tests. No Minecraft instance or control socket required."""
import unittest
from unittest.mock import patch

import ignition_stair_lab as d


def frame(dx=1):
    def p(i,h):
        return d.X+6+i*dx,d.Y+1+h,d.Z+i*(1-dx)
    cells = {p(i,h):"nether_portal" for i in (0,1) for h in range(3)}
    for i in range(-1,3):
        for h in range(-1,4):
            if (i in (-1,2)) != (h in (-1,3)):
                cells[p(i,h)]="obsidian"
    return cells


def evidence():
    start=dict(dim=d.OVER,tick=10,screen="playing",pos=d.STAIR[0],cursor=10,hp=20,
               obsidian=10,iron_ingot=1,flint=0,gravel=0,flint_and_steel=0,strategy=None)
    ascent=dict(start,tick=40,pos=d.STAIR[-1])
    found=dict(ascent,tick=70,cursor=11,flint=1)
    tool=dict(ascent,tick=100,cursor=13,flint_and_steel=1,iron_ingot=0,strategy="portal_headroom")
    placed=dict(tool,tick=480,obsidian=0)
    arrival=dict(placed,tick=600,dim=d.NETHER,pos=[4,17,40])
    data=dict(tool="crafting.craft",arguments=dict(item="minecraft:flint_and_steel"))
    events=[dict(id=11,type="block_mined",data=dict(pos=d.GRAVEL[0])),
            dict(id=12,type="mission_step_started",data=data),
            dict(id=13,type="mission_step_verified",data=data)]
    change={"event":"dimension","seq":1,"tick":599,"from":d.OVER,"to":d.NETHER}
    return [start,ascent,found,tool,placed,arrival],change,dict(d.gate(frame()),tick=480,cursor=13),events


class IgnitionStair(unittest.TestCase):
    def test_transfer_requires_same_server_epoch_and_named_live_player(self):
        state = dict(world=d.lab.WORLD, gamemode="survival", dimension=d.OVER)
        server = dict(address="local", name="CourseQA2", players=["CourseQA2"], dimension=d.NETHER)
        bridge = dict(instance=d.NAME, epoch="abc", player="", inWorld=False)
        with patch.object(d.lab, "owns_control", return_value=True), patch.object(
            d.mq, "ctl", side_effect=lambda k: state if k=="state" else dict(server=server)
        ), patch.object(d.mq, "call", return_value=bridge):
            self.assertIsNone(d.sample(None,"abc",True))
            with self.assertRaises(RuntimeError):
                d.sample(None,"changed",True)
            bridge["inWorld"]=True
            with self.assertRaises(RuntimeError):
                d.sample(None,"abc",True)
            bridge.update(inWorld=False, player="Other")
            with self.assertRaises(RuntimeError):
                d.sample(None,"abc",True)

    def test_gate_accepts_both_axes_but_not_an_arbitrary_block_count(self):
        for axis in (0,1):
            cells=frame(axis)
            self.assertEqual(len(d.gate(cells)["frame"]),10)
            for name in ("obsidian","nether_portal"):
                damaged=cells.copy()
                del damaged[next(p for p,b in cells.items() if b==name)]
                self.assertIsNone(d.gate(damaged))
                damaged[(d.X+4,d.Y,d.Z+5)]=name
                self.assertIsNone(d.gate(damaged))

    def test_first_gravel_can_drop_flint_directly_or_need_rerolls(self):
        rows,change,lit,events=evidence()
        self.assertTrue(d.verify(rows,change,lit,events)["roofWork"])
        rows[2].update(gravel=1,flint=0)
        self.assertEqual(d.verify(rows,change,lit,events)["craftEvent"],13)

    def test_missing_or_intervened_evidence_fails(self):
        for corrupt in (
            lambda r,c,l,e:r[0].update(flint=1),
            lambda r,c,l,e:r[0].update(gravel=1),
            lambda r,c,l,e:r[0].update(flint_and_steel=1),
            lambda r,c,l,e:r[0].update(obsidian=9),
            lambda r,c,l,e:r.__delitem__(slice(1,3)),
            lambda r,c,l,e:r[2].update(hp=17),
            lambda r,c,l,e:r[3].update(flint_and_steel=0),
            lambda r,c,l,e:r[-1].update(iron_ingot=1),
            lambda r,c,l,e:r[-1].update(dim=d.OVER),
            lambda r,c,l,e:e[0]["data"].update(pos=d.STAIR[0]),
            lambda r,c,l,e:e[1]["data"]["arguments"].update(item="minecraft:torch"),
            lambda r,c,l,e:e[2].update(type="mission_step_started"),
            lambda r,c,l,e:e.pop(1),
            lambda r,c,l,e:l["frame"].pop(),
            lambda r,c,l,e:l.update(cursor=12),
            lambda r,c,l,e:c.update(tick=400),
            lambda r,c,l,e:c.update(tick=700),
            lambda r,c,l,e:c.update(to=d.OVER),
        ):
            with self.subTest(line=corrupt.__code__.co_firstlineno):
                args=evidence()
                corrupt(*args)
                with self.assertRaises(RuntimeError):
                    d.verify(*args)

    def test_disallow_outside_input_discontinuities_and_multiple_transits(self):
        change=evidence()[1]
        for stream,events in (
            ("input-log",[dict(seq=1,kind="command",origin="game")]),
            ("input-log",[dict(seq=1,kind="key",origin="user")]),
            ("events",[dict(event="death",seq=1)]),
            ("events",[dict(event="teleport",seq=1)]),
            ("events",[dict(event="screen",seq=1,to="creative")]),
            ("events",[change,dict(change,seq=2)]),
            ("events",[dict(change,seq=2)]),
        ):
            with patch.object(d.mq,"ctl",return_value=dict(events=events,last=len(events))):
                with self.assertRaises(RuntimeError):
                    d.audit({stream:0},[])

    def test_trial_observes_only_after_setup_and_stops_on_transit(self):
        rows,change,lit,events=evidence()
        def ctl(stream,*args):
            self.assertIn(stream,("events","input-log"))
            crossed=stream=="events" and len(rows)==0
            return dict(events=[change] if crossed and args[-1]==0 else [],last=int(crossed))
        calls=[]
        def call(tool,**args):
            calls.append(tool)
            if tool=="agent.wait":
                return dict(epoch="test",cursor=13,truncated=False,events=events)
            return dict(active=tool=="agent.campaign_start")
        with patch.object(d,"setup"),patch.object(d,"emit"),patch.object(d.time,"sleep"), \
                patch.object(d,"sample",side_effect=lambda *a:rows.pop(0)), \
                patch.object(d.mq,"call",side_effect=call),patch.object(d.mq,"ctl",side_effect=ctl), \
                patch.object(d,"chamber",return_value=frame()):
            self.assertEqual(d.trial(None,"test")["lit"],lit)
            self.assertEqual(calls,["agent.campaign_start","agent.wait","agent.campaign_cancel"])


if __name__=="__main__":
    unittest.main()
