"""Offline evidence classification. Synthetic records never stand in for actual saves."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import fresh_end_report as report


def trace(phases=()):
    rows = [dict(event="dimension", dimension=report.credits.END)]
    for i,phase in enumerate([None,*phases]):
        before = 200-40*(i-1) if i else None
        cycle = dict(uses=i, placed=i, confirmed=i, beforePerch=phases[:i].count(3),
                     firstPerch=i-phases[:i].count(3), useTick=i*20, phase=phase,
                     perchSeen=any(p in (5,6,7) for p in phases[:i]), terminal=False,
                     failures=0,bossBefore=before, bossAfter=before-40 if i else None,
                     bossDamage=40*i, status="verified_hit" if i else "idle")
        rows.append(dict(event="campaign", dimension=report.credits.END, active=True,
                         action="combat.start_entity" if not phases else "game.get_state",
                         lastNext={"kind":"dragon"}, dragonCycle=cycle, dragonPhase=phase or 0))
    rows.append(dict(rows[-1],dragonPhase=9,dragonCycle=dict(rows[-1]["dragonCycle"],terminal=True)))
    return rows


class Evidence(unittest.TestCase):
    def test_fresh_conventional_requires_positive_combat_and_death_evidence(self):
        rows = trace()
        self.assertEqual(report.classify(rows,True)["method"],"conventional")
        self.assertEqual(report.classify(rows,False)["method"],"unclassified")
        for mutation in ("phase","action","telemetry","dimension","death","bed"):
            events = trace()
            if mutation=="phase":
                events[-1]["dragonPhase"]=None
            if mutation=="action":
                for r in events[1:]:
                    r["action"]="player.eat"
            if mutation=="telemetry":
                events[-1].pop("dragonCycle")
            if mutation=="dimension":
                events.append(events[0])
            if mutation=="death":
                events.append(dict(event="death"))
            if mutation=="bed":
                events[-1]["dragonCycle"]["placed"]=1
            self.assertEqual(report.classify(events,True)["method"],"unclassified",mutation)

    def test_phase_candidates_do_not_claim_server_receipts(self):
        for phases,expected in [([3]*5,"zero_cycle"),([3,3,3,6,7],"one_cycle")]:
            result=report.classify(trace(phases),True)
            self.assertEqual(result["nativeCandidate"],expected)
            self.assertEqual(result["method"],"unclassified")
            self.assertIsNone(result["serverHitReceipts"])
            self.assertTrue(result["verifiedFreshWin"])

    def test_post_cycle_combat_is_separate_from_a_successful_first_window(self):
        events = trace([3,6])
        events.insert(-1, dict(events[-1], action="combat.start_entity", dragonPhase=0))
        result=report.classify(events,True)
        self.assertEqual(result["nativeCandidate"],"conventional_fallback")
        self.assertEqual(result["method"],"unclassified")

    def test_missing_and_conflicting_hits_never_determine_method(self):
        for case in ("gap","takeoff","crystal","damage","phase","timing","reset","not_lethal"):
            events=trace([3]*5)
            if case=="gap":
                del events[3]
            if case=="takeoff":
                events[2]["dragonPhase"]=4
            if case=="crystal":
                events[3]["dragonCycle"]["crystalRequest"]={"attempt":1}
            if case=="damage":
                events[4]["dragonCycle"]["bossAfter"]=70
            if case=="phase":
                events[4]["dragonPhase"]=5
            if case=="timing":
                events[4]["dragonCycle"]["useTick"]=47
            if case=="reset":
                events[-1]["dragonCycle"]=trace()[-1]["dragonCycle"]
            if case=="not_lethal":
                del events[-2:]
                events.append(dict(events[-1],dragonPhase=9))
            r=report.classify(events,True)
            self.assertEqual(r["method"],"unclassified",case)
            self.assertIsNone(r["nativeCandidate"],case)

    def test_partial_series_always_reverifies_a_win_from_the_registered_world(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            game = root/"mineagent-credits-1"/"run-1234abcd"
            path = root/"streak-1234abcd"/"series.jsonl"
            game.mkdir(parents=True)
            path.parent.mkdir()
            policy = dict(instance=game.parent.name,version="native-7ec3f5b-fed",seconds=500,
                          agent_display=True,fast_start=True,recovery=True,seed=None,resume=None)
            events = trace()
            (game/"audit.jsonl").write_text("".join(json.dumps(e)+"\n" for e in events))
            journal=[dict(policy=policy),dict(begin=1,game=str(game))]
            def save():
                path.write_text("".join(json.dumps(r)+"\n" for r in journal))
            save()
            with patch.object(report.credits,"LAB_ROOT",root):
                self.assertEqual(report.report(path)["verifiedWins"],0)
                journal.append(dict(won=1,seed="9"))
                save()
                with self.assertRaises((OSError,RuntimeError)):
                    report.report(path)
                def verified(game,policy,series,n,seen):
                    seen.add("9")
                    return "9"
                with patch.object(report.streak,"verify",side_effect=verified):
                    result = report.report(path)
                    self.assertEqual(result["verifiedWins"],1)
                    self.assertFalse(result["complete"])
                    self.assertEqual(result["attempts"][0]["method"],"conventional")
                    journal.append(dict(complete=3))
                    save()
                    with self.assertRaises(RuntimeError):
                        report.report(path)


if __name__=="__main__":
    unittest.main()
