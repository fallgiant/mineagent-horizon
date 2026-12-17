"""Offline transcripts only. No native client or subprocess is launched."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import overnight as o


def retry(n, **changes):
    row = dict(event="campaign", seconds=20+10*n, observedTick=400+n*200, attempts=n,
               active=True, complete=False, phase="retrying", strategy="no_dry_survey_route",
               instance="mineagent-credits-1", dimension="minecraft:overworld", steps=3,
               position=[1, 60, 2], inventory={"stick": 3}, food=20, health=20, air=300,
               pickWear=[], respawns=0, lastNext={"kind":"scout", "lookFor":["stone"]},
               planSnapshot=None, previousPlanSnapshot=dict(stage="tools", block=[1,60,2], tick=400+n*200),
               lastPhase="needs_assistance", foodAnimals={}, lakeLegs=1, deepLakeLegs=0,
               freeSlots=35, dragonPhase=None, bedSupply={}, fleece={}, screen="playing",
               onGround=True, combat="idle", threats=[], inWater=False, eyeInWater=False,
               usingItem=False, blocking=False, destination=None, next=None, action=None,
               jobFailure=None, navigation=dict(state="idle", task=None, planning=False, pathLength=0))
    return dict(row, **changes)


def blocked_iron(n):
    goal = dict(kind="scout", lookFor=["iron_ore", "deepslate_iron_ore"], nearbyMatches=2,
                finishIronLoad=False, rangedSupply=True)
    row = retry(n, lastNext=goal, inventory={"minecraft:cooked_mutton": 2, "minecraft:stick": 2},
                foodAnimals={"rabbit": {"nearest": 10.49+n%23}}, lakeStalls=8, inventorySelected=5)
    plan = row["previousPlanSnapshot"]
    plan.update(stage="iron", onGround=True, inWater=False, surveyLakes=False)
    if n % 5 == 1:
        row.update(phase="mission", planSnapshot=dict(plan, tick=plan["tick"]+1), next=goal)
    return row


class HostPressure(unittest.TestCase):
    def test_between_series_waits_only_for_pending_headroom(self):
        pending = o.bounded.PendingHeadroom("reserved")
        with patch.object(o, "resources", side_effect=[pending, None]) as admission, \
                patch.object(o.time, "sleep") as delay:
            o.admit_series(lambda: False)
            delay.assert_called_once_with(5)
            self.assertEqual(admission.call_count, 2)
            admission.assert_called_with(admit=True)
        with patch.object(o, "resources", side_effect=RuntimeError("audit")), \
                patch.object(o.time, "sleep") as delay:
            self.assertRaisesRegex(RuntimeError, "audit", o.admit_series, lambda: False)
            delay.assert_not_called()

    def test_pending_wait_obeys_deadline_and_cancellation(self):
        with patch.object(o, "resources", side_effect=o.bounded.PendingHeadroom("reserved")), \
                patch.object(o.time, "monotonic", side_effect=[0, 300]), \
                patch.object(o.time, "sleep") as delay:
            self.assertRaises(o.bounded.PendingHeadroom, o.admit_series, lambda: False)
            delay.assert_not_called()
        with patch.object(o, "resources") as admission:
            self.assertRaisesRegex(RuntimeError, "Lane stopped", o.admit_series, lambda: True)
            admission.assert_not_called()


    def test_transient_pressure_only_for_active_client_with_headroom(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)/"memory"
            def report(some, full, sustained):
                path.write_text(f"some avg10={some} avg60=3.38\nfull avg10={full} avg60={sustained}\n")
            report(4.88, 3.72, 1.70)
            self.assertRaises(RuntimeError, o.bounded.pressure, path)
            o.bounded.pressure(path, running_with_reserve=True)
            report(0.05, 0.03, 2.12)
            o.bounded.pressure(path, running_with_reserve=True)
            for args in [(6, 5, 1), (13, 1, 1), (1, 2, 2), (1, 1, "nan"), (1, "nan", 1)]:
                report(*args)
                self.assertRaises(RuntimeError, o.bounded.pressure, path, running_with_reserve=True)


    def test_quiet_group_and_large_reserve_survive_only_short_host_bursts(self):
        with tempfile.TemporaryDirectory() as root:
            path = o.Path(root)/"memory"
            def report(now, long):
                path.write_text(f"some avg10={now} avg60=3 avg300=1\nfull avg10={now} avg60=2.27 avg300={long}\n")
            report(0.01, 0.1)
            self.assertTrue(o.bounded.pressure(path))
            report(0.1, 0.1)
            self.assertFalse(o.bounded.pressure(path))
            report(4.11, 0.63)
            self.assertRaises(RuntimeError, o.bounded.pressure, path, running_with_reserve=True)
            o.bounded.pressure(path, running_with_reserve=True, ample=True)
            for now, long in [(5, 0.63), (3, 2), (3, "nan")]:
                report(now, long)
                self.assertRaises(RuntimeError, o.bounded.pressure, path, running_with_reserve=True, ample=True)


class Stall(unittest.TestCase):
    def test_idle_iron_reoffers_and_distant_livestock(self):
        goal = dict(kind="scout", lookFor=["iron_ore", "deepslate_iron_ore"], nearbyMatches=0)
        for fault in ("normal", "armor", "near", "changed", "active", "route", "different_stage"):
            plateau = o.Plateau()
            for n in range(63):
                row = retry(n, lastNext=goal, foodAnimals={"chicken": {"nearest": 35+n%3}})
                plan = row["previousPlanSnapshot"]
                plan["stage"] = "armor" if fault == "armor" else "iron"
                if n % 4 == 0:
                    row.update(phase="mission", planSnapshot=dict(plan, tick=plan["tick"]+1), next=goal)
                    if n == 32:
                        if fault == "near":
                            row["foodAnimals"]["chicken"]["nearest"] = 12
                        elif fault == "changed":
                            row["planSnapshot"]["block"] = [1, 60, 3]
                        elif fault == "active":
                            row["action"] = "baritone.mine"
                        elif fault == "different_stage":
                            row["planSnapshot"]["stage"] = "armor"
                        elif fault == "route":
                            row["navigation"]["planning"] = True
                self.assertEqual(plateau.observe(row), fault in ("normal","armor") and n >= 61)

    def test_diamond_reoffers_require_an_unchanged_empty_overworld_scout(self):
        for fault in (None, "ore", "dimension", "job", "movement", "probe", "phase"):
            detector = o.Plateau()
            for n in range(63):
                r = blocked_iron(n)
                r.update(phase="retrying", next=None, planSnapshot=None)
                r["previousPlanSnapshot"]["stage"] = "eyes"
                r["foodAnimals"] = {}
                r["lastNext"].update(lookFor=["diamond_ore","deepslate_diamond_ore"], nearbyMatches=0)
                if n % 4 == 0:
                    r.update(phase="mission", next=r["lastNext"], planSnapshot=dict(r["previousPlanSnapshot"]))
                if n == 32:
                    if fault == "ore":
                        r["lastNext"]["nearbyMatches"] = 1
                    elif fault == "dimension":
                        r["dimension"] = "minecraft:the_nether"
                    elif fault == "job":
                        r["action"] = "baritone.mine"
                    elif fault == "movement":
                        r["navigation"]["planning"] = True
                    elif fault == "probe":
                        r["deepLakeProbe"] = {"decision":"descend"}
                    elif fault == "phase":
                        r["phase"] = "gathering"
                self.assertEqual(detector.observe(r), fault is None and n >= 61)

    def test_positive_matches_require_unchanged_idle_iron_retries(self):
        for fault in (None, "count", "target", "food", "route", "animal", "attempt", "selected",
                      "threat", "position", "steps", "action", "inventory", "unfed", "navigation"):
            with self.subTest(fault=fault):
                detector = o.Plateau()
                for n in range(63):
                    r = blocked_iron(n)
                    if fault == "unfed":
                        r["food"] = 15
                    if n == 31:
                        if fault == "count":
                            r["lastNext"]["nearbyMatches"] += 1
                        elif fault == "target":
                            r["lastNext"]["observedAt"] = [2,60,2]
                        elif fault == "food":
                            r["food"] = 19
                        elif fault == "route":
                            r["navigation"]["next"] = {"kind":"traverse"}
                        elif fault == "animal":
                            r["foodAnimals"]["rabbit"]["nearest"] = 4
                        elif fault == "attempt":
                            r["attempts"] = 0
                        elif fault == "selected":
                            r["inventorySelected"] += 1
                        elif fault == "threat":
                            r["threats"] = [{"type":"skeleton"}]
                        elif fault == "position":
                            r["position"][0] += 1
                        elif fault == "steps":
                            r["steps"] += 1
                        elif fault == "action":
                            r["action"] = "baritone.mine"
                        elif fault == "inventory":
                            r["inventory"]["minecraft:stick"] += 1
                        elif fault == "navigation":
                            r["navigation"]["planning"] = True
                    self.assertEqual(detector.observe(r), fault is None and n in (60, 62))

    def test_stranded_fortress_requires_inactive_crossing(self):
        goal = dict(kind="fortress", required=7)
        island = dict(attempts=0, bankVisible=False, decision="", heading=0,
                      length=0, returning=False, steps=0)
        for fault in ({}, dict(island=dict(island, steps=1)), dict(island=None),
                      dict(action="walk"), dict(threats=["ghast"]), dict(dimension="overworld"),
                      dict(island=dict(island, bankVisible=True)), dict(position=[1,61,2])):
            plateau = o.Plateau()
            for n in range(62):
                row = retry(n, phase="endgame", action="game.get_state", strategy=None,
                            dimension="minecraft:the_nether", lastNext=goal, island=island)
                plan = row["previousPlanSnapshot"]
                plan["stage"] = "eyes"
                if n % 2:
                    row.update(phase="mission", next=goal, planSnapshot=dict(plan, tick=plan["tick"]+1))
                if n == 30:
                    row.update(fault)
                self.assertEqual(plateau.observe(row), not fault and n == 60)

    def test_duration_attempts_simulation_ticks_and_sampling(self):
        for stride, tick, interval in ((1,200,10),(2,200,10),(1,50,10),(1,200,16)):
            p = o.Plateau()
            for i in range(61):
                observed = p.observe(retry(i, seconds=i*interval, attempts=i//stride,
                                           observedTick=i*tick))
                self.assertEqual(observed, i==60 and (stride,tick,interval)==(1,200,10))

    def test_ambiguous_or_progressing_resets(self):
        for changed in [dict(steps=4), dict(position=[2,60,2]), dict(inventory={}),
                        dict(health=15), dict(food=14), dict(lastNext={"kind":"forage"}),
                        dict(action="mine"), dict(phase="crafting"), dict(usingItem=True),
                        dict(threats=[{}]), dict(event="water_survey"), dict(attempts=0),
                        dict(freeSlots=34), dict(strategy="no_dry_forage_route")]:
            p = o.Plateau()
            for n in range(61):
                self.assertFalse(p.observe(retry(n, **(changed if n == 30 else {}))), changed)


class Audit(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.enterContext(patch.object(o.credits, "LAB_ROOT", self.root))
        self.enterContext(patch.object(o, "emit"))
        self.policy = dict(instance="mineagent-credits-1", version="native-7ec3f5b-aaaa",
                           seconds=3600, fast_start=True, recovery=True, agent_display=True,
                           seed=None, resume=None)
        self.path = self.root / "streak-abc" / "series.jsonl"
        self.path.parent.mkdir(mode=0o700)
        self.game = self.root / self.policy["instance"] / "run-check123"
        self.game.parent.mkdir(mode=0o700)
        self.game.mkdir(mode=0o700)
        (self.game/"client.log").touch()
        self.cfg = dict(self.policy, series=self.path.parent.name, ordinal=1, inherited=None)
        self.out = self.root / "transcript"
        self.header = dict(event="series", evidence=str(self.path))
        self.rows = [dict(policy=self.policy), dict(begin=1,game=str(self.game)), dict(failed=1)]
        name = "Credits_" + "b"*20
        self.events = [
            dict(event="launch", seconds=0, directory=str(self.game), version=self.policy["version"]),
            dict(event="creating", seconds=2, seed="123", world=name, recovery=True, fastStart=True),
            dict(event="spawn", seconds=12, world=name, inventoryStacks=0, difficulty="normal",
                 ticks=15, commands=False, bonusChest=False, dragonKilled=False, seenCredits=False,
                 playerFile=o.credits_resume.profile("Player")),
            retry(360), dict(event="shutdown", exitCode=0, seconds=3621),
            dict(event="failed", seconds=3621, ok=False, reason="RuntimeError: Timeout in retrying")]

    def write(self):
        def lines(rows):
            return "".join(json.dumps(row)+"\n" for row in rows)
        for e in self.events:
            e.setdefault("instance", self.policy["instance"])
        (self.game/"config.json").write_text(json.dumps(self.cfg))
        self.path.write_text(lines(self.rows))
        (self.game/"audit.jsonl").write_text(lines(self.events))
        self.out.write_text(lines([self.header, *self.events]))

    def verdict(self, retirement=None, code=1):
        self.write()
        return o.verdict(self.out, code, self.policy, retirement, set())["result"]

    def test_normal_timeout_and_campaign_exhaustion(self):
        self.assertEqual(self.verdict(), "timeout")
        self.events[-1]["reason"] = "RuntimeError: Campaign stopped before confirmed credits: {}"
        for phase in ("inventory_full", "attempt_limit"):
            self.events[-3].update(active=False, phase=phase)
            self.assertEqual(self.verdict(), phase)
        self.events[-3]["phase"] = "audit_error"
        self.assertRaises(RuntimeError, self.verdict)

    def test_only_authorized_plateau(self):
        self.events[3:-2] = [retry(i) for i in range(61)]
        self.events[-1]["reason"] = "KeyboardInterrupt: SIGTERM"
        receipt = (str(self.game), self.events[-3]["observedTick"])
        self.assertEqual(self.verdict(receipt), "plateau")
        self.assertRaises(RuntimeError, self.verdict)
        self.assertRaises(RuntimeError, self.verdict, (str(self.game), 42))
        self.events[10]["health"] = 19
        self.assertRaises(RuntimeError, self.verdict, receipt)

    def test_blocked_iron_audit_rejects_midstream_progress(self):
        self.events[3:-2] = [blocked_iron(i) for i in range(61)]
        self.events[-1]["reason"] = "KeyboardInterrupt: SIGTERM"
        receipt = (str(self.game), self.events[-3]["observedTick"])
        self.assertEqual(self.verdict(receipt), "plateau")
        self.events[34]["lastNext"]["nearbyMatches"] = 3
        self.assertRaises(RuntimeError, self.verdict, receipt)

    def test_failed_workers_and_changed_shutdown(self):
        for code in (0, -15, 137, 2):
            self.assertRaises(RuntimeError, self.verdict, None, code)
        for changed in (False, 1, -9):
            self.events[-2]["exitCode"] = changed
            self.assertRaises(RuntimeError, self.verdict)
        self.events[-2]["exitCode"] = 0
        self.events[-3]["seconds"] = 60
        self.assertRaises(RuntimeError, self.verdict)
        self.events[-3] = retry(360)
        for bad in ("RuntimeError: Unexpected user input", "KeyboardInterrupt: SIGINT",
                    "RuntimeError: Timeout in stopped", "ConnectionError: failed"):
            self.events[-1]["reason"] = bad
            self.assertRaises(RuntimeError, self.verdict)

    def test_changed_or_missing_evidence(self):
        self.write()
        self.out.write_text(self.out.read_text().replace('"exitCode": 0', '"exitCode": 1'))
        self.assertRaises(RuntimeError, o.verdict, self.out, 1, self.policy, None, set())
        self.cfg["seed"] = 123
        self.assertRaises(RuntimeError, self.verdict)
        self.cfg["seed"] = None
        for bad in (dict(failed=True), dict(won=1), dict(failed=2)):
            self.rows[-1] = bad
            self.assertRaises(RuntimeError, self.verdict)
        self.rows.pop()
        self.assertRaises(RuntimeError, self.verdict)

    def test_verified_win_requires_existing_audit_and_summary(self):
        self.write()
        with patch.object(o.streak, "audit", side_effect=RuntimeError("bad win")) as audit:
            self.assertRaisesRegex(RuntimeError, "bad win", self.verdict, None, 0)
            audit.assert_called_once_with(self.path)

    def test_full_summary_mixed_seed_and_prefix(self):
        games = [self.game.parent/f"run-{n:08d}" for n in (1,2,3)]
        for game in games:
            game.mkdir(mode=0o700)
            (game/"audit.jsonl").write_text('{"event":"launch"}\n')
        self.rows = [dict(policy=self.policy)]
        for i, game in enumerate(games, 1):
            self.rows.extend([dict(begin=i,game=str(game)), dict(won=i, seed=str(i))])
        self.rows.append(dict(complete=3))
        self.write()
        logs = json.dumps(self.header)+"\n" + '{"event":"launch"}\n'*3
        def verify(game, policy, series, index, seen):
            seen.add(str(index))
            return str(index)
        with patch.object(o.streak, "verify", side_effect=verify):
            for seeds in (["1","2","3"], ["1","2","4"]):
                self.out.write_text(logs + json.dumps(dict(verifiedConsecutiveCredits=3,seeds=seeds))+"\n")
                if seeds[-1]=="3":
                    self.assertEqual(o.verdict(self.out,0,self.policy,None,set())["result"], "credits")
                else:
                    self.assertRaises(RuntimeError, o.verdict,self.out,0,self.policy,None,set())
            self.cfg["ordinal"] = 2
            self.rows = self.rows[:3] + [dict(begin=2, game=str(self.game)), dict(failed=2)]
            self.write()
            self.out.write_text(logs.splitlines(keepends=True)[0]+'{"event":"launch"}\n'
                                +(self.game/"audit.jsonl").read_text())
            self.assertEqual(o.verdict(self.out,1,self.policy,None,set())["worlds"],2)
            self.rows[2]["seed"] = "3"
            self.path.write_text("".join(json.dumps(r)+"\n" for r in self.rows))
            self.assertRaises(RuntimeError, o.verdict,self.out,1,self.policy,None,set())

    def test_signal_during_worker_waits_once_and_refuses_restart(self):
        with patch.object(o, "resources"), patch.object(o.subprocess, "Popen") as popen:
            worker = popen.return_value
            worker.poll.return_value = None
            self.assertRaisesRegex(RuntimeError, "interrupted", o.run, self.policy, 2,
                                   lambda: popen.called)
            worker.terminate.assert_called_once()
            worker.wait.assert_called_once()
            popen.assert_called_once()

    def test_bounded_and_stop_at_first_verified_series(self):
        with patch.object(o,"run_one",side_effect=[dict(result="timeout"),dict(result="credits")]) as run:
            self.assertEqual(o.run(self.policy, 4, lambda:False), 0)
            self.assertEqual(run.call_count, 2)
        with patch.object(o,"run_one",return_value=dict(result="plateau")) as run:
            self.assertEqual(o.run(self.policy, 2, lambda:False), 1)
            self.assertEqual(run.call_count, 2)
            self.assertRaises(RuntimeError, o.run, self.policy, 3, lambda:True)
            self.assertEqual(run.call_count, 2)
        with patch.object(o,"run_one",side_effect=RuntimeError("audit")) as run:
            self.assertRaisesRegex(RuntimeError, "audit", o.run, self.policy, 4, lambda:False)
            run.assert_called_once()

    def test_resource_failure_prevents_launch(self):
        with patch.object(o, "resources", side_effect=RuntimeError("disk")), \
             patch.object(o.subprocess, "Popen") as popen:
            self.assertRaisesRegex(RuntimeError, "disk", o.run, self.policy, 2, lambda:False)
            popen.assert_not_called()


if __name__ == "__main__":
    unittest.main()
