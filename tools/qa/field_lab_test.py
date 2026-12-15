"""Offline tests only. No native client, scenario, or profile access."""
from contextlib import redirect_stdout, redirect_stderr
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import field_lab as f


def encode(rows):
    return b"".join(json.dumps(row).encode() + b"\n" for row in rows)


def missions():
    phases = dict(cancel="cancelled", missing="needs_assistance", limits="step_limit")
    return [dict(case=name, passed=True, phase=phases.get(name, "completed"), steps=1,
                 inventory=dict(oak_log=1 if name == "limits" else 2, bread=4,
                                oak_planks=8, iron_ingot=1), food=20)
            for name in "route cancel missing logs limits planks food provision iron".split()]


def building():
    cells = [dict(verified=True, breakConfirmed=i == 0, placementConfirmed=i < 3)
             for i in range(4)]
    first = dict(completed=True, cells=cells)
    repeat = dict(completed=True, cells=[dict(c, placementConfirmed=False) for c in cells])
    return [dict(instance=f.NAME, ok=True, scenario=name, **details) for name, details in (
        ("repair", dict(results=[first, repeat])),
        ("shortage", dict(results=[dict(reason="missing_materials")])),
        ("occupied", dict(starts=[dict(error="occupied")])),
        ("unsupported", dict(results=[dict(reason="no_support")])))] + [
            dict(instance=f.NAME, total=4, failed=[])]


class Evidence(unittest.TestCase):
    def parse(self, suite, data):
        with redirect_stdout(io.StringIO()) as out:
            f.evidence(suite, data, "test")
        return [json.loads(line) for line in out.getvalue().splitlines()]

    def test_complete(self):
        self.assertEqual({s: len(v.split()) for s, v in f.SUITES.items()},
                         dict(field=15, building=4, expedition=14, utility=6, missions=9))
        for suite, rows, count in [("missions", missions(), 9), ("building", building(), 4)]:
            parsed = self.parse(suite, encode(rows))
            self.assertEqual(len(parsed), count)
            self.assertTrue(all(r["suite"] == suite and r["instance"] == f.NAME and
                                r["passed"] and r["epoch"] == "test" for r in parsed))

    def test_corruption(self):
        rows = building()
        data = encode(rows)
        for invalid in (data[:-1], encode(rows[:-1]), data + b"{}\n",
                        encode([rows[1], *rows[1:]]), data.replace(b'"ok": true', b'"ok": 1'),
                        data.replace(b'"ok": true', b'"ok": false, "ok": true'),
                        data.replace(b'"failed": []', b'"failed": ["repair"]'),
                        data.replace(f.NAME.encode(), b"other", 1),
                        data.replace(b'"verified": true', b'"verified": false', 1)):
            with self.assertRaises(RuntimeError):
                self.parse("building", invalid)
        for change in [dict(error="failed"), dict(phase="cancelled"), dict(epoch="other"),
                       dict(instance="other"), dict(passed=False)]:
            rows = missions()
            rows[0].update(change)
            with self.assertRaises(RuntimeError):
                self.parse("missions", encode(rows))

    def test_scenario_receipts(self):
        crop = dict(finished=True, tool="baritone.farm", completed=True, harvested=1,
                    replanted=1, serverState="minecraft:wheat[age=0]", harvestClicks=1,
                    harvestHoldTicks=2)
        row = dict(result=crop, end=[1, 2, 3], randomTickSpeedRestored=True,
                   phases=[["done"]], afterStates=["wheat[age=0]", "wheat[age=1]"])
        f.verify("expedition", "wheat", row)
        for change in [dict(replanted=0), dict(harvestClicks=4), dict(serverState="air")]:
            with self.assertRaises(RuntimeError):
                f.verify("expedition", "wheat", dict(row, result=dict(crop, **change)))
        with self.assertRaises(RuntimeError):
            f.verify("expedition", "wheat", dict(row, randomTickSpeedRestored=False))
        with self.assertRaises(RuntimeError):
            f.verify("utility", "transfer", dict(actions=[]))
        with self.assertRaises(RuntimeError):
            f.verify("field", "food_cancel", dict(before=9, after=9))
        with self.assertRaises(RuntimeError):
            f.verify("field", "craft", dict(starts=[dict(id="a"), dict(id="b")],
                                           jobs=[dict(id="a", state="completed")]))


class Isolation(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        (self.root/"horizon-resources.json").touch()
        self.client = Mock(returncode=0)
        self.client.poll.return_value = None
        self.previous = f.mq.RUN
        self.bridge = dict(epoch="test", instance=f.NAME, inWorld=True, player="CourseQA2")
        self.server = dict(address="local", players=["CourseQA2"], name="CourseQA2",
                           dimension=f.lab.credits.OVERWORLD)
        self.state = dict(world=f.WORLD, screen="playing", dimension=f.lab.credits.OVERWORLD)
        self.runner = Mock(returncode=0)
        self.runner.poll.return_value = 0

        def spawn(argv, env, stdout, **kwargs):
            self.assertEqual(argv[3].name, "missions.py")
            self.assertEqual(env["MQ_INSTANCE"], f.NAME)
            self.assertEqual(Path(env["XDG_RUNTIME_DIR"]), f.mq.RUN.parent)
            self.assertNotEqual(f.mq.RUN, self.previous)
            stdout.write(encode(missions()))
            return self.runner

        def control(command, **kwargs):
            return self.state if command == "state" else dict(server=self.server)

        for key, value in dict(CACHE=self.root/"cache", RESOURCES=self.root, build=Mock(),
                               private_display=Mock(), copy_world=Mock(), wait_course=Mock(),
                               owns_control=Mock(return_value=True), shutdown=Mock(),
                               launch=Mock(return_value=self.client)).items():
            self.enterContext(patch.object(f.lab, key, value))
        self.enterContext(patch.object(f.mq, "ctl", side_effect=control))
        self.native = self.enterContext(patch.object(f.mq, "call", return_value=self.bridge))
        self.spawn = self.enterContext(patch.object(f.subprocess, "Popen", side_effect=spawn))
        self.enterContext(redirect_stderr(io.StringIO()))
        self.enterContext(redirect_stdout(io.StringIO()))

    def tearDown(self):
        self.assertEqual(f.mq.RUN, self.previous)
        if f.lab.launch.called:
            f.lab.shutdown.assert_called_once_with(self.client, f.NAME)
            game, _, runtime = f.lab.launch.call_args.args
            self.assertFalse(game.exists() or runtime.exists())

    def test_one_copy(self):
        with patch.object(f, "run_suite") as run:
            self.assertEqual(f.run("version", lambda: False), 0)
            self.assertEqual([c.args[3] for c in run.call_args_list], list(f.SUITES))
        f.lab.launch.assert_called_once()
        f.lab.private_display.assert_called_once()
        f.lab.copy_world.assert_called_once()

    def test_runner(self):
        self.assertEqual(f.run("version", lambda: False, "missions"), 0)
        self.spawn.assert_called_once()

    def test_wrong_world(self):
        self.state["world"] = "Other"
        with self.assertRaises(RuntimeError):
            f.run("version", lambda: False)
        self.spawn.assert_not_called()

    def test_changed_epoch(self):
        self.native.side_effect = [self.bridge, self.bridge, dict(self.bridge, epoch="new")]
        with self.assertRaises(RuntimeError):
            f.run("version", lambda: False, "missions")

    def test_runner_exit(self):
        self.runner.returncode = 1
        with self.assertRaises(RuntimeError):
            f.run("version", lambda: False, "missions")

    def test_client_exit(self):
        self.client.returncode = 1
        with self.assertRaisesRegex(RuntimeError, "shutdown"):
            f.run("version", lambda: False, "missions")

    def test_cancel(self):
        self.runner.poll.return_value = None
        with self.assertRaises(RuntimeError):
            f.run("version", lambda: self.spawn.called, "missions")
        self.runner.terminate.assert_called_once()

    def test_unlisted(self):
        with self.assertRaises(RuntimeError):
            f.run("version", lambda: False, "../../other")
        f.lab.launch.assert_not_called()


if __name__ == "__main__":
    unittest.main()
