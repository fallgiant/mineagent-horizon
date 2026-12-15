"""Simulated control replies only. No connections to a live game."""
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import fresh_end_trace as trace


class Clock:
    def __init__(self):
        self.now = 0.

    def sleep(self, delta):
        self.now += delta

    def monotonic(self):
        return self.now


class PassiveTrace(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.game = Path(root.name)
        self.path = self.game/trace.FILE
        self.clock = Clock()
        self.calls = []
        self.state = dict(dimension=trace.END,screen="playing",ticks=10)
        self.campaign = dict(dragonCycle=dict(confirmed=1,uses=1,useTick=17,phase=3),dragonPhase=3)
        self.patcher = patch.object(trace,"time",self.clock)
        self.patcher.start()
        self.addCleanup(self.patcher.stop)

    def control(self, tool,*args,timeout):
        self.assertEqual(timeout,1)
        self.calls.append(tool)
        self.clock.sleep(.01)
        before = self.clock.now < .45
        if tool=="status":
            return dict(dimension=trace.END,creative=False,screen="playing",
                        server=dict(address="local",name="test",players=["test"]),
                        ticks=10+int(self.clock.now*20), player=dict(position=[0.,64.,1.],health=20),
                        fight=dict(dragon=dict(id=45,phase=3,health=200 if before else 155,death_time=0),
                                   killed=False,alive_crystals=10, crystal_list=[dict(id=10),dict(id=0)]),
                        debug=dict(clipboard="must never be recorded"),keys=["private"])
        if tool=="blocks":
            self.assertEqual(args,(-5,59,-5,5,69,5))
            cells = [[0,65,0,"minecraft:bedrock"]]
            if before:
                cells.extend([[0,66,0,"minecraft:red_bed[facing=north,part=foot]"],
                              [0,66,-1,"minecraft:red_bed[facing=north,part=head]"]])
            return dict(blocks=cells)
        self.assertEqual(tool,"inventory")
        return dict(counts={"minecraft:blue_bed":2,"minecraft:bread":1,"minecraft:red_bed":1})

    def observer(self, enabled=True, control=None):
        with patch.dict(os.environ,{"MINEAGENT_END_TRACE":"1" if enabled else ""}):
            return trace.Observer(self.game,"world","test","epoch",0.,control or self.control)

    def record(self):
        o = self.observer()
        o.pause(self.state,self.campaign)
        o.close()
        return [json.loads(line) for line in self.path.read_text().splitlines()]

    def test_fresh_solo_read_only_bounded_and_minimal(self):
        records = self.record()
        self.assertEqual(set(self.calls),{"status","blocks","inventory"})
        self.assertLessEqual(len(self.calls),31)
        self.assertAlmostEqual(self.clock.now,1.)
        self.assertNotIn("private",self.path.read_text())
        self.assertNotIn("clipboard",self.path.read_text())
        self.assertEqual(records[2]["carriedBeds"],3)
        self.assertEqual(records[2]["reportedCrystals"],10)
        self.assertEqual(records[2]["visibleCrystals"],[0,10])
        review = trace.review(records,"world","test")
        self.assertEqual(review["status"],"recorded")
        self.assertEqual(review["nativeSnapshots"][0]["confirmed"],1)
        self.assertEqual(len(review["bedLossWithHpDrop"]),1)
        self.assertEqual(review["bedLossWithHpDrop"][0]["hpAfter"],155)
        self.assertEqual(review["visibleCrystalIds"],1)

    def test_no_observations_outside_end_or_without_opt_in(self):
        for enabled,state in [(False,self.state),(True,dict(self.state,dimension="minecraft:overworld")),
                              (True,dict(self.state,screen="dead"))]:
            o = self.observer(enabled)
            o.pause(state,self.campaign)
            o.close()
        self.assertEqual(self.calls,[])
        self.assertFalse(self.path.exists())
        self.assertEqual(self.clock.now,3.)

    def test_socket_faults_stop_only_diagnostics_and_exclude_raw_errors(self):
        def broken(*args,**kwargs):
            raise RuntimeError("private")
        o = self.observer(control=broken)
        for _ in range(4):
            o.pause(self.state,self.campaign)
        self.assertEqual(self.clock.now,4.)
        self.assertEqual(o.failures,3)
        self.assertFalse(o.enabled)
        self.assertNotIn("private",self.path.read_text())
        with self.assertRaises(ValueError):
            trace.review([json.loads(l) for l in self.path.read_text().splitlines()],"world","test")

    def test_do_not_overwrite_an_existing_sidecar(self):
        self.path.write_text("original")
        o = self.observer()
        o.pause(self.state,self.campaign)
        self.assertFalse(o.enabled)
        self.assertEqual(self.path.read_text(),"original")
        self.assertEqual(self.calls,[])

    def test_wrong_identity_gaps_unknown_blocks_or_replaced_boss_cannot_prove_a_hit(self):
        rows=self.record()
        for world,instance in [("world2","test"),("world","changed")]:
            with self.assertRaises(ValueError):
                trace.review(rows,world,instance)
        with self.assertRaises(ValueError):
            trace.review(rows[:-1],"world","test")
        i=next(i for i,r in enumerate(rows) if r.get("hpDelta")==-45)
        for changes in [dict(beds=None),dict(boss=46),dict(gapTicks=None)]:
            copy=rows.copy()
            copy[i]=dict(copy[i],**changes)
            self.assertFalse(trace.review(copy,"world","test")["bedLossWithHpDrop"])
        for r in rows[i:-1]:
            r["tick"]+=10
        rows[i]["gapTicks"]+=10
        review=trace.review(rows,"world","test")
        self.assertEqual(review["status"],"gaps")
        self.assertFalse(review["bedLossWithHpDrop"])


if __name__=="__main__":
    unittest.main()
