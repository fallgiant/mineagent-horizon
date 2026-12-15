"""Offline eye benchmark tests. No client, control socket or existing saves."""
from argparse import Namespace
from copy import deepcopy
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import eye_lab as lab


CHAT = "The nearest minecraft:stronghold is at [-100, ~, 333] (347 blocks away)"


class EyeTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.game = Path(tmp.name)
        (self.game/"saves"/lab.WORLD).mkdir(parents=True)
        self.level = dict(LevelName=lab.WORLD, Version=dict(Name="26.3"), allowCommands=1)
        self.generator = dict(type="minecraft:noise", settings=lab.OVERWORLD)
        self.settings = dict(seed=42, generate_structures=1, bonus_chest=0,
                             dimensions={lab.OVERWORLD: dict(generator=self.generator)})
        self.trial = lab.Trial(Mock(), self.game, 42)
        self.trial.guard = Mock(return_value=dict(gamemode="survival"))
        self.events = []
        self.records = []
        self.trial.control = Mock(side_effect=self.control)
        self.trial.native = Mock(side_effect=self.native)
        self.active = self.stuck = False
        self.ids = iter([(7, 0), (7, 4), (8, 0), (8, 5)])
        self.data = dict(readings=2, target=[-97, 337], uncertainty=8.5)
        self.frame = 0
        for obj, key, func in [
            (lab, "read_dat", lambda path: {"Data": self.level, "data": self.settings}),
            (lab, "emit", self.record),
            (lab.time, "sleep", lambda _: None),
        ]:
            p = patch.object(obj, key, side_effect=func)
            p.start()
            self.addCleanup(p.stop)

    def record(self, event, **kw):
        self.events.append(event)
        self.records.append(json.loads(json.dumps(dict(event=event, **kw))))

    def control(self, cmd, *args, **kwargs):
        if cmd == "command":
            self.assertFalse(self.active)
            self.assertEqual(self.events[-1], "stopped")
            self.assertEqual(args, ("execute positioned 7.000000 65.000000 2.000000 run "
                                    "locate structure minecraft:stronghold",))
            self.events.append("locate")
            return dict(chat=[CHAT])
        self.assertIn(cmd, ("input-log", "events"))
        return dict(last=0, events=[])

    def native(self, tool, **args):
        if tool == "baritone.get_status":
            return dict(state="moving", replans=3, lastReason="stuck", extra="unrelated")
        if tool == "agent.campaign_start":
            self.assertEqual(args, dict(goal="dragon", sightLimitedStronghold=True,
                                        allowBreak=False, allowPlace=False))
            self.active = True
        elif tool == "agent.campaign_status":
            return dict(active=self.active, stronghold=self.data if self.frame == 4 else dict(target=None, readings=0))
        elif tool == "agent.campaign_cancel":
            self.events.append("cancel")
            self.active = self.stuck
        elif tool == "game.get_state":
            self.frame += 1
            ident, dx = next(self.ids)
            eye = dict(id=ident, type="minecraft:eye_of_ender", pos=[ident+dx, 68, 2])
            return dict(instance=lab.NAME, dimension=lab.OVERWORLD, inWorld=True, dead=False,
                        creative=False, entities=[eye], position=[ident, 65, 2])
        else:
            self.fail(tool)
        return {}

    def test_first_solution_frozen_before_cancel_and_reference(self):
        self.assertEqual(self.trial.measure(5), 5)
        self.assertEqual(self.events, ["eye", "progress", "survey", "eye", "eye", "eye", "survey",
                                       "frozen", "cancel", "stopped", "locate", "reference", "score"])

    def test_replay_recomputes_first_solution_and_requires_clean_exit(self):
        self.record("trial", seed="42", version="unit", kit=lab.KIT, seconds=5, maxError=5)
        self.assertEqual(self.trial.measure(5), 5)
        self.record("shutdown", exitCode=0)
        self.record("passed", errorBlocks=5)
        self.assertEqual(lab.audit_result(self.records)["errorBlocks"], 5)
        for index, replacement in [(-1, dict(errorBlocks=4)), (-2, dict(exitCode=9)),
                                   (-3, dict(reference=[1, 2])), (-4, dict(command="locate")),
                                   (-5, dict(trace={"events": -1})), (-6, dict(target=[1, 2])),
                                   (0, dict(maxError=4))]:
            rows = deepcopy(self.records)
            rows[index].update(replacement)
            with self.subTest(index=index), self.assertRaises(RuntimeError):
                lab.audit_result(rows)
        for index in (-2, -7):
            rows = deepcopy(self.records)
            del rows[index]
            with self.assertRaises(RuntimeError):
                lab.audit_result(rows)

    def setup_reach(self, *, final_x=-88, tamper=False):
        self.data["target"] = [-96, 336]
        self.record("trial", seed="42", version="unit", kit=lab.KIT, seconds=5, maxError=5, reach=True)
        self.travel_samples = 0
        def native(tool, **args):
            if tool == "game.get_state" and self.frame == 4:
                self.assertEqual(self.events.count("frozen"), 1)
                self.assertTrue(self.active)
                self.assertEqual(args, dict(entities=False))
                self.travel_samples += 1
                return dict(instance=lab.NAME, inWorld=True, dimension=lab.OVERWORLD, creative=False,
                            dead=False, health=18, food=16, navigation="moving",
                            position=[-87 if self.travel_samples == 1 else -88, 91, 336])
            if self.travel_samples and tool == "agent.campaign_status":
                # Later revisions must not replace the first frozen target.
                return dict(active=self.active, stronghold=dict(target=[0, 0]))
            return self.native(tool, **args)
        def control(cmd, *args, **kwargs):
            if tamper and self.travel_samples and cmd == "events":
                return dict(last=1, events=[dict(seq=1, event="user-input")])
            return self.control(cmd, *args, **kwargs)
        self.trial.native.side_effect = native
        self.trial.control.side_effect = control
        self.trial.guard.side_effect = lambda: dict(
            gamemode="survival", screen="playing",
            player=dict(position=[-88 if self.active else final_x, 96, 336], health=18, flying=False))

    def test_reach_checks_both_sources_then_cancels_before_reference(self):
        self.setup_reach()
        self.assertEqual(self.trial.measure(5, reach=True), 5)
        self.assertEqual(self.travel_samples, 2)
        for event in ("travel", "progress"):
            self.assertEqual(next(r for r in self.records if r["event"] == event)["executor"],
                             dict(state="moving", replans=3, lastReason="stuck"))
        self.assertEqual(self.events[-7:], ["travel", "arrived", "cancel", "stopped",
                                           "locate", "reference", "score"])
        self.record("shutdown", exitCode=0)
        self.record("passed", errorBlocks=5)
        result = lab.audit_result(self.records)
        self.assertEqual(result["target"], (-96, 336))
        self.assertEqual(result["finalDistance"], 8)
        self.assertGreaterEqual(result["arrivalSeconds"], result["seconds"])
        for event, changes in (("travel", dict(remaining=8)), ("arrived", dict(elapsed=10)),
                               ("arrived", dict(player=[0, 0, 0])),
                               ("arrived", dict(observed=[-87, 96, 336], remaining=9)),
                               ("stopped", dict(player=[-87, 96, 336], remaining=9)),
                               ("trial", dict(reach=False))):
            altered = deepcopy(self.records)
            next(r for r in altered if r["event"] == event).update(changes)
            with self.subTest(event=event, change=changes), self.assertRaises(RuntimeError):
                lab.audit_result(altered)
        with self.assertRaises(RuntimeError):
            lab.audit_result([r for r in self.records if r["event"] != "arrived"])

    def test_reach_rejects_lost_final_position_without_lookup(self):
        self.setup_reach(final_x=-87.99)
        with self.assertRaisesRegex(RuntimeError, "Left radius"):
            self.trial.measure(5, reach=True)
        self.assertNotIn("locate", self.events)
        self.assertFalse(self.active)

    def test_reach_rejects_intervention_without_lookup(self):
        self.setup_reach(tamper=True)
        with self.assertRaisesRegex(RuntimeError, "Interrupted trial"):
            self.trial.measure(5, reach=True)
        self.assertNotIn("locate", self.events)
        self.assertFalse(self.active)

    def test_reach_uses_total_deadline(self):
        self.setup_reach()
        with patch.object(lab.time, "monotonic", side_effect=lambda: 6 if "frozen" in self.events else 0):
            with self.assertRaisesRegex(RuntimeError, "Timed out traveling"):
                self.trial.measure(5, reach=True)
        self.assertEqual(self.events[-1], "cancel")
        self.assertNotIn("locate", self.events)

    def test_locate_floors_negative_coordinates_and_distance(self):
        origin = [-103.2, 65, 330.9]
        self.assertEqual(lab.reference([CHAT.replace("347", "5")], origin), (-100, 333))
        with self.assertRaisesRegex(RuntimeError, "distance"):
            lab.reference([CHAT.replace("347", "4")], origin)

    def test_progress_uses_horizontal_baseline(self):
        state = dict(position=[15, 80, 9], navigation="moving", health=20, food=16)
        status = dict(steps=20, phase="mission", stronghold=dict(
            shots=[dict(origin=[10, 3], direction=[1, 0])]))
        data = lab.progress(state, status, [10, 0, 3], [12, 50, 5])
        self.assertEqual(data["sinceLast"], 5)
        self.assertEqual(data["lateralBaseline"], 6)
        self.assertEqual(data["navigation"], "moving")

    def test_no_reference_if_cancel_ineffective(self):
        self.stuck = True
        with self.assertRaises(RuntimeError):
            self.trial.measure(5)
        self.assertEqual(self.events[-1], "cancel")

    def test_missing_second_moving_eye(self):
        self.ids = iter([(7, 0), (7, 5), (8, 0), (8, 0)])
        with self.assertRaisesRegex(RuntimeError, "flight evidence"):
            self.trial.measure(5)
        self.assertEqual(self.events[-1], "cancel")
        self.assertNotIn("frozen", self.events)

    def test_timeout_stops_without_reference(self):
        with self.assertRaisesRegex(RuntimeError, "Timed out"):
            self.trial.measure(0)
        self.assertEqual(self.events, ["cancel"])

    def test_wrong_world_or_generator(self):
        for obj, key, value in [(self.level, "LevelName", "Credits_123"),
                                (self.level, "allowCommands", 0), (self.settings, "seed", 43),
                                (self.settings, "generate_structures", 0),
                                (self.generator, "type", "minecraft:flat"),
                                (self.generator, "settings", "minecraft:amplified"),
                                (self.level["Version"], "Name", "26.2")]:
            with self.subTest(key=key), patch.dict(obj, {key: value}), self.assertRaises(RuntimeError):
                lab.verify_save(self.game, 42)
        (self.game/"saves"/"FleetLab").mkdir()
        with self.assertRaises(RuntimeError):
            lab.verify_save(self.game, 42)

    def test_session_guard(self):
        trial = lab.Trial(Mock(), self.game, 42)
        trial.epoch = "original"
        bridge = dict(epoch="original", instance=lab.NAME, inWorld=True, player="EyeQA")
        state = dict(world=lab.WORLD, dimension=lab.OVERWORLD)
        server = dict(address="local", name="EyeQA", players=["EyeQA"], dimension=lab.OVERWORLD)
        trial.native = Mock(return_value=bridge)
        trial.control = Mock(side_effect=lambda cmd: state if cmd == "state" else {"server": server})
        self.assertEqual(trial.guard(), state)
        for obj, key, value in [(bridge, "instance", "mineagent-credits-1"), (bridge, "epoch", "new"),
                                (server, "address", "remote"), (server, "players", ["EyeQA", "Other"]),
                                (server, "dimension", "minecraft:the_end"), (state, "world", "FleetLab")]:
            with self.subTest(key=key), patch.dict(obj, {key: value}), self.assertRaises(RuntimeError):
                trial.guard()

    def test_setup_refuses_existing_save_before_open(self):
        self.trial.control.side_effect = None
        self.trial.control.return_value = {"worlds": [{"folder": "Credits_abc"}]}
        with self.assertRaisesRegex(RuntimeError, "Existing world"):
            self.trial.setup()
        self.trial.control.assert_called_once_with("worlds")

    def test_invalid_results(self):
        for field, value in [("target", [1, float("nan")]), ("target", [1, 2, 3]),
                             ("uncertainty", -1), ("readings", 1), ("readings", True)]:
            with self.subTest(field=field), patch.dict(self.data, {field: value}), self.assertRaises(RuntimeError):
                lab.solution(dict(active=True, stronghold=self.data), {1, 2})
        for chat in ([], [CHAT, CHAT], [CHAT.replace("stronghold", "fortress")]):
            with self.assertRaises(RuntimeError):
                lab.reference(chat, [7,65,2])

    def test_trace_rejects_external_input_and_gaps(self):
        for event in (dict(seq=1, origin="agent", kind="command"), dict(seq=2)):
            self.trial.control.side_effect = None
            self.trial.control.return_value = dict(events=[event], last=event["seq"])
            with self.assertRaises(RuntimeError):
                self.trial.audit({"input-log": 0})

    def test_private_launch_and_cleanup_on_failure(self):
        (self.game/"horizon-resources.json").write_text('{"minecraft":"26.3"}')
        previous = lab.mq.RUN
        for visible in (True, False):
            args = Namespace(version="test", seed=42, seconds=5, max_error=10, agent_display=visible)
            with patch.object(lab, "CACHE", self.game/"cache"), patch.object(lab, "RESOURCES", self.game), \
                    patch.object(lab, "build", return_value=self.game), patch.object(lab, "shutdown") as stop, \
                    patch.object(lab, "private_display", return_value={"DISPLAY": ":99"}) as display, \
                    patch.object(lab.subprocess, "Popen") as launch, \
                    patch.object(lab, "wait_title", side_effect=RuntimeError("test stop")), \
                    self.assertRaisesRegex(RuntimeError, "test stop"):
                launch.return_value.returncode = 0
                lab.run(args)
            stop.assert_called_once_with(launch.return_value, lab.NAME)
            env = launch.call_args.kwargs["env"]
            self.assertEqual(display.called, visible)
            self.assertEqual("DISPLAY" in env, visible)
            self.assertEqual("--headless" in launch.call_args.args[0], not visible)
            self.assertEqual(Path(env["HOME"]).parent, self.game/"cache")
            self.assertFalse(Path(env["HOME"]).exists())
            self.assertFalse(Path(env["XDG_RUNTIME_DIR"]).exists())
            self.assertEqual(lab.mq.RUN, previous)


if __name__ == "__main__":
    unittest.main()
