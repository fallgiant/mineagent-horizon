"""Course isolation and cancellation tests. Never launches a game or QA runner."""
from contextlib import redirect_stdout, redirect_stderr
import fcntl
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import course_lab as lab


class CourseTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir=Path.home()/".cache")
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.source = self.home/"source"
        self.source.mkdir()
        (self.source/"session.lock").write_text("original lock")
        (self.source/"level.dat").write_text("original world")
        (self.home/"horizon-resources.json").touch()
        self.cache = self.home/"cache"
        self.data = dict(LevelName="FleetLab", Version=dict(Name="26.3"), allowCommands=1)
        self.patches = [
            patch.object(lab, "SOURCE", self.source), patch.object(lab, "CACHE", self.cache),
            patch.object(lab, "RESOURCES", self.home), patch.object(lab, "build", return_value=self.home),
            patch.object(lab, "private_display", return_value=dict(WAYLAND_DISPLAY="/private/desk")),
            patch.object(lab.credits, "read_dat", return_value=dict(Data=self.data)),
        ]
        for p in self.patches:
            p.start()
            self.addCleanup(p.stop)

    def mock_results(self, suite):
        rows = []
        for case in lab.SUITES[suite][2]:
            if suite == "rescue":
                row = dict(case=case, passed=True, minHealth=20, health=20, entered=True,
                           clicks=2, settledHealth=20, source=True)
            else:
                row = dict(case=case, passed=True, instance=lab.NAME, status=dict(state="arrived"),
                           lowHealth=20, target=[1, 2, 3], end=[1, 2, 3], visited=[[1, 2, 3]])
                if suite == "precision":
                    landing = dict(airborneTicks=6, peakHeight=1.25, position=[1, 126, 3])
                    row.update(landings=[landing]*(2 if case.startswith("recover") else 1),
                               hold=[dict(tick=i, position=[1.5, 2., 3.5], onGround=True,
                                          health=20, effects=False) for i in range(9)],
                               finalLateralError=0.1)
                if suite == "speedbridge":
                    blocks = 6 if case == "tower" else 12 if case.startswith("straight") else 16
                    row.update(falls=0, placed=blocks, expected=blocks, angledTicks=blocks,
                               blocksPerSecond=3, inventory={"cobblestone": 2})
            rows.append(row)
        return rows

    def simulate(self, suite, rows, code=0, tail=b""):
        client = Mock()
        client.poll.return_value = None
        self.cache.mkdir(exist_ok=True)
        def spawn(args, stdout, **kwargs):
            script, options, _ = lab.SUITES[suite]
            self.assertEqual(args[3:], [script, *options])
            stdout.write(b"".join(json.dumps(r).encode()+b"\n" for r in rows)+tail)
            stdout.flush()
            runner = Mock(returncode=code)
            runner.poll.return_value = code
            return runner
        with patch("course_lab.owns_control", return_value=True), \
                patch("course_lab.subprocess.Popen", side_effect=spawn), \
                redirect_stdout(io.StringIO()) as out, redirect_stderr(io.StringIO()):
            result = lab.run_suite(client, self.home, lambda: False, suite)
        return result, [json.loads(line) for line in out.getvalue().splitlines()]

    def test_allowlist_and_complete_evidence(self):
        counts = {"precision": 4, "parkour": 7, "navigation": 12, "rescue": 4, "speedbridge": 9}
        self.assertEqual(set(counts), set(lab.SUITES))
        for suite, count in counts.items():
            with self.subTest(suite=suite):
                code, evidence = self.simulate(suite, self.mock_results(suite))
                self.assertEqual(code, 0)
                self.assertEqual(len(evidence), count)
                self.assertTrue(all(r["instance"] == lab.NAME and r["suite"] == suite for r in evidence))
        with self.assertRaisesRegex(RuntimeError, "Unknown course"):
            lab.run("version", lambda: False, "../../other.py")

    def test_missing_duplicate_truncated_or_failed_cases_never_pass(self):
        rows = self.mock_results("parkour")
        self.assertEqual(self.simulate("parkour", rows[:-1])[0], 1)
        self.assertEqual(self.simulate("parkour", rows, tail=b"{")[0], 1)
        self.assertEqual(self.simulate("parkour", rows, code=2)[0], 1)
        for invalid in (rows + rows[:1], [rows[1], *rows[1:]], [dict(rows[0], passed=1), *rows[1:]],
                        [dict(rows[0], instance="other"), *rows[1:]]):
            with self.assertRaises(RuntimeError):
                self.simulate("parkour", invalid)
        rows[0] = dict(rows[0], passed=False, error="missed gap")
        result, evidence = self.simulate("parkour", rows)
        self.assertEqual(result, 1)
        self.assertEqual(len(evidence), len(rows))

    def test_unsubstantiated_success_is_rejected(self):
        for suite, change in (("rescue", dict(source=False)), ("precision", dict(landings=[])),
                              ("precision", dict(hold=[])),
                              ("navigation", dict(visited=[])), ("speedbridge", dict(falls=1)),
                              ("parkour", dict(end=[0, 0, 0]))):
            rows = self.mock_results(suite)
            rows[0].update(change)
            with self.subTest(suite=suite), self.assertRaises(RuntimeError):
                self.simulate(suite, rows)

    def test_copy_is_independent_without_locks(self):
        lab.copy_world(self.home)
        copy = self.home/"saves/FleetLab"
        self.assertFalse((copy/"session.lock").exists())
        (copy/"level.dat").write_text("changed")
        self.assertEqual((self.source/"level.dat").read_text(), "original world")

    def test_busy_or_redirected_world_refused(self):
        with (self.source/"session.lock").open("rb") as f:
            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
            with self.assertRaises(BlockingIOError):
                lab.copy_world(self.home)
        (self.source/"escape").symlink_to(self.home)
        with self.assertRaisesRegex(RuntimeError, "link"):
            lab.copy_world(self.home)

    @patch("course_lab.subprocess.Popen")
    def test_unverified_world_never_launches(self, spawn):
        self.data["allowCommands"] = 0
        with self.assertRaisesRegex(RuntimeError, "command-enabled"):
            lab.run("version", lambda: False)
        spawn.assert_not_called()
        self.assertFalse(list(self.cache.iterdir()))

    @patch("course_lab.shutdown")
    @patch("course_lab.wait_course")
    @patch("course_lab.owns_control", return_value=True)
    @patch("course_lab.subprocess.Popen")
    def test_launch_and_failed_test_cleanup(self, spawn, owns, ready, shutdown):
        client = Mock(returncode=0)
        client.poll.return_value = None
        runner = Mock(returncode=1)
        runner.poll.return_value = 1
        spawn.side_effect = [client, runner]
        previous = lab.mq.RUN
        self.assertEqual(lab.run("version", lambda: False), 1)
        launch, test = spawn.call_args_list
        args = launch.args[0]
        env = launch.kwargs["env"]
        runtime = Path(env["XDG_RUNTIME_DIR"])
        game = Path(env["HOME"])
        self.assertEqual(game.parent, self.cache)
        self.assertEqual(args[args.index("--quickPlaySingleplayer")+1], "FleetLab")
        self.assertNotIn("--headless", args)
        self.assertNotIn("HORIZON_SESSION_FILE", env)
        self.assertEqual(env["WAYLAND_DISPLAY"], "/private/desk")
        self.assertEqual(test.args[0][-2:], [lab.COURSE, "--precision"])
        self.assertEqual(test.kwargs["env"]["MQ_INSTANCE"], lab.NAME)
        self.assertEqual(test.kwargs["env"]["XDG_RUNTIME_DIR"], str(runtime))
        shutdown.assert_called_once_with(client, lab.NAME)
        self.assertFalse(runtime.exists() or game.exists())
        self.assertEqual(lab.mq.RUN, previous)

    @patch("course_lab.shutdown")
    @patch("course_lab.subprocess.Popen")
    def test_cancel_during_launch_quits_own_client(self, spawn, shutdown):
        previous = lab.mq.RUN
        with self.assertRaisesRegex(RuntimeError, "interrupted"):
            lab.run("version", lambda: spawn.called)
        spawn.assert_called_once()
        shutdown.assert_called_once_with(spawn.return_value, lab.NAME)
        self.assertFalse(list(self.cache.iterdir()))
        self.assertEqual(lab.mq.RUN, previous)

    @patch("course_lab.owns_control", return_value=False)
    @patch("course_lab.subprocess.Popen")
    def test_no_parkour_on_unowned_client(self, spawn, owns):
        with self.assertRaisesRegex(RuntimeError, "Lost course client"):
            lab.run_suite(Mock(), self.home, lambda: False, "precision")
        spawn.assert_not_called()


if __name__ == "__main__":
    unittest.main()
