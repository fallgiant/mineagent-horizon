"""Synthetic local audits only. No client access."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import survival_report as report

BUILD = "native-7ec3f5b-abc111"
INSTANCE = "mineagent-credits-1"
PLAYER = report.resume.profile("Player")


class Comparison(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        persisted = patch.object(report.credits, "persisted", return_value=dict(
            ticks=1020, difficulty="normal", playerFile=PLAYER))
        self.persisted = persisted.start()
        self.addCleanup(persisted.stop)

    def trial(self, n, seed, version=BUILD, budget=1800):
        game = self.root/INSTANCE/f"run-{n:08d}"
        world = f"Credits_{n:020x}"
        (game/"saves"/world).mkdir(parents=True)
        config = dict(instance=INSTANCE, version=version, seed=seed, seconds=budget)
        (game/"config.json").write_text(json.dumps(config))
        evidence = dict(world=world, playerFile=PLAYER, difficulty="normal",
                        commands=False, bonusChest=False)
        events = [
            dict(event="launch", version=version, directory=str(game)),
            dict(event="creating", world=world, seed=str(seed)),
            dict(event="spawn", inventoryStacks=0, ticks=65, dragonKilled=False,
                 seenCredits=False, **evidence),
            dict(event="campaign", steps=1, phase="gathering", inventory={"minecraft:shield":1}),
            dict(event="campaign", steps=1, phase="gathering", inventory={"minecraft:shield":1}),
            dict(event="dimension", dimension=report.credits.END),
            dict(event="credits", seed=str(seed), ok=True, screen="win", respawns=0, recovery=False,
                 inputSeq=9, eventSeq=33, inventoryStacks=4, ticks=1000, seenCredits=True,
                 dragonKilled=True, **evidence),
            dict(event="shutdown", exitCode=0)]
        for t, row in enumerate(events):
            row.update(seconds=10*t, instance=INSTANCE)
        path = game/"audit.jsonl"
        self.write(path,events)
        return path,events

    def write(self,path,events):
        path.write_text("".join(json.dumps(row)+"\n" for row in events))

    def test_two_seeds_same_build_verified_saves(self):
        self.trial(1,15)
        self.trial(2,16)
        data=report.report(self.root,include_runs=True)
        self.assertTrue(data["repeatedFreshWins"]["passed"])
        self.assertEqual(self.persisted.call_count,2)
        self.assertEqual(data["fresh"]["milestones"]["credits"],dict(observed=2,medianSeconds=40))
        self.assertEqual(data["fresh"]["longestStepPlateauSeconds"],10)
        self.assertEqual(data["runs"][0]["last"]["inventory"],{"minecraft:shield":1})

    def test_repeated_world_seed_mixed_build_or_budget_do_not_count(self):
        self.trial(1,15)
        self.trial(2,15)
        self.assertFalse(report.report(self.root)["repeatedFreshWins"]["passed"])
        self.trial(3,16,version="native-7ec3f5b-999")
        self.assertFalse(report.report(self.root)["repeatedFreshWins"]["passed"])
        self.trial(4,17,budget=300)
        self.assertFalse(report.report(self.root,version=BUILD)["repeatedFreshWins"]["passed"])

    def test_portal_receipts_only_between_spawn_and_credits(self):
        path, events = self.trial(1,15)
        rows = [dict(event=k, seconds=31+i, instance=INSTANCE,
                     trace=dict(sequence=i+1,outcome="observed"))
                for i,k in enumerate(("compact_cast","water_survey","lava_survey"))]
        self.write(path,events[:4]+rows+events[4:])
        self.assertEqual(report.attempt(path)["result"],"credits")
        self.persisted.assert_called_once()
        for bad in (dict(rows[0],trace={"tick":12}),dict(rows[1],trace={}),
                    dict(rows[2],instance="other"),dict(rows[0],event="command"),
                    dict(rows[2],command="give"),dict(rows[1],trace=dict(sequence=True,outcome="ok"))):
            self.write(path,events[:4]+[bad]+events[4:])
            self.assertNotEqual(report.attempt(path)["result"],"credits",bad)
        for bad_order in (events[:3]+rows+events[5:],
                          events[:2]+[dict(rows[1],seconds=19)]+events[2:],
                          events[:-1]+[dict(rows[2],seconds=62)]+events[-1:]):
            self.write(path,bad_order)
            self.assertNotEqual(report.attempt(path)["result"],"credits")
        self.persisted.assert_called_once()

    def test_winning_markers_alone_and_interrupted_runs_are_not_wins(self):
        path,events=self.trial(1,15)
        for i, values in [(0,dict(version=BUILD+"2")), (1,dict(seed="015")), (2,dict(commands=True)),
                          (3,dict(screen="creative")), (4,dict(seconds=8)), (6,dict(eventSeq=0)),
                          (6,dict(respawns=1)), (7,dict(exitCode=False))]:
            changed=events.copy()
            changed[i]=dict(changed[i],**values)
            self.write(path,changed)
            with self.subTest(i=i,values=values):
                self.assertNotEqual(report.attempt(path)["result"],"credits")
        self.write(path,events)
        self.persisted.side_effect=RuntimeError("No dragon evidence")
        self.assertEqual(report.attempt(path)["result"],"unverified")
        self.write(path,events+[dict(event="failed",seconds=71,reason="KeyboardInterrupt: SIGTERM")])
        self.assertEqual(report.attempt(path)["result"],"interrupted")
        path.write_text("{")
        self.assertEqual(report.attempt(path)["result"],"invalid")

    def test_resumed_win_is_separate_and_requires_intact_previous_link(self):
        original, events = self.trial(1,15)
        game = original.parent
        self.write(original, events[:5] + [events[-1],dict(
            event="failed",seconds=71,instance=INSTANCE,reason="KeyboardInterrupt: SIGTERM")])
        (game/"client.log").write_text("original")
        folder = game/"resumes"/"0001"
        folder.mkdir(parents=True)
        path = folder/"audit.jsonl"
        owner = report.resume.profile("CreditsQA1")
        config = json.loads((game/"config.json").read_bytes())
        config.update(seed=None,resume=str(game), inherited=dict(
            world=events[1]["world"], seed=15, ownerFile=owner, used=0))
        (folder/"config.json").write_text(json.dumps(config))
        previous = {k:report.resume.digest(game/k) for k in ("audit.jsonl","client.log","config.json")}
        events[0].update(event="resume_launch",attempt=1,evidence=str(folder),previous=previous)
        events[1].update(event="resuming",priorRespawns=0)
        events[2].update(event="resume_start",inventoryStacks=1,profile=owner,
                         dimension=report.credits.OVERWORLD)
        events[-2].update(event="resumed_credits",profile=owner)
        self.write(path,events)
        data = report.report(self.root)
        self.assertEqual(data["resumed"]["results"], {"resumed_credits":1})
        self.assertEqual(data["repeatedFreshWins"]["verifiedAttempts"],0)
        (game/"client.log").write_text("changed")
        self.assertEqual(report.attempt(path)["result"],"unverified")

    def test_resume_baseline_is_not_new_progress(self):
        original,events=self.trial(1,15)
        path=original.parent/"resumes"/"0001"/"audit.jsonl"
        path.parent.mkdir(parents=True)
        (path.parent/"config.json").write_text((original.parent/"config.json").read_text())
        events[0]["event"]="resume_launch"
        events[1]["event"]="resuming"
        events[2].update(event="resume_start",inventoryStacks=1,dimension=report.credits.OVERWORLD)
        events[4]["inventory"]["minecraft:iron_ingot"]=1
        self.write(path,events[:6])
        row = report.attempt(path)
        self.assertIn("shield",row["baseline"])
        self.assertNotIn("shield",row["milestones"])
        self.assertEqual(row["milestones"]["iron_ingot"],20)
        self.assertEqual(report.report(self.root)["resumed"]["attempts"],1)
        self.assertFalse(report.report(self.root)["repeatedFreshWins"]["passed"])


if __name__=="__main__":
    unittest.main()
