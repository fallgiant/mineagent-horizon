"""Offline tests for isolated credits clients. All process launches are mocked."""
import json
import os
from pathlib import Path
import socket
import tempfile
import unittest
from unittest.mock import patch

import credits
import credits_lab as lab


class DisplayTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir=Path.home()/".cache")
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.desk = root/"agentdesk/8"
        self.desk.mkdir(mode=0o700, parents=True)
        self.wayland = root/"wayland-9"
        self.sway = self.desk/"sway.sock"
        for path in (self.sway, self.wayland):
            sock = socket.socket(socket.AF_UNIX)
            self.addCleanup(sock.close)
            sock.bind(str(path))
        display = dict(DISPLAY=":10", WAYLAND_DISPLAY=self.wayland.name, SWAYSOCK=str(self.sway))
        (self.desk/"env.json").write_text(json.dumps(dict(display, desk="8")))
        self.name = credits.ISOLATED[0]
        self.game = root/self.name/"run-12345678"
        self.game.mkdir(parents=True)
        self.runtime = root/"r"
        self.runtime.mkdir()
        for p in (patch.object(lab, "USER_RUNTIME", root), patch.object(credits, "LAB_ROOT", root),
                  patch.dict(os.environ, display, HORIZON_SESSION_FILE="private",
                             WAYLAND_SOCKET="42", HYPRLAND_INSTANCE_SIGNATURE="main", clear=True)):
            p.start()
            self.addCleanup(p.stop)

    def launch(self, visible):
        with patch.object(lab.subprocess, "Popen") as spawn:
            lab.launch(Path("/fake"), self.game, self.name, self.runtime, self.game, None, visible)
            return spawn.call_args.args[0], spawn.call_args.kwargs["env"]

    def test_isolated_visible_client(self):
        args, env = self.launch(True)
        self.assertNotIn("--headless", args)
        self.assertEqual(args[args.index("--width")+1], "854")
        self.assertEqual(env["WAYLAND_DISPLAY"], str(self.wayland))
        self.assertEqual(env["DISPLAY"], ":10")
        self.assertEqual(env["XDG_RUNTIME_DIR"], str(self.runtime))
        self.assertEqual(env["HOME"], str(self.game))
        self.assertEqual(env["LP_NUM_THREADS"], "2")
        self.assertEqual(args[args.index("--control-socket")+1].parent, self.runtime/"horizon-mineagent")
        for key in ("SWAYSOCK", "WAYLAND_SOCKET", "HYPRLAND_INSTANCE_SIGNATURE", "HORIZON_SESSION_FILE"):
            self.assertNotIn(key, env)

    def test_headless_remains_default_and_ignores_displays(self):
        with patch.object(lab.subprocess, "Popen") as spawn:
            lab.launch(Path("/fake"), self.game, self.name, self.runtime, self.game, None)
            self.assertIn("--headless", spawn.call_args.args[0])
            env = spawn.call_args.kwargs["env"]
            for key in ("DISPLAY", "WAYLAND_DISPLAY", "SWAYSOCK"):
                self.assertNotIn(key, env)

    def test_no_fallback_to_main_or_mismatched_socket(self):
        for changes in (dict(DISPLAY=":0"), dict(WAYLAND_DISPLAY="wayland-1"),
                        dict(SWAYSOCK=""), dict(SWAYSOCK="/run/user/1000/agentdesk/1/sway.sock")):
            with self.subTest(changes=changes), patch.dict(os.environ, changes), self.assertRaises(RuntimeError):
                self.launch(True)
        self.wayland.unlink()
        self.wayland.symlink_to(self.sway)
        with self.assertRaises(RuntimeError):
            self.launch(True)

    def test_no_manual_input_exemption(self):
        with patch.object(credits, "control", side_effect=[
            {"last": 0}, {"last": 0}, {"last": 0, "events": []},
            {"last": 1, "events": [{"seq": 1, "event": "user-input"}]},
        ]):
            trace = credits.Trace()
            with self.assertRaisesRegex(RuntimeError, "Manual intervention"):
                trace.poll("world")


if __name__ == "__main__":
    unittest.main()
