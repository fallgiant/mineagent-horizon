"""Offline dimension fixture checks. No clients, builds or profile access."""
from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import dimension_lab as lab
import nether_field as nether


def evidence(suite):
    restored = dict(event="restored", dimension=lab.OVERWORLD)
    if suite == "blaze":
        return [dict(event="start", epoch="session", blazeOnly=True, kit={}),
                dict(event="tick"), dict(event="exposure", minimumHealth=10, loot={"blaze_rod": 1}),
                dict(event="kill_check", mob="blaze", chat=["Test passed"]),
                dict(event="verified", item="blaze_rod", inventory={"blaze_rod": 1},
                     inventoryChat=["Test passed. Count: 1"]), restored]
    if suite == "cycle":
        return cycle_rows()
    if suite == "end":
        return [dict(event="platform", epoch="session", supplied=True, inventory={"arrow": 192}, difficulty="normal"),
                dict(event="sample", dimension="minecraft:the_end", screen="win"),
                dict(event="result", ok=True, campaign=dict(complete=True, creditsSeen=True, visitedEnd=True)),
                restored]
    case = "trade" if suite == "barter" else "bastion"
    loot = {"gravel": 8}
    return [dict(event="trial", case=case, trial=1, gold=4, supplied=True),
            dict(event="start", epoch="session", kit=dict(gold_ingot=4, blaze_powder=1)),
            dict(event="sample", health=20, inventory={"gold_ingot": 3}), dict(event="offer", spent=1),
            dict(event="receipt", delayTicks=90, loot=loot),
            dict(event="result", routed=True, spent=1, receipts=[loot], total=loot,
                 completed=False, outcome="rng_miss"), restored,
            dict(event="summary", case=case, trials=1, outcomes={"rng_miss": 1})]


def minimal_rows():
    rows = evidence("end")
    rows[0].update(minimalKit=True, bedCycle=False, inventory=dict(arrow=24, bow=1, cobblestone=64,
                   cooked_beef=2, iron_boots=1, iron_chestplate=1, iron_helmet=1, iron_leggings=1,
                   crafting_table=1, stone_axe=1, iron_pickaxe=1, shield=1, water_bucket=1))
    rows[-2]["campaign"].update(creativeSeen=False, respawns=0)
    return rows


def cycle_rows(pre=False):
    opening, win, result, restored = evidence("end")
    opening.update(bedCycle=True, inventory={"arrow":192, "white_bed":8})
    win.update(beds=4)
    report = dict(placed=4, uses=4, confirmed=4, beforePerch=4 if pre else 3,
                  firstPerch=0 if pre else 1, bossDamage=199 if pre else 200, failures=0)
    result["campaign"].update(creativeSeen=False, respawns=0, dragonCycle=report)
    result.update(clearedCaps=[])
    trace = []
    for i in range(4):
        phase = 3 if i < 3 or pre else 6
        trace.append(dict(tick=i*11, boss=51, hp=200-50*i, phase=phase, y=64, dying=0,
                          beds=[[3,64,0],[4,64,0]]))
        trace.append(dict(tick=i*11+4, boss=51, hp=150-50*i+int(i==3 and pre),
                          phase=9 if i==3 and pre else phase, y=64, dying=0, beds=[]))
    return [opening, win, result, dict(event="cycle_trace", trace=trace),
            dict(event="server_check", crystals=["Test passed. Count: 10"], absent=["Test passed"], beds=4),
            restored]


def iron_rows(pre=False):
    rows = cycle_rows(pre)
    rows[0].update(ironKit=True, inventory=dict(arrow=192, bow=1, cobblestone=128,
                   cooked_beef=48, iron_boots=1, iron_chestplate=1, iron_helmet=1,
                   iron_leggings=1, iron_pickaxe=1, iron_sword=1, shield=1, water_bucket=1,
                   white_bed=6))
    rows[1]["beds"] = rows[-2]["beds"] = 2
    return rows


class Cycle(unittest.TestCase):
    def test_iron_replay(self):
        for pre, result in ((True, "zero_cycle"), (False, "one_cycle")):
            rows = iron_rows(pre)
            self.assertEqual(lab.verify(rows, "cycle", "session"), result)
            rows[1]["beds"] = rows[-2]["beds"] = 4
            self.assertEqual(lab.verify(rows, "cycle", "session"), "conflicting_receipts")
        for extra in (dict(iron_helmet=0), dict(diamond_sword=1), dict(white_bed=8), dict(iron_pickaxe=True)):
            rows = iron_rows()
            rows[0]["inventory"].update(extra)
            with self.assertRaises(RuntimeError):
                lab.verify(rows, "cycle", "session")
        rows = iron_rows()
        del rows[0]["ironKit"]
        with self.assertRaises(RuntimeError):
            lab.verify(rows, "cycle", "session")

    def test_window(self):
        for pre, outcome in [(True, "zero_cycle"),(False, "one_cycle")]:
            self.assertEqual(lab.verify(cycle_rows(pre), "cycle", "session"), outcome)

    def test_reject_fallback_and_crystals(self):
        for delta, outcome in [(dict(confirmed=0),"normal_fallback"),(dict(failures=1),"conflicting_receipts"),
                               (dict(beforePerch=4),"conflicting_receipts")]:
            rows=cycle_rows()
            rows[2]["campaign"]["dragonCycle"].update(delta)
            self.assertEqual(lab.verify(rows,"cycle","session"),outcome)
        rows=cycle_rows()
        rows[-2]["crystals"]=["Test passed. Count: 9"]
        self.assertEqual(lab.verify(rows,"cycle","session"),"unverified_crystals")
        rows[2]["clearedCaps"]=[44]
        self.assertEqual(lab.verify(rows,"cycle","session"),"crystal_clearance")

    def test_reject_forged_success(self):
        for i,delta in [(0,dict(bedCycle=False)),(1,dict(screen="dead")),(2,dict(ok=False)),
                        (-2,dict(absent=[])),(-2,dict(beds=3)),(-1,dict(dimension="minecraft:the_end"))]:
            rows=cycle_rows()
            rows[i].update(delta)
            with self.subTest(delta=delta), self.assertRaises(RuntimeError):
                lab.verify(rows,"cycle","session")
        for index,delta in [(0,dict(hp=100)),(3,dict(boss=52)),(2,dict(beds=None)),(3,dict(beds=None)),
                            (2,dict(tick=111)),(3,dict(phase=4)),(7,dict(hp=10)),(4,dict(phase=6))]:
            rows=cycle_rows()
            rows[3]["trace"][index].update(delta)
            with self.subTest(delta=delta):
                self.assertNotIn(lab.verify(rows,"cycle","session"),("zero_cycle","one_cycle"))

    def test_server_probe(self):
        for probe in (False, True):
            arena = lab.end_arena
            crystals = ["Test passed. Count: 10"]
            calls = []
            def command(line):
                calls.append(line)
                if 'end_crystal' in line:
                    return dict(chat=[] if probe and len(calls)==1 else crystals)
                return dict(chat=["Test passed"])
            with patch.object(arena, "verify"), patch.object(arena, "cmd", side_effect=command), \
                    patch.object(arena, "guard"), patch.object(arena, "until"), patch.object(arena, "emit") as emit, \
                    patch.object(arena, "server_items") as items, patch.object(arena.time, "sleep"):
                arena.verify_crystals("session", 3)
                items.assert_called_once_with("white_bed", 3)
                emit.assert_called_once_with("server_check", crystals=crystals, absent=["Test passed"],
                                             beds=3, spectatorProbe=probe)
                self.assertIn("execute in minecraft:the_end",calls[0])
                self.assertEqual("gamemode spectator @s" in calls,probe)
                if probe:
                    self.assertEqual(calls[-1],"gamemode survival @s")

    def test_bed_witness_requires_loaded_podium(self):
        arena = lab.end_arena
        def status(tick):
            return dict(dimension=arena.END,creative=False,ticks=tick,player={"position":[1,64,0]},
                        fight=dict(dragon=dict(phase=3, id=12, health=200)))
        block = [3,64,0,"minecraft:white_bed[part=foot]"]
        stop = Mock()
        stop.is_set.side_effect=[False,False,True]
        with patch.object(arena, "ctl", side_effect=[status(1),dict(blocks=[block]),status(2),
                                                      dict(blocks=[[0,63,0,"minecraft:bedrock"],block])]):
            rows=arena.witness(stop)
            self.assertIsNone(rows[0]["beds"])
            self.assertEqual(rows[1]["beds"],[[3,64,0]])

    def test_saved_facts(self):
        with tempfile.TemporaryDirectory() as folder:
            game=Path(folder)
            root=game/"saves"/lab.course.WORLD
            player=root/"players/data/p.dat"
            fight=root/"dimensions/minecraft/the_end/data/minecraft/ender_dragon_fight.dat"
            for p in (player,fight):
                p.parent.mkdir(parents=True)
                p.touch()
            for killed,seen,mode in [(0,0,0),(0,1,0),(1,0,0),(1,1,1),(1,1,0)]:
                records={player:dict(seenCredits=seen,playerGameType=mode),fight:dict(data=dict(dragon_killed=killed))}
                with patch.object(lab.course.credits,"read_dat",side_effect=records.__getitem__):
                    for won in (False,True):
                        if killed==seen==won and not mode:
                            self.assertIs(lab.saved_cycle(game,won)["dragonKilled"],won)
                        else:
                            with self.assertRaises(RuntimeError):
                                lab.saved_cycle(game,won)


class DimensionTests(unittest.TestCase):
    def test_scope(self):
        state = dict(world="FleetLab", dimension=lab.OVERWORLD, screen="playing", gamemode="survival")
        server = dict(address="local", players=["CourseQA2"], name="CourseQA2", dimension=lab.OVERWORLD)
        bridge = dict(epoch="session", instance=lab.NETHER, player="CourseQA2", inWorld=True)
        with patch.object(lab, "owns_control", return_value=True) as owns, \
                patch.object(lab.mq, "ctl", side_effect=lambda op, **kw: state if op == "state" else dict(server=server)), \
                patch.object(lab.mq, "call", side_effect=lambda op, **kw: bridge if op.endswith("bridge_status") else dict(active=False)):
            self.assertEqual(lab.guard(None, lab.NETHER), "session")
            for obj, key, value in [(state, "world", "Credits"), (server, "players", ["CourseQA2", "other"]),
                                    (server, "address", "remote"), (server, "dimension", "other"),
                                    (bridge, "instance", lab.END), (bridge, "player", "other"),
                                    (bridge, "epoch", ""), (bridge, "epoch", "stale"), (bridge, "inWorld", False)]:
                with patch.dict(obj, {key: value}), self.assertRaises(RuntimeError):
                    lab.guard(None, lab.NETHER, "session")
            owns.return_value = False
            with self.assertRaises(RuntimeError):
                lab.guard(None, lab.NETHER)

    def test_reject_incomplete_or_conflicting_evidence(self):
        for suite in lab.SUITES:
            rows = evidence(suite)
            for bad in (rows[:-1], rows + rows, rows[::-1]):
                with self.assertRaises(RuntimeError):
                    lab.verify(bad, suite, "session")
            with self.assertRaises(RuntimeError):
                lab.verify(rows, suite, "old")
        for suite, index, change in [
                ("blaze", -2, dict(inventoryChat=["Test failed"])),
                ("blaze", -3, dict(chat=[])), ("blaze", -2, dict(inventory={"blaze_rod": 0})),
                ("barter", 4, dict(delayTicks=1)), ("barter", -3, dict(completed=True)),
                ("bastion", -3, dict(routed=False)), ("bastion", 0, dict(case="trade")),
                ("end", -3, dict(screen="playing")), ("end", -2, dict(ok=False))]:
            rows = evidence(suite)
            rows[index].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify(rows, suite, "session")
        for bad in (dict(creditsEligible=True), dict(supplied=False), dict(epoch="stale")):
            with self.assertRaises(RuntimeError):
                lab.emit(bad, "end", "session")

    def test_failed_rod_audits(self):
        zero = ["Test failed"]
        one = ["Test passed. Count: 1"]
        error = ["Unknown argument"]
        for seen, ground, rods, expected in [
                (set(), zero, [], "no_drop_observed"),
                ({41}, one, one, "missed_pickup"),
                (set(), one, one, "missed_pickup"),
                ({42}, zero, [], "unidentified_item_observed"),
                ({43}, one, zero, "unidentified_item_observed"),
                (set(), error, [], "ground_unverified")]:
            with self.subTest(expected=expected), patch.object(nether, "INSTANCE", lab.NETHER), \
                    patch.object(nether, "counts", return_value={}), redirect_stdout(io.StringIO()) as out:
                trial = nether.Trial("session", True)
                trial.command = Mock(side_effect=[ground, rods])
                with self.assertRaisesRegex(RuntimeError, expected):
                    trial.audit_missing_rod(zero, seen)
                self.assertEqual(trial.command.call_count, 2 if ground == one else 1)
                for call in trial.command.call_args_list:
                    self.assertIn("x=-12,y=111,z=-8,dx=24,dy=6,dz=16", call.args[0])
                    self.assertEqual(call.args[1], nether.NETHER)
                rows = evidence("blaze")
                rows[-4]["loot"] = {}
                rows[-2] = json.loads(out.getvalue())
                self.assertEqual(lab.blaze_diagnostic(rows, "session"), expected)
                with self.assertRaises(RuntimeError):
                    lab.verify(rows, "blaze", "session")
                with self.assertRaisesRegex(RuntimeError, expected):
                    self.simulate("blaze", code=1, events=rows)
                rows[-2]["reason"] = "forged"
                self.assertEqual(lab.blaze_diagnostic(rows, "session"), "conflicting_evidence")
        rows = evidence("blaze")
        del rows[-2]
        rows[-2]["chat"] = zero
        self.assertEqual(lab.blaze_diagnostic(rows, "session"), "kill_unconfirmed")
        self.assertEqual(lab.blaze_diagnostic(rows[:-1], "session"), "incomplete_trial")

    def test_no_audit_during_play_or_credit_for_bad_chat(self):
        with patch.object(nether, "INSTANCE", lab.NETHER):
            trial = nether.Trial("session", True)
            trial.playing = True
            with self.assertRaisesRegex(RuntimeError, "no server commands"):
                trial.audit_missing_rod([], set())
        for bad in ([], ["Test passed"], ["Test passed. Count: 1", "Unknown command"]):
            self.assertEqual(nether.rod_failure(bad, {}, [], ["Test failed"], []), "inventory_unverified")

    def simulate(self, suite, code=0, tail=b"", cancel=False, exit_code=0, events=None, quick=False, iron=False, elevated=False, minimal=False):
        client = Mock(returncode=exit_code)
        client.poll.return_value = None
        runner = Mock(returncode=code)
        runner.poll.return_value = code
        original = lab.course.NAME, lab.mq.RUN
        name = lab.END if suite in ("end", "cycle") else lab.NETHER
        paths = []

        def launch(game, folder, runtime):
            paths.extend([game, runtime])
            self.assertEqual((lab.course.NAME, lab.mq.RUN), (name, runtime/"horizon-mineagent"))
            return client

        def spawn(args, env, stdout, **kw):
            self.assertEqual(env["MQ_INSTANCE"], name)
            self.assertEqual(env["XDG_RUNTIME_DIR"], str(paths[1]))
            self.assertEqual(args[4:8], ["--epoch", "session", "--seconds", "90"])
            self.assertEqual(args[3].name, dict(blaze="nether_field.py", barter="barter_lab.py",
                                               bastion="barter_lab.py", end="end_arena.py", cycle="end_arena.py")[suite])
            self.assertEqual(args[8:], dict(blaze=["--blaze-only"], barter=["--case", "trade"],
                                            bastion=["--case", "bastion"], end=[], cycle=["--bed-cycle"])[suite]
                             + (["--minimal-kit"] if minimal else [])
                             + (["--iron-kit"] if iron else [])
                             + (["--elevated-cycle"] if elevated else [])
                             + (["--stop-failed-cycle"] if quick else []))
            stdout.write(b"".join(json.dumps(row).encode()+b"\n" for row in (events or evidence(suite)))+tail)
            stdout.flush()
            return runner

        with tempfile.TemporaryDirectory() as tmp, redirect_stdout(io.StringIO()) as out, \
                patch.multiple(lab.course, private_display=Mock(), build=Mock(), copy_world=Mock(),
                               wait_course=Mock(), launch=launch, CACHE=Path(tmp), RESOURCES=Path(tmp)), \
                patch.object(lab, "guard", return_value="session") as guard, \
                patch.object(lab, "shutdown") as shutdown, patch.object(lab, "stop") as stop, \
                patch.object(lab.subprocess, "Popen", side_effect=spawn):
            (Path(tmp)/"horizon-resources.json").touch()
            try:
                lab.run("version", lambda: cancel and guard.call_count > 0 and
                        lab.subprocess.Popen.called, suite, stop_failed_cycle=quick, iron_kit=iron, elevated=elevated, minimal_kit=minimal)
                guard.assert_called_with(client, name, "session")
            finally:
                stop.assert_called_once_with(runner)
                shutdown.assert_called_once_with(client, name)
                self.assertEqual(original, (lab.course.NAME, lab.mq.RUN))
                self.assertTrue(all(not path.exists() for path in paths))
                if code or tail or cancel or exit_code:
                    self.assertNotIn('"verdict"', out.getvalue())
        return [json.loads(line) for line in out.getvalue().splitlines()]

    def test_elevated_is_explicit_and_only_for_supplied_cycles(self):
        with self.assertRaisesRegex(RuntimeError, "requires --suite cycle"):
            lab.run("version", lambda: False, "end", elevated=True)
        with patch.object(lab, "saved_cycle", return_value={}):
            rows = iron_rows()
            rows[0]["elevatedRequested"] = True
            trial = self.simulate("cycle", events=rows, quick=True, iron=True, elevated=True)
            self.assertTrue(trial[0]["elevatedRequested"])
            with self.assertRaisesRegex(RuntimeError, "Unexpected elevated"):
                self.simulate("cycle", events=rows, iron=True)

    def test_minimal_end_scope_and_saved_receipts(self):
        with patch.object(lab.course, "build") as build:
            for suite in ("cycle", "blaze", "bastion", "barter"):
                with self.assertRaisesRegex(RuntimeError, "requires --suite end"):
                    lab.run("version", lambda: False, suite, minimal_kit=True)
            build.assert_not_called()
        with patch.object(lab, "saved_cycle", return_value=dict(dragonKilled=True, seenCredits=True)) as saved:
            trial = self.simulate("end", events=minimal_rows(), minimal=True)
            self.assertEqual([c.args[-1] for c in saved.call_args_list], [False, True])
            self.assertTrue(trial[-1]["minimalKit"])
            self.assertEqual(trial[-1]["outcome"], "supplied_minimal_end_win")
            self.assertEqual(trial[-2]["event"], "minimal_audit")
            self.assertTrue(all(r["supplied"] and not r["creditsEligible"] for r in trial))
            for minimal, rows in ((True, evidence("end")), (False, minimal_rows())):
                with self.assertRaisesRegex(RuntimeError, "Unexpected minimal kit"):
                    self.simulate("end", events=rows, minimal=minimal)

    def test_minimal_replay_rejects_changed_kit_and_survival(self):
        for change in [{"white_bed":1}, {"cooked_beef":3}, {"arrow":192}, {"bow":True},
                       {"diamond_sword":1}, {"cobblestone":63}]:
            rows = minimal_rows()
            rows[0]["inventory"].update(change)
            with self.assertRaisesRegex(RuntimeError, "Unexpected minimal End inventory"):
                lab.verify(rows, "end", "session")
        for change in [{"respawns":1}, {"creativeSeen":True}]:
            rows = minimal_rows()
            rows[-2]["campaign"].update(change)
            with self.assertRaisesRegex(RuntimeError, "Invalid minimal End trial"):
                lab.verify(rows, "end", "session")
        rows = iron_rows()
        rows[0]["minimalKit"] = True
        with self.assertRaisesRegex(RuntimeError, "Unexpected minimal cycle"):
            lab.verify(rows, "cycle", "session")

    def test_iron_scope_and_disposal(self):
        with patch.object(lab.course, "build") as build:
            for suite in ("end", "blaze", "bastion", "barter"):
                with self.assertRaisesRegex(RuntimeError, "requires --suite cycle"):
                    lab.run("version", lambda: False, suite, iron_kit=True)
            build.assert_not_called()
        with patch.object(lab, "saved_cycle", return_value={}):
            trial = self.simulate("cycle", events=iron_rows(), quick=True, iron=True)
            self.assertIs(trial[-1]["ironKit"], True)
            self.assertEqual(trial[-1]["outcome"], "one_cycle")
            self.assertTrue(all(r["supplied"] and not r["creditsEligible"] for r in trial))
            for iron, rows in ((True, cycle_rows()), (False, iron_rows())):
                with self.assertRaisesRegex(RuntimeError, "Unexpected cycle kit"):
                    self.simulate("cycle", events=rows, iron=iron)

    def test_fast_cycle_scope_and_failure_disposal(self):
        with patch.object(lab.course, "build") as build:
            for suite in ("end", "blaze", "bastion", "barter"):
                with self.assertRaisesRegex(RuntimeError, "requires --suite cycle"):
                    lab.run("version", lambda: False, suite, stop_failed_cycle=True)
            build.assert_not_called()
        with patch.object(lab, "saved_cycle", return_value={}) as audit:
            self.assertEqual(self.simulate("cycle", quick=True)[-1]["outcome"], "one_cycle")
            audit.reset_mock()
            rows = cycle_rows()
            rows[2].update(cycleFailure="blocked", stoppedEarly=True, ok=False)
            del rows[-2]  # No victory-only server probe when the runner fails.
            with self.assertRaisesRegex(RuntimeError, "unsuccessful"):
                self.simulate("cycle", events=rows, quick=True, code=1)
            self.assertEqual([c.args[1] for c in audit.call_args_list], [False])
            rows = cycle_rows()
            rows[2]["cycleFailure"] = "blocked"
            with self.assertRaisesRegex(RuntimeError, "latched"):
                self.simulate("cycle", events=rows, quick=True)

    def test_cycle_disposal(self):
        with patch.object(lab, "saved_cycle", return_value=dict(dragonKilled=True, seenCredits=True)) as audit:
            result=self.simulate("cycle")
            self.assertEqual([call.args[1] for call in audit.call_args_list],[False,True])
            self.assertEqual(result[-1]["outcome"], "one_cycle")
            self.assertTrue(all(row["supplied"] and not row["creditsEligible"] for row in result))
            for delta in (dict(exit_code=1),dict(code=1),dict(events=cycle_rows()[:-1])):
                with self.assertRaises(RuntimeError):
                    self.simulate("cycle",**delta)
            rows=cycle_rows()
            rows[2]["clearedCaps"]=[12]
            with self.assertRaisesRegex(RuntimeError,"crystal_clearance"):
                self.simulate("cycle",events=rows)

    def test_end_saved_facts_before_launch_and_after_clean_shutdown(self):
        with patch.object(lab, "saved_cycle", return_value=dict(dragonKilled=True, seenCredits=True)) as audit:
            result = self.simulate("end")
            self.assertEqual([call.args[1] for call in audit.call_args_list], [False, True])
            self.assertEqual(result[-2]["event"], "end_audit")
            self.assertTrue(result[-2]["dragonKilled"] and result[-2]["seenCredits"])
            self.assertIs(result[-1]["saveAuditRequired"], True)
            audit.reset_mock()
            with self.assertRaisesRegex(RuntimeError, "Unclean shutdown"):
                self.simulate("end", exit_code=1)
            self.assertEqual([c.args[1] for c in audit.call_args_list], [False])
        with patch.object(lab, "saved_cycle", side_effect=[{}, RuntimeError("Missing saved credits")]):
            with self.assertRaisesRegex(RuntimeError, "Missing saved credits"):
                self.simulate("end")

    def test_disposable_runs(self):
        for suite, outcome in dict(blaze="blaze_rod", barter="rng_miss", bastion="rng_miss",
                                   end="supplied_end_win").items():
            with patch.object(lab, "saved_cycle", return_value=dict(dragonKilled=True, seenCredits=True)):
                rows = self.simulate(suite)
            self.assertTrue(all(r["supplied"] and not r["creditsEligible"] and r["suite"] == suite
                                for r in rows))
            self.assertEqual(rows[-1]["outcome"], outcome)
            self.assertIs(rows[-1]["passed"], True)

    def test_eye_requires_pearl_receipt_and_crafted_inventory(self):
        rows = evidence("barter")
        rows[4]["loot"] = {"ender_pearl": 3}
        rows[-3].update(completed=True, outcome="eye", receipts=[rows[4]["loot"]], total=rows[4]["loot"])
        rows[-1]["outcomes"] = {"eye": 1}
        with self.assertRaises(RuntimeError):
            lab.verify(rows, "barter", "session")
        rows[2]["inventory"]["ender_eye"] = 1
        self.assertEqual(lab.verify(rows, "barter", "session"), "eye")

    def test_failure_cleanup(self):
        for kwargs in (dict(code=1), dict(tail=b"{"), dict(cancel=True), dict(exit_code=1)):
            with patch.object(lab, "saved_cycle", return_value={}), self.assertRaises(RuntimeError):
                self.simulate("end", **kwargs)

    def test_extended_ordinary_end_passes_duration_and_waits_for_receipts(self):
        # The first event arrives beyond the old 1200 + 240 runner deadline.
        # No client, world, display or builds are needed for this replay.
        proc = Mock()
        proc.poll.return_value = None
        runner = Mock(returncode=0)
        runner.poll.return_value = 0

        def spawn(args, stdout, **kwargs):
            self.assertEqual(args[4:], ["--epoch", "session", "--seconds", "1800"])
            stdout.write(b"".join(json.dumps(row).encode() + b"\n" for row in evidence("end")))
            stdout.flush()
            return runner

        for elapsed in (1799, 2040):
            with patch.object(lab.course, "CACHE", Path.cwd()), patch.object(lab, "guard"), \
                    patch.object(lab, "emit"), patch.object(lab, "stop") as stop, \
                    patch.object(lab.subprocess, "Popen", side_effect=spawn), \
                    patch.object(lab.time, "monotonic", side_effect=[0, elapsed, elapsed]):
                if elapsed == 2040:
                    with self.assertRaisesRegex(RuntimeError, "timed out"):
                        lab.run_suite(proc, Path.cwd(), lambda: False, "end", 1800, "session")
                else:
                    lab.run_suite(proc, Path.cwd(), lambda: False, "end", 1800, "session")
                stop.assert_called_once_with(runner)

    def test_reject_unknown_suite_or_timeout(self):
        self.assertTrue(lab.valid_duration("end", 1200))
        self.assertTrue(lab.valid_duration("end", 181))
        self.assertTrue(lab.valid_duration("end", 1800))
        self.assertTrue(lab.valid_duration("cycle", 1200))
        for suite, seconds in (("../invalid", 90), ("end", 1801), ("cycle", 1201), ("blaze", 14),
                               ("barter", 181), ("bastion", 181), ("end", 90.0)):
            with self.assertRaisesRegex(RuntimeError, "Invalid trial"):
                lab.run("version", lambda: False, suite, seconds)


if __name__ == "__main__":
    unittest.main()
