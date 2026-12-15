"""Offline replays. No client or server dependencies."""
import json
from pathlib import Path
import tempfile
import unittest

import dragon_report as report


def sample(t, x=30, hp=20, boss=200, phase=0, arrows=192, beds=8, cycle="staging", goal=20):
    return dict(event="sample", seconds=t, pos=[x,64,0], hp=hp,
                screen="playing" if hp else "dead", dimension="minecraft:the_end",
                last=dict(action="baritone.goto", reply=dict(goal=dict(pos=[goal,64,0]))),
                arrows=arrows, beds=beds, dragonCycle=dict(status=cycle),
                dragon=dict(id=2, phase=phase, health=boss))


def trace(*samples):
    return [dict(event="platform", epoch="a", supplied=True, inventory=dict(arrow=192, white_bed=8)),
            *samples]


class Diagnostics(unittest.TestCase):
    def test_stationary_attack_and_death(self):
        r=report.summarize(trace(sample(0),sample(1),sample(2,arrows=191),sample(3,hp=15,arrows=191),
                                 sample(4,hp=11,arrows=191),sample(5,hp=0,arrows=0,beds=0)))
        self.assertEqual(r["stock"]["arrows"]["decreases"],1)
        self.assertEqual(r["stock"]["beds"]["decreases"],0)
        self.assertEqual(r["route"]["longest"]["stationary"]["seconds"],4)
        self.assertEqual(r["route"]["longest"]["inactive"]["seconds"],2)
        self.assertEqual(r["player"]["observedLoss"],20)
        self.assertEqual([d["amount"] for d in r["player"]["damageIntervals"]],[5,4,11])
        self.assertIsNone(r["recorded"]["verdict"])

    def test_windows_and_healing(self):
        r=report.summarize(trace(sample(1,x=40),sample(2,x=8,phase=3),sample(3,x=6,phase=5,boss=150,hp=11),
                                 sample(4,x=7,phase=7,boss=152,hp=14,beds=7,cycle="unsafe")))
        self.assertEqual(r["route"]["firstSeconds"]["within10"],2)
        self.assertEqual(r["route"]["outwardBlocks"],1)
        self.assertEqual(r["route"]["closest"]["seconds"],3)
        self.assertEqual(r["player"]["observedHealing"],3)
        self.assertEqual(r["boss"]["observedHealing"],2)
        self.assertEqual(r["boss"]["observedLoss"],50)
        self.assertEqual(r["stock"]["beds"]["decreases"],1)
        self.assertEqual([v["window"] for v in r["boss"]["windows"]],["landing","perch"])
        self.assertEqual(r["boss"]["windows"][1]["duration"],1)
        self.assertIn("unsafe_cycle",[w["reason"] for w in r["player"]["riskWindows"]])

    def test_healing_and_counter_reset(self):
        rows=trace(sample(1,hp=15),sample(2,hp=18),sample(3,hp=20),sample(4,hp=0,beds=0))
        rows[-2]["dragonCycle"]["uses"]=2
        rows[-1]["dragonCycle"]["uses"]=0
        r=report.summarize(rows)
        self.assertEqual(r["beds"]["peakReported"]["uses"],2)
        self.assertNotIn("inactive",r["route"]["longest"])

    def test_gap_and_despawn(self):
        rows=trace(sample(1),sample(2),sample(30,hp=10,boss=12,arrows=11),sample(31,hp=10,boss=8,arrows=11))
        rows[-1]["dragon"]["id"]=3
        r=report.summarize(rows)
        self.assertEqual(r["sampleGaps"],[[2,30]])
        self.assertEqual(r["route"]["longest"]["inactive"]["seconds"],1)
        self.assertEqual(r["boss"]["observedLoss"],0)
        self.assertEqual(r["player"]["observedLoss"],0)
        self.assertEqual(r["stock"]["arrows"]["decreases"],0)

    def test_separate_witness_ticks_and_recorded_result(self):
        fast=[dict(tick=800,phase=3,boss=1,hp=200,beds=[[1,2,3],[1,2,4]]),
              dict(tick=804,phase=3,boss=1,hp=160,beds=[])]
        r=report.summarize(trace(sample(1),dict(event="result",ok=False,seconds=2),
                                 dict(event="cycle_trace",trace=fast),dict(event="restored")))
        self.assertEqual(r["elapsedSeconds"],2)
        self.assertEqual(r["boss"]["observedLoss"],0)
        self.assertEqual(r["witness"]["observedLoss"],40)
        self.assertEqual(r["witness"]["windows"][0]["duration"],4)
        self.assertEqual(r["witness"]["bedSightings"][0]["start"],800)
        self.assertIs(r["recorded"]["result"],False)
        self.assertIsNone(r["recorded"]["verdict"])

    def test_repeated_goals_exclude_duplicate_polls(self):
        r=report.summarize(trace(sample(0),sample(1),sample(2,goal=11),sample(3)))
        self.assertEqual(r["route"]["repeatedGoals"],[dict(goal=[20,64,0],started=[0,3])])

    def test_legacy_and_partial_line(self):
        rows=trace(sample(0))
        for key in ["beds","dragonCycle","dragon"]:
            del rows[-1][key]
        with tempfile.TemporaryDirectory() as tmp:
            path=Path(tmp)/"input"
            path.write_text("".join(json.dumps(r)+"\n" for r in rows)+"{")
            r=report.read(path)
            self.assertTrue(r["partialTail"])
            self.assertEqual(r["boss"]["observations"],0)
            path.write_text(path.read_text()+"\n")
            with self.assertRaises(ValueError):
                report.read(path)

    def test_reject_mixed_and_reversed(self):
        for other in [dict(epoch="b"),dict(creditsEligible=True),dict(seconds=0),
                      dict(seconds=float("nan")),dict(dimension="minecraft:overworld")]:
            with self.subTest(other=other),self.assertRaises(ValueError):
                report.summarize(trace(sample(1),dict(sample(2),**other)))
