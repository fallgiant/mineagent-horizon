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
    if suite == "fortress-stairs":
        passed = ["Test passed"]
        perch = dict(id=45, pos=[10.5,116.7,.5], health=20)
        samples = [dict(event="stair", tick=8*i, hp=20, active=True, pos=pos, blaze=mob, ground=True,
                        action="baritone.goto" if i < 4 else "combat.start_entity")
                   for i,(pos,mob) in enumerate([
                       ([.5,112,.5], perch), ([1.5,113,3], perch), ([3,114.6,3], perch),
                       ([5,116,3], perch), ([7,116,1], perch),
                       ([9,116,.5], dict(perch, health=8)), ([9,116,.5], None)])]
        return [dict(event="start", epoch="session", blazeOnly=True, extraBlaze=False,
                     openField=False, kit=dict(iron_sword=1)),
                dict(event="armed", goal=dict(goal="eyes", count=10), tick=0,
                     stationary=True, pos=[.5,112,.5]), *samples,
                dict(event="stair_result", kills=passed, survivors=passed, jumps=passed,
                     terrain=[passed]*8, audit=True), restored]
    if suite == "blaze-waves":
        passed = ["Test passed"]
        samples = [dict(event="wave", tick=t, alive=[1+t//200] if t<500 and t%200<100 else [],
                        items=[], rods=int(t>=300), active=True, hp=19)
                   for t in range(0,601,40)]
        return [dict(event="start", epoch="session", blazeOnly=True, extraBlaze=False, openField=False, kit={}),
                dict(event="armed", delays=[192,384], goal=dict(goal="eyes", count=10), tick=0),
                *samples, dict(event="wave_result", kills=passed, survivors=passed, floor=passed,
                              spent=[passed,passed], picked=passed, pickupCount=1,
                              inventory=dict(blaze_rod=1), inventoryChat=["Test passed. Count: 1"], audit=True),
                restored]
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


class CycleGeometry(unittest.TestCase):
    def sample(self):
        return dict(event="sample", dragon=dict(id=289, phase=3), floor=[[0,61,-1,"minecraft:bedrock"]],
                    dragonCycle=dict(foot=[2,63,2],head=[2,63,3]),
                    observations=dict(clientTick=5322, pos=[0.26,62.,-0.91], grounded=True,
                                      aimedBlock=[2,63,2], podium=dict(fire=[[0,62,-1]])))

    def test_existing_parts_only_and_different_clocks(self):
        row = self.sample()
        combat = dict(dragonContact=dict(tick=5327, phase=5, held="private",
                      parts=[dict(id=291,pos=[2.5,63.5,2.5]),dict(id=290,pos=[5.5,67.5,3.5]),
                             dict(id=292,pos=[100,99,77]),dict(id=289,pos=[1,2,3])]))
        with patch.object(lab.end_arena,"call",side_effect=AssertionError), patch.object(
                lab.end_arena,"ctl",side_effect=AssertionError):
            row.update(lab.end_arena.cycle_parts(row["dragon"],combat))
            output=io.StringIO()
            with redirect_stdout(output):
                lab.emit(row,"cycle","epoch")
        event=json.loads(output.getvalue())
        self.assertNotIn("_cycleParts",event)
        self.assertNotIn("private",output.getvalue())
        self.assertTrue(event["supplied"])
        self.assertFalse(event["creditsEligible"])
        data=event["cycleGeometry"]
        self.assertEqual((data["contactTick"],data["statusTick"],data["contactPhase"]),(5327,5322,5))
        self.assertEqual(data["head"],dict(pos=[5.5,67.5,3.5],bedDistance=5.,vertical=4.,along=0.,across=3.))
        self.assertEqual(data["neck"]["along"],-1.)
        self.assertEqual(data["aim"],"foot")
        self.assertEqual(data["support"],"bedrock")
        self.assertTrue(data["fireAtFeet"])
        self.assertNotIn("cycleGeometry",row)

    def test_missing_ambiguous_and_malformed_parts_never_substitute_root(self):
        row=self.sample()
        part=dict(id=290,pos=[2,3,4])
        for parts in ([part,part],[dict(id=289,pos=[1,2,3])],[dict(id=290,pos=[True,1,0])],
                      [dict(id=290,pos=[0,1,float("nan")])], [part]*10, None):
            combat=dict(dragonContact=dict(tick=5327,parts=parts))
            row.update(lab.end_arena.cycle_parts(row["dragon"],combat))
            self.assertNotIn("head",lab.cycle_geometry(row))
        row["dragon"]["phase"]=4
        self.assertIsNone(lab.cycle_geometry(row))
        self.assertFalse(lab.end_arena.cycle_parts(row["dragon"],dict(dragonContact=dict(tick=5,parts=[part]))))

    def test_perch_without_planned_bed_retains_position_only(self):
        row=self.sample()
        row.update(dragonCycle={},observations={},dragon=dict(id=7,phase=6),
                   _cycleParts=dict(tick=1,head=[1,2,3]))
        data=lab.cycle_geometry(row)
        self.assertEqual(data["head"],dict(pos=[1,2,3]))
        self.assertNotIn("neck",data)
        self.assertNotIn("support",data)
        self.assertNotIn("fireAtFeet",data)
        self.assertNotIn("aim",data)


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

    def simulate(self, suite, code=0, tail=b"", cancel=False, exit_code=0, events=None, quick=False, iron=False, elevated=False, minimal=False, arrival=0, warm=False, fallback=False, mixed=False):
        client = Mock(returncode=exit_code)
        client.poll.return_value = None
        runner = Mock(returncode=code)
        runner.poll.return_value = code
        original = lab.course.NAME, lab.mq.RUN
        name = lab.END if suite in ("end", "cycle") else lab.NETHER
        paths = []

        def launch(game, folder, runtime, *, render_distance):
            self.assertEqual(render_distance, 10 if suite == "cycle" else 5)
            paths.extend([game, runtime])
            self.assertEqual((lab.course.NAME, lab.mq.RUN), (name, runtime/"horizon-mineagent"))
            return client

        def spawn(args, env, stdout, **kw):
            self.assertEqual(env["MQ_INSTANCE"], name)
            if name == lab.END and lab.os.environ.get("MINEAGENT_QA_TPS"):
                self.assertEqual(env["MINEAGENT_QA_TPS"], lab.os.environ["MINEAGENT_QA_TPS"])
            self.assertEqual(env["XDG_RUNTIME_DIR"], str(paths[1]))
            self.assertEqual(args[4:8], ["--epoch", "session", "--seconds", "90"])
            self.assertEqual(args[3].name, dict({"blaze-waves":"blaze_waves.py", "fortress-stairs":"fortress_stairs.py"}, blaze="nether_field.py", barter="barter_lab.py",
                                               bastion="barter_lab.py", end="end_arena.py", cycle="end_arena.py")[suite])
            self.assertEqual(args[8:], dict({"blaze-waves":[], "fortress-stairs":[]}, blaze=["--blaze-only"], barter=["--case", "trade"],
                                            bastion=["--case", "bastion"], end=[], cycle=["--bed-cycle"])[suite]
                             + (["--minimal-kit"] if minimal else [])
                             + (["--arrival-beds", str(arrival)] if arrival else [])
                             + (["--iron-kit"] if iron else [])
                             + (["--elevated-cycle"] if elevated else [])
                             + (["--mixed-fight"] if mixed else [])
                             + (["--warm-start"] if warm else [])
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
                        lab.subprocess.Popen.called, suite, stop_failed_cycle=quick, iron_kit=iron, elevated=elevated, minimal_kit=minimal, arrival_beds=arrival, warm_start=warm, require_fallback=fallback, require_mixed=mixed)
                guard.assert_called_with(client, name, "session")
            finally:
                stop.assert_called_once_with(runner)
                shutdown.assert_called_once_with(client, name)
                self.assertEqual(original, (lab.course.NAME, lab.mq.RUN))
                self.assertTrue(all(not path.exists() for path in paths))
                if code or tail or cancel or exit_code:
                    self.assertNotIn('"verdict"', out.getvalue())
        return [json.loads(line) for line in out.getvalue().splitlines()]

    def test_warm_cycle_scope_inputs_handoff_and_tracking(self):
        with self.assertRaisesRegex(RuntimeError, "requires --suite cycle"):
            lab.run("version", lambda: False, "end", warm_start=True)
        with patch.object(lab, "saved_cycle", return_value=dict(dragonKilled=True, seenCredits=True)):
            rows = iron_rows(True)
            for r in rows[-3]['trace']:
                r['tick'] += 401
            rows[-4]['initialInputSeq'] = 36
            rows[0]['warmStart'] = dict(inputSeq=36, seconds=19.5, samples=[
                dict(tick=230, chunks=100, hp=None, phase=None, boss=None),
                dict(tick=399, chunks=360, hp=200, phase=0, boss=51)])
            trial = self.simulate("cycle", events=rows, warm=True, iron=True)
            self.assertTrue(trial[-1]["warmStart"] and trial[-2]["warmStart"])
            self.assertEqual(trial[-1]["outcome"], "zero_cycle")
            with self.assertRaisesRegex(RuntimeError, "Unexpected warm"):
                self.simulate("cycle", events=rows, iron=True)
            with self.assertRaisesRegex(RuntimeError, "Unexpected warm"):
                self.simulate("cycle", events=iron_rows(), warm=True, iron=True)
            for change in [dict(tick=390),dict(chunks=359),dict(boss=53),dict(phase=3),dict(hp=199)]:
                last = rows[0]['warmStart']['samples'][-1]
                rows[0]['warmStart']['samples'][-1] = dict(last, **change)
                with self.assertRaises(RuntimeError):
                    lab.verify_cycle(rows, "session")
                rows[0]['warmStart']['samples'][-1] = last
            rows[-4]['initialInputSeq'] = 37
            with self.assertRaisesRegex(RuntimeError, "warm handoff"):
                lab.verify_cycle(rows, "session")
            rows[-4]['initialInputSeq'] = 36
            rows[-3]['trace'][2]['tick'] += 2
            self.assertEqual(lab.verify_cycle(rows, "session"), "observation_gap")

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

    def test_partial_beds_allow_fallback_but_never_certify_cycle(self):
        with patch.object(lab, "saved_cycle", return_value=dict(dragonKilled=True, seenCredits=True)):
            for count in (1, 3, 6):
                rows = minimal_rows()
                rows[0]["arrivalBeds"] = rows[0]["inventory"]["white_bed"] = count
                trial = self.simulate("end", events=rows, minimal=True, arrival=count)
                self.assertEqual(trial[-1]["outcome"], "supplied_bed_arrival_win")
                self.assertEqual(trial[-2]["event"], "arrival_audit")
                self.assertTrue(all(r["supplied"] and not r["creditsEligible"] for r in trial))
                with self.assertRaisesRegex(RuntimeError, "Unexpected arrival"):
                    self.simulate("end", events=rows, minimal=True)
                rows[0]["inventory"]["white_bed"] = count + 1
                with self.assertRaisesRegex(RuntimeError, "Unexpected minimal End inventory"):
                    self.simulate("end", events=rows, minimal=True, arrival=count)
            for count, minimal in ((True, True), (-1, True), (4, True), (1, False)):
                with self.assertRaisesRegex(RuntimeError, "--arrival-beds"):
                    lab.run("version", lambda: False, "end", minimal_kit=minimal, arrival_beds=count)

    def test_arrival_metrics_keep_first_sample_and_inventory_recovery(self):
        stats = {}
        add = lab.end_arena.arrival_sample
        add(stats, 0, False, 20, dict(arrow=24, white_bed=3), None)
        self.assertNotIn("firstBedHitSeconds", stats)
        add(stats, 3, True, 16, dict(arrow=24, white_bed=2), dict(confirmed=1, bossDamage=42))
        add(stats, 5, True, 18, dict(arrow=23), dict(confirmed=2, terminal=True, status="blocked"))
        add(stats, 8, True, 19, dict(arrow=24), None)
        self.assertEqual(stats, dict(minimumHealth=16, islandSeconds=3, firstBedHitSeconds=3,
            firstArrowLossSeconds=5, arrowsRemaining=24, bedsRemaining=0, confirmed=2, bossDamage=42,
            firstTerminalSeconds=5, terminalStatus="blocked"))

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

    def test_waves_audit_through_cancel_without_control_wait(self):
        waves = lab.blaze_waves
        for intrusion in (False, True):
            with patch.object(nether, "INSTANCE", lab.NETHER):
                trial = waves.Waves("session")
            trial.playing = True
            cursors = {"input-log": 57, "events": 22}
            def audit(history):
                self.assertTrue(trial.playing)
                self.assertIs(history, cursors)
                self.assertEqual(guard.call_count, 4)
                if intrusion:
                    raise RuntimeError("External input or command")
            with patch.object(trial,"guard",side_effect=[dict(ticks=t) for t in (1264,1272,1274,1277)]) as guard, \
                 patch.object(waves.time,"sleep"), patch.object(waves,"audit",side_effect=audit) as watch, \
                 patch.object(waves,"call",return_value=dict(active=False)) as call, \
                 patch.object(nether,"ticks",side_effect=AssertionError("control wait")), \
                 patch.object(waves,"ctl",side_effect=AssertionError("unexpected control")):
                if intrusion:
                    with self.assertRaisesRegex(RuntimeError, "External input"):
                        trial.cancel_audited(cursors)
                else:
                    trial.cancel_audited(cursors)
                self.assertEqual(trial.playing, intrusion)
                watch.assert_called_once()
                self.assertEqual([r.args[0] for r in call.call_args_list],
                                 ["agent.campaign_cancel", "agent.campaign_status"])

    def test_delayed_waves_with_one_campaign_and_no_live_commands(self):
        waves = lab.blaze_waves
        with patch.object(nether, "INSTANCE", lab.NETHER):
            trial = waves.Waves("session")
        trial.objectives["blaze"] = "kills"
        trial.stats["pickup"] = "picks"
        rows = evidence("blaze-waves")
        samples = iter(rows[2:-2])
        now = {}
        controls = []
        def observe(_):
            if not now:
                now.update(tick=0)
            else:
                now.update(next(samples))
            return dict(gamemode="survival", paused=False, ticks=now["tick"])
        def call(tool, **kw):
            if tool == "game.get_state":
                return dict(health=now["hp"], position=[1,112,0], dead=False,
                            inventory=[dict(item="minecraft:blaze_rod", count=now["rods"])],
                            entities=[dict(pos=[6,112,0], id=i, health=20, type="minecraft:blaze")
                                      for i in now["alive"]])
            if tool == "agent.campaign_status":
                return dict(active=True, creativeSeen=False, respawns=0, phase="endgame")
            self.assertEqual(tool,"agent.campaign_start")
            self.assertEqual(kw["stages"],[dict(goal="eyes", count=10)])
            controls.append(tool)
            return dict(active=True)
        def stop(cursors):
            trial.playing = False
            controls.append("stop")
        def command(text, dimension):
            self.assertFalse(trial.playing)
            self.assertEqual(controls, ["agent.campaign_start","stop"])
            self.assertEqual(dimension, nether.NETHER)
            return ["Test passed. Count: 1"] if "items entity" in text else ["Test passed"]
        emitted = []
        with patch.object(trial,"guard",side_effect=observe), patch.object(trial,"cancel_audited",side_effect=stop), \
             patch.object(trial,"command",side_effect=command),patch.object(waves.time,"sleep"), \
             patch.object(waves,"call",side_effect=call),patch.object(waves,"audit") as audit, \
             patch.object(waves,"counts",return_value=dict(blaze_rod=1)), \
             patch.object(waves,"ctl",return_value=dict(last=0)), \
             patch.object(waves,"emit",side_effect=lambda event,**kw: emitted.append(dict(event=event,**kw))):
            trial.fight(90)
        self.assertGreater(audit.call_count, 3)
        self.assertEqual(waves.verify([rows[0],*emitted,rows[-1]]),"three_blazes_and_rods")

    def test_waves_require_real_delays_survival_and_full_pickup(self):
        suite = "blaze-waves"
        self.assertFalse(lab.valid_duration(suite,29))
        self.assertTrue(lab.valid_duration(suite,120))
        for index, change in [(0,dict(kit={"blaze_rod":1})), (1,dict(goal={"goal":"eyes","count":1})),
                              (2,dict(alive=[1,2])), (3,dict(hp=0)), (4,dict(active=False)),
                              (6,dict(tick=999)), (-3,dict(items=[7])), (-3,dict(alive=[3])),
                              (-2,dict(kills=[])), (-2,dict(inventory={})), (-2,dict(pickupCount=0)),
                              (-2,dict(inventoryChat=["Test failed"])), (-2,dict(floor=[])),
                              (-2,dict(spent=[])), (-2,dict(audit=False)), (-2,dict(picked=[]))]:
            rows = evidence(suite)
            rows[index].update(change)
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                lab.verify(rows,suite,"session")
        rows = evidence(suite)
        for sample in rows[2:-2]:
            sample["rods"] = 0
        rows[-2].update(pickupCount=0,inventory={},inventoryChat=["Test failed"])
        with self.assertRaisesRegex(RuntimeError,"No verified rod"):
            lab.verify(rows,suite,"session")

    def test_stair_handoff_only_observes_until_cancellation(self):
        stairs = lab.fortress_stairs
        with patch.object(nether, "INSTANCE", lab.NETHER):
            trial = stairs.Stairs("session")
        trial.objectives["blaze"], trial.stats["jump"] = "kills", "jumps"
        rows = evidence("fortress-stairs")
        samples = iter(rows[2:-2])
        now, events, calls = {}, [], []
        def guard(dimension):
            self.assertEqual(dimension, nether.NETHER)
            if not now:
                now.update(rows[1])
            elif trial.playing:
                now.update(next(samples))
            else:
                now.update(tick=90)
            return dict(gamemode="survival", paused=False, ticks=now["tick"])
        def observe(tool, **kw):
            if tool == "game.get_state":
                mob = now.get("blaze")
                return dict(health=20, position=now["pos"], dead=False, onGround=True,
                            entities=[dict(mob,type="minecraft:blaze")] if mob else [])
            if tool == "agent.campaign_status":
                return dict(active=True, creativeSeen=False, respawns=0, phase="endgame",
                            lastResult=dict(action=now["action"]))
            self.assertEqual(tool, "agent.campaign_start")
            self.assertEqual(kw["stages"], [dict(goal="eyes", count=10)])
            calls.append(tool)
            return dict(active=True)
        def stop(cursors):
            trial.playing = False
            calls.append("stop")
        def command(text, dimension):
            self.assertFalse(trial.playing)
            self.assertEqual(calls, ["agent.campaign_start", "stop"])
            self.assertTrue(text.startswith(("execute if ", "execute unless ")))
            return ["Test passed"]
        with patch.object(trial,"guard",side_effect=guard), patch.object(trial,"cancel_audited",side_effect=stop), \
             patch.object(trial,"command",side_effect=command), patch.object(stairs.time,"sleep"), \
             patch.object(stairs,"call",side_effect=observe), patch.object(stairs,"audit") as audit, \
             patch.object(stairs,"ctl",return_value=dict(last=0)), \
             patch.object(stairs,"emit",side_effect=lambda event,**kw: events.append(dict(event=event,**kw))):
            trial.fight(90)
        self.assertEqual(audit.call_count, 8)
        self.assertEqual(stairs.verify([rows[0],*events,rows[-1]]), "stationary_blaze_stair_kill")

    def test_stairs_require_visible_ascent_then_server_kill(self):
        suite = "fortress-stairs"
        for index, change in [(0,dict(kit={"iron_sword":1, "bow":1})), (1,dict(stationary=False)),
                              (2,dict(pos=[1.5,112,2])), (3,dict(hp=0)), (4,dict(tick=90)),
                              (4,dict(blaze=dict(id=45,health=8,pos=[10.5,116.7,.5]))),
                              (5,dict(active=False)), (6,dict(pos=[5.5,116,2])), (6,dict(ground=False)),
                              (7,dict(blaze=None)), (7,dict(blaze=dict(id=42,health=7,pos=[10,116,1]))),
                              (-2,dict(kills=[])), (-2,dict(terrain=[])), (-2,dict(jumps=[])),
                              (-2,dict(survivors=[])), (-2,dict(audit=False))]:
            rows = evidence(suite)
            rows[index].update(change)
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                lab.verify(rows,suite,"session")
        rows = evidence(suite)
        for r in rows[3:5]:
            r["pos"][2] = .5
        with self.assertRaisesRegex(RuntimeError, "before reaching"):
            lab.verify(rows,suite,"session")

    def test_disposable_runs(self):
        for suite, outcome in dict({"blaze-waves":"three_blazes_and_rods", "fortress-stairs":"stationary_blaze_stair_kill"}, blaze="blaze_rod", barter="rng_miss", bastion="rng_miss",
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

    def test_end_acceleration_requires_measured_clock(self):
        rows = evidence("end")
        rows[0]["speed"] = dict(rate=100, multiplier=5)
        rows.insert(1, dict(rows[1]))
        for i,row in enumerate(r for r in rows if r["event"] == "sample"):
            row.update(seconds=i, gameTick=101 + 98*i)
        rows[-2]["timing"] = dict(gameTicks=i*98, gameSeconds=i*98/20, effectiveTPS=98)
        with patch.dict(lab.os.environ, MINEAGENT_QA_TPS="100"), patch.object(lab, "saved_cycle", return_value={}):
            self.assertTrue(self.simulate("end", events=rows)[-1]["passed"])
            rows[-2]["timing"]["effectiveTPS"] = 100
            with self.assertRaisesRegex(RuntimeError, "timing receipt"):
                self.simulate("end", events=rows)
            rows[1]["gameTick"] = 99999
            with self.assertRaisesRegex(RuntimeError, "speed clock"):
                self.simulate("end", events=rows)
            del rows[0]["speed"]
            with self.assertRaisesRegex(RuntimeError, "speed confirmation"):
                self.simulate("end", events=rows)

    def test_disposable_end_retention_after_shutdown_before_cleanup(self):
        for code in (0, 1):
            def retain(game):
                self.assertTrue(game.is_dir())
                self.assertTrue(lab.shutdown.called)
            with patch.object(lab, "saved_cycle", return_value={}), \
                 patch.object(lab.qa_incidents, "retain", side_effect=retain) as saved:
                if code:
                    with self.assertRaises(RuntimeError):
                        self.simulate("end", code=code)
                else:
                    self.simulate("end")
                saved.assert_called_once()
                self.assertFalse(saved.call_args.args[0].exists())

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
