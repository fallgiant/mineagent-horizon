"""Course isolation and cancellation tests. Never launches a game or QA runner."""
import fcntl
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
            lab.precision(Mock(), self.home, lambda: False)
        spawn.assert_not_called()


if __name__ == "__main__":
    unittest.main()
