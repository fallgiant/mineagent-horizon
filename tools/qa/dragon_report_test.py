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


def wrapper(cycle="one_cycle"):
    from dimension_lab_test import cycle_rows, evidence
    suite="end" if cycle=="supplied_end_win" else "cycle"
    if suite=="cycle":
        rows=cycle_rows(pre=cycle=="zero_cycle")
        rows.append(dict(event="cycle_audit",outcome=cycle,dragonKilled=True,seenCredits=True))
    else:
        rows=evidence("end")
        rows.append(dict(event="end_audit",dragonKilled=True,seenCredits=True))
    rows.append(dict(event="verdict",outcome=cycle,passed=True,version="test"))
    return [dict(row,supplied=True,creditsEligible=False,epoch="session",instance="mineagent-lab-3",suite=suite)
            for row in rows]


class Replay(unittest.TestCase):
    def test_legacy_empty_damage_is_unverified_without_changing_cycle_score(self):
        rows=wrapper()
        restored=next(row for row in rows if row["event"]=="restored")
        restored["serverDamage"]=dict(available=True,scope="setup_to_stop",records=[])
        replay=report.replay(rows)
        self.assertEqual(replay["serverDamage"],dict(available=False,reason="legacy_damage_clock_mismatch"))
        self.assertEqual(replay["corroboratedSuppliedWin"],"one_cycle")
        restored["serverDamage"]["method"]="paired_drains"
        self.assertEqual(report.replay(rows)["serverDamage"],restored["serverDamage"])

    def test_zero_and_one_and_conventional(self):
        for mode in ("zero_cycle","one_cycle","supplied_end_win"):
            rows=wrapper(mode)
            if mode!="supplied_end_win":
                frames=rows[3]["trace"]
                frames[:0]=[dict(tick=-300,hp=None,phase=None,boss=None,beds=None,dying=0)]
                frames[-2]["beds"]=[[3,64,1],[4,64,1]]
            r=report.replay(rows)
            self.assertEqual(r["corroboratedSuppliedWin"],mode)
            self.assertEqual(r["unverified"],[])
            self.assertFalse(r["creditsEligible"])
            if mode!="supplied_end_win":
                t=r["tracking"]
                self.assertEqual(t["leadingNulls"],1)
                self.assertEqual(len(t["observedPairs"]),2)
                self.assertEqual(t["lethalObservation"],"boss_zero_hp" if mode=="one_cycle" else "boss_dying_flight")

    def test_conventional_audit_is_mandatory_and_legacy_remains_readable(self):
        rows = wrapper("supplied_end_win")
        rows.pop(-2)
        r = report.replay(rows)
        self.assertTrue(r["legacyVerdict"])
        self.assertIsNone(r["corroboratedSuppliedWin"])
        self.assertEqual(r["recordedOutcome"], "supplied_end_win")
        rows[-1]["saveAuditRequired"] = True
        self.assertFalse(report.replay(rows)["legacyVerdict"])
        for delta in ({"dragonKilled":1}, {"seenCredits":False}, {"event":"cycle_audit"},
                      {"event":"minimal_audit"}, {"epoch":"other"}):
            rows = wrapper("supplied_end_win")
            rows[-2].update(delta)
            self.assertIsNone(report.replay(rows)["corroboratedSuppliedWin"])
        rows = wrapper("supplied_end_win")
        rows[-2], rows[-3] = rows[-3], rows[-2]
        self.assertIsNone(report.replay(rows)["corroboratedSuppliedWin"])

    def test_minimal_kit_has_a_distinct_saved_receipt(self):
        from dimension_lab_test import minimal_rows
        rows = wrapper("supplied_end_win")
        for row, data in zip(rows, minimal_rows()):
            row.update(data)
        rows[-1].update(outcome="supplied_minimal_end_win", minimalKit=True)
        self.assertIsNone(report.replay(rows)["corroboratedSuppliedWin"])
        rows[-2]["event"] = "minimal_audit"
        self.assertEqual(report.replay(rows)["corroboratedSuppliedWin"], "supplied_minimal_end_win")
        rows[-1]["minimalKit"] = False
        self.assertIsNone(report.replay(rows)["corroboratedSuppliedWin"])

    def test_arrival_requires_correct_bed_stock_and_dedicated_saved_audit(self):
        from dimension_lab_test import minimal_rows
        rows = wrapper("supplied_end_win")
        for row, data in zip(rows, minimal_rows()):
            row.update(data)
        rows[0]["inventory"]["white_bed"] = rows[0]["arrivalBeds"] = 1
        rows[-1].update(outcome="supplied_bed_arrival_win", minimalKit=True, arrivalBeds=1)
        self.assertIsNone(report.replay(rows)["corroboratedSuppliedWin"])
        rows[-2]["event"] = "arrival_audit"
        self.assertEqual(report.replay(rows)["corroboratedSuppliedWin"], "supplied_bed_arrival_win")
        for wrong in (True, 3, 0):
            rows[-1]["arrivalBeds"] = wrong
            self.assertIsNone(report.replay(rows)["corroboratedSuppliedWin"])

    def test_kill_without_win_and_dead_player(self):
        rows=wrapper()
        rows[1].update(hp=0,screen="dead")
        r=report.replay(rows)
        self.assertIsNone(r["corroboratedSuppliedWin"])
        self.assertEqual(r["tracking"]["lethalObservation"],"boss_zero_hp")
        self.assertTrue(r["playerDeathScreen"])
        self.assertIn("winScreen",r["unverified"])
        self.assertIn("noDeathScreen",r["unverified"])

    def test_caps_and_missing_crystals(self):
        for index,delta,raw in [(2,dict(clearedCaps=[12]),"crystal_clearance"),
                                (4,dict(crystals=["Test passed. Count: 9"]),"unverified_crystals"),
                                (4,dict(absent=[]),None)]:
            rows=wrapper()
            rows[index].update(delta)
            r=report.replay(rows)
            self.assertEqual(r["verifierOutcome"],raw)
            self.assertIsNone(r["corroboratedSuppliedWin"])

    def test_hidden_boss_gap(self):
        rows=wrapper()
        frames=rows[3]["trace"]
        for frame in frames[2:]:
            frame["tick"]+=20
        frames.insert(2,dict(tick=12,hp=None,phase=None,boss=None,dying=0,beds=None))
        r=report.replay(rows)
        self.assertEqual(r["tracking"]["gaps"],[dict(after=4,before=31,ticks=27)])
        self.assertEqual(r["verifierOutcome"],"observation_gap")
        self.assertIsNone(r["corroboratedSuppliedWin"])

    def test_reject_missing_shutdown_persistence_and_conflicts(self):
        for i,delta in [(7,dict(outcome="zero_cycle")),(6,dict(seenCredits=False)),
                        (6,dict(dragonKilled=False)),(0,dict(epoch="changed")),
                        (2,dict(creditsEligible=True)),(4,dict(instance="mineagent-lab-2")),
                        (5,dict(dimension="minecraft:the_end"))]:
            rows=wrapper()
            rows[i].update(delta)
            with self.subTest(i=i,delta=delta):
                self.assertIsNone(report.replay(rows)["corroboratedSuppliedWin"])
        for n in (1,2,3,4):
            self.assertIsNone(report.replay(wrapper()[:-n])["corroboratedSuppliedWin"])

    def test_unfinished_tail_and_no_execution(self):
        from unittest.mock import patch
        import dimension_lab
        with tempfile.TemporaryDirectory() as tmp, patch.object(dimension_lab,"run") as launch, \
                patch.object(dimension_lab,"saved_cycle") as saves:
            path=Path(tmp)/"file"
            path.write_text("".join(json.dumps(r)+"\n" for r in wrapper())+"{")
            out=report.read(path,replay_mode=True)
            self.assertIsNone(out["corroboratedSuppliedWin"])
            self.assertIn("completeRecords",out["unverified"])
            launch.assert_not_called()
            saves.assert_not_called()
