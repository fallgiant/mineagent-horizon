"""Evidence and no-steering tests, no game required."""
import unittest
from unittest.mock import patch

import hungry_return_lab as h


def fixture():
    events = [dict(id=21,type="campaign_started"),
              dict(id=22,type="campaign_checkpoint",data=dict(stage=0,goal="portal",dimension=h.NETHER))]
    rows=[]
    for tick in range(0,361,10):
        dim = h.NETHER if 100<=tick<360 else h.OVER
        z = 4 if tick==0 else 2 if 110<=tick<270 else 0
        rows.append(dict(tick=tick,dim=dim,pos=[0,h.Y,z],food=18-min(tick//60,4),
                         inventory={},effect=max(280-tick,0),hp=20,stage=int(tick>=110),
                         cursor=20+int(tick>0)+int(tick>=110),
                         strategy="return_for_food" if 250<=tick<360 else None))
    return rows,[5,9],events


class HungryReturn(unittest.TestCase):
    def test_paired_transit(self):
        proof=h.verify(*fixture())
        self.assertEqual((proof["entryTick"],proof["foodReturnTick"],proof["returnTick"]),(100,250,360))

    def test_failed_evidence(self):
        for fault in ("no_food_return","hurt","food","restock","wrong_dimension","jump","late",
                      "restart","missing","extra","stuck","effect","stage","no_exit","gap"):
            rows,changes,events=fixture()
            if fault=="no_food_return":
                for r in rows: r["strategy"]=None
            elif fault=="hurt": rows[4]["hp"]=18
            elif fault=="food": rows[23]["strategy"]="return_for_food"
            elif fault=="restock": rows[25]["inventory"]={"bread":1}
            elif fault=="wrong_dimension": rows[29]["dim"]=h.OVER
            elif fault=="jump": rows[23]["pos"]=[99,h.Y,2]
            elif fault=="late": rows[-1]["pos"]=[0,h.Y,1]
            elif fault=="restart": events[1]["type"]="campaign_started"
            elif fault=="missing": events.pop()
            elif fault=="extra": changes.append(13)
            elif fault=="stuck": rows[-2]["pos"]=[0,h.Y,1]
            elif fault=="effect": rows[27]["effect"]=300
            elif fault=="stage": rows[23]["stage"]=0
            elif fault=="no_exit":
                for r in rows[10:]: r["pos"]=[0,h.Y,0]
            elif fault=="gap": del rows[6:10]
            with self.subTest(fault=fault),self.assertRaises(RuntimeError):
                h.verify(rows,changes,events)

    def test_no_commands_or_intervention_in_either_dimension(self):
        changes=[]
        cursors={"events":0,"input-log":0}
        for start,end in h.TRIP:
            def ctl(key,_,since):
                if key=="events":
                    return dict(last=since+1,events=[{"seq":since+1,"event":"dimension","from":start,"to":end}])
                return dict(last=since,events=[])
            with patch.object(h.mq,"ctl",side_effect=ctl):
                h.audit(cursors,changes,itinerary=h.TRIP)
        self.assertEqual(changes,[1,2])
        for stream,event in [("events",{"event":"dimension","from":h.OVER,"to":h.NETHER}),
                             ("events",dict(event="teleport")),("events",dict(event="user-input")),
                             ("input-log",dict(origin="game",kind="command")),
                             ("input-log",dict(origin="external",kind="move"))]:
            with self.subTest(event=event),patch.object(h.mq,"ctl",return_value=dict(last=1,events=[
                    dict(event,seq=1)])),self.assertRaises(RuntimeError):
                h.audit({stream:0},changes,itinerary=h.TRIP)

    def test_only_one_start_and_cancellation_around_read_only_polling(self):
        runner=object.__new__(h.Hungry)
        runner.epoch="epoch"
        runner.proc=None
        runner.playing=False
        rows,changes,events=fixture()
        calls=[]
        def sample(running):
            self.assertEqual(runner.playing,running)
            return rows.pop(0)
        def call(tool,**args):
            calls.append(tool)
            if tool=="agent.campaign_start":
                self.assertEqual(args,h.POLICY)
                return dict(active=True)
            if tool=="agent.wait":
                return dict(epoch="epoch",truncated=False,cursor=22,events=events)
            self.assertEqual(tool,"agent.campaign_cancel")
            return dict(active=False)
        def audit(cursors,out,itinerary):
            self.assertEqual(itinerary,h.TRIP)
            if not rows:
                out[:]=changes
        with patch.object(runner,"prepare"), patch.object(runner,"sample",side_effect=sample), \
             patch.object(h.mq,"call",side_effect=call),patch.object(h.mq,"ctl",return_value=dict(last=0)), \
             patch.object(h,"audit",side_effect=audit),patch.object(h.time,"sleep"),patch.object(h,"emit"), \
             patch.object(h,"session"),patch.object(h,"aperture",return_value={"gate":h.GATE}), \
             patch.object(h,"scan"),patch.object(h,"server_food"),patch.object(h.field,"inventory"):
            runner.execute()
        self.assertEqual(calls,["agent.campaign_start","agent.wait","agent.campaign_cancel"])
        self.assertFalse(runner.playing)


if __name__=="__main__":
    unittest.main()
