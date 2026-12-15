"""Offline eye benchmark tests. No client, control socket or existing saves."""
from argparse import Namespace
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import eye_lab as lab


CHAT = "The nearest minecraft:stronghold is at [-100, ~, 333] (348 blocks away)"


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
        self.trial.control = Mock(side_effect=self.control)
        self.trial.native = Mock(side_effect=self.native)
        self.active = self.stuck = False
        self.ids = iter([(7, 0), (7, 4), (8, 0), (8, 5)])
        self.data = dict(readings=2, target=[-97, 337], uncertainty=8.5)
        self.frame = 0
        for obj, key, func in [
            (lab, "read_dat", lambda path: {"Data": self.level, "data": self.settings}),
            (lab, "emit", lambda event, **kw: self.events.append(event)),
            (lab.time, "sleep", lambda _: None),
        ]:
            p = patch.object(obj, key, side_effect=func)
            p.start()
            self.addCleanup(p.stop)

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
        self.assertEqual(self.events, ["eye", "survey", "eye", "eye", "eye", "survey",
                                       "frozen", "cancel", "stopped", "locate", "score"])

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
                lab.reference(chat)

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
