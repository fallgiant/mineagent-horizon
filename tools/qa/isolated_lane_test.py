"""Offline tests. No real desktops or games."""
import json
import os
from pathlib import Path
import socket
import tempfile
import time
import unittest
from unittest.mock import patch

import isolated_lane as lane


class LaneTest(unittest.TestCase):
    def setUp(self):
        # Bounded QA job paths can exceed the AF_UNIX address limit.
        tmp = tempfile.TemporaryDirectory(dir="/tmp", prefix="lane-")
        self.addCleanup(tmp.cleanup)
        runtime = Path(tmp.name)
        self.directory = runtime / "agentdesk" / "8"
        self.directory.mkdir(mode=0o700, parents=True)
        self.info = dict(desk="8", WAYLAND_DISPLAY="wayland-4", DISPLAY=":9",
                         SWAYSOCK=str(self.directory / "sway.sock"))
        self.meta = self.directory / "env.json"
        for path in (runtime / "wayland-4", self.directory / "sway.sock"):
            sock = socket.socket(socket.AF_UNIX)
            self.addCleanup(sock.close)
            sock.bind(str(path))
        self.calls = []
        self.windows = []
        self.name = "8"
        self.backdate = 0
        for p in (patch.object(lane, "USER_RUNTIME", runtime),
                  patch.object(lane, "cli", side_effect=self.fake),
                  patch.dict(os.environ, DISPLAY=":111", XAUTHORITY="/noinherit")):
            p.start()
            self.addCleanup(p.stop)

    def fake(self, *args):
        self.calls.append(args)
        if args == ("new",):
            self.info["started"] = time.time() - self.backdate
            self.meta.write_text(json.dumps(self.info))
            return {"desk": self.name}
        self.assertEqual(args[:2], ("--desk", "8"))
        if args[2] == "windows":
            return self.windows
        if args[2] == "status":
            return dict(env=self.info, size="960x540", windows=self.windows)
        self.assertIn(args[2:], [("resize", "960x540"), ("stop",)])

    def test_fresh_private_display_restored_even_after_interruption(self):
        with self.assertRaises(KeyboardInterrupt):
            with lane.lane():
                self.assertEqual(os.environ["DISPLAY"], ":9")
                self.assertNotIn("XAUTHORITY", os.environ)
                raise KeyboardInterrupt
        self.assertEqual(os.environ["DISPLAY"], ":111")
        self.assertEqual(os.environ["XAUTHORITY"], "/noinherit")
        self.assertEqual(self.calls[-1], ("--desk", "8", "stop"))
        self.assertEqual(self.calls.count(("--desk", "8", "resize", "960x540")), 1)

    def test_reused_shared_or_busy_desks_are_untouched(self):
        for self.name, self.backdate, self.windows in (("1",0,[]),("8",10,[]),("8",0,[{}])):
            with self.assertRaises(RuntimeError):
                with lane.lane():
                    self.fail()
        self.assertTrue(all(c == ("new",) or c[2] == "windows" for c in self.calls))

    def test_never_close_recycled_or_occupied_desktop(self):
        for changed in ("recycled", "busy"):
            with lane.lane():
                if changed == "recycled":
                    self.meta.write_text(json.dumps(dict(self.info, started=-1)))
                else:
                    self.windows = [{"title":"Other"}]
            self.assertNotIn(("--desk", "8", "stop"), self.calls)

    def test_exact_bounded_status_and_arguments(self):
        with patch.object(lane.sys, "argv", ["lane", "--seconds", "60", "--", "payload"]), \
                patch.object(lane.bounded, "main", return_value=17) as run:
            self.assertEqual(lane.main(), 17)
            run.assert_called_once_with()
            self.assertEqual(lane.sys.argv[1:], ["--seconds", "60", "--", "payload"])

    def test_check_does_not_create_a_desktop(self):
        with patch.object(lane.sys, "argv", ["lane", "--check"]), \
                patch.object(lane.bounded, "main", return_value=0):
            self.assertEqual(lane.main(), 0)
        self.assertFalse(self.calls)
