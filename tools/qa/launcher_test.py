"""Run with python3 -B tools/qa/launcher_test.py. No Minecraft installation required."""
import fcntl
import json
from pathlib import Path
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
import time
import unittest

LAUNCHER = Path(__file__).resolve().parents[1] / "horizon-multi"
VERSION = "native-7ec3f5b-123456789abc"

# No game commands can resolve outside this temporary bin directory. Exercise
# real Unix socket probes and flock inheritance across exec and nohup.
STUB = r'''
import json, os, socket, sys, time
from pathlib import Path
home = Path.home()
name = Path(sys.argv[0]).name
args = sys.argv[1:]
if name == "mineagent-horizon-mcp":
    print(json.dumps(args))
elif name == "horizon-ctl":
    assert args[0] == "--socket" and args[2:] == ["--timeout", "2", "state"]
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(.2)
        try:
            sock.connect(args[1])
        except OSError:
            sys.exit(1)
elif name == "sleep":
    # Make the normal two-second launch spacing cheap, while waiting for
    # the child to record its invocation before shell failure checks.
    assert args == ["2"]
    n = len(list(home.glob("slept-*")))+1
    (home/("slept-"+str(n))).touch()
    deadline = time.monotonic()+2
    while len(list(home.glob("ready-*"))) < n:
        assert time.monotonic() < deadline, "launch stub did not become ready"
        time.sleep(.01)
    if os.environ.get("EXIT_CODE"):
        time.sleep(.08)
elif name == "horizon-launcher":
    instance = args[args.index("--instance")+1]
    sockfile = Path(args[args.index("--control-socket")+2])
    assert sockfile.parent == Path(os.environ["XDG_RUNTIME_DIR"])/"horizon-mineagent"
    tag = str(os.getpid())
    (home / ("started-"+tag)).write_text(json.dumps(args))
    with socket.socket(socket.AF_UNIX) as sock:
        try:
            if not os.environ.get("SLOW_BOOT") and not os.environ.get("EXIT_CODE"):
                sock.bind(str(sockfile))
                sock.listen(10)
            (home / ("ready-"+tag)).touch()
            if os.environ.get("EXIT_CODE"):
                sys.exit(int(os.environ["EXIT_CODE"]))
            end = time.monotonic()+15
            while not (home/"stop").exists() and time.monotonic()<end:
                time.sleep(.02)
        finally:
            (home / ("done-"+tag)).touch()
else:
    raise AssertionError(name)
'''


class LauncherTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="hm-", dir="/tmp")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.home = self.root / "test home"
        self.bin = self.home / ".local/bin"
        self.bin.mkdir(parents=True)
        self.runtime = self.root / "runtime"
        self.runtime.mkdir()
        self.version = self.home / ".local/state/horizon-mineagent/native-version"
        self.version.parent.mkdir(parents=True)
        self.version.write_text(VERSION+"\n")
        self.logs = self.home / ".local/state/horizon-multi"
        self.env = dict(HOME=str(self.home), XDG_RUNTIME_DIR=str(self.runtime), PATH=str(self.bin),
                        LC_ALL="C", PYTHONDONTWRITEBYTECODE="1")
        for exe in ("bash", "nohup", "flock", "sed", "sort", "wc", "mkdir"):
            (self.bin / exe).symlink_to(shutil.which(exe))
        for exe in ("horizon-ctl", "horizon-launcher", "mineagent-horizon-mcp", "sleep"):
            path = self.bin / exe
            path.write_text("#!"+sys.executable+"\n"+STUB)
            path.chmod(0o700)
        self.addCleanup(self.shutdown)

    def shutdown(self):
        (self.home / "stop").touch()
        deadline = time.monotonic()+3
        while time.monotonic() < deadline:
            if all((self.home/f.name.replace("started-", "done-")).exists() for f in self.home.glob("started-*")):
                return
            time.sleep(.02)
        self.fail("a stub did not stop")

    def launch(self, *args, code=0, **extra):
        p = subprocess.run([str(LAUNCHER), *args], cwd=self.home, env={**self.env, **extra},
                           capture_output=True, text=True, timeout=15)
        self.assertEqual(p.returncode, code, (args, p.stdout, p.stderr))
        return p

    def calls(self):
        return sorted(json.loads(f.read_text()) for f in self.home.glob("started-*"))

    def test_five_isolated_profiles_and_repeat(self):
        self.launch()
        calls = self.calls()
        self.assertEqual(len(calls), 5)
        for i, args in enumerate(calls, 1):
            inst = "horizon" if i == 1 else f"horizon-{i}"
            path = self.runtime / "horizon-mineagent" / (inst+".control.sock")
            self.assertEqual(args, ["play", "--instance", inst, "--version", VERSION,
                                    "--arg", "--control-socket", "--arg", str(path)])
            self.assertTrue(path.is_socket())
            self.assertEqual(stat.S_IMODE((self.logs/(inst+".log")).stat().st_mode), 0o600)
        self.assertEqual(self.launch("5").stdout.count("already running"), 5)
        self.assertEqual(self.calls(), calls)

    def test_existing_external_client_only_skips_its_own_profile(self):
        directory = self.runtime/"horizon-mineagent"
        directory.mkdir()
        with socket.socket(socket.AF_UNIX) as server:
            server.bind(str(directory/"horizon-2.control.sock"))
            server.listen(1)
            self.assertIn("horizon-2 already running", self.launch("3").stdout)
        self.assertEqual([a[2] for a in self.calls()], ["horizon", "horizon-3"])

    def test_pending_boot_is_not_a_second_launch(self):
        self.launch("1", SLOW_BOOT="1")
        self.launch("2", SLOW_BOOT="1")
        self.assertEqual([a[2] for a in self.calls()], ["horizon", "horizon-2"])

    def test_world_argument_is_literal(self):
        world = "Fleet Lab $(ignored) B"
        self.launch("1", "--world", world)
        self.assertEqual(self.calls()[0][-2:], ["--world", world])

    def test_shared_server_account_order(self):
        users = ["Alex", "Oak", "Birch", "Ash", "Elm"]
        self.launch("--accounts", " ".join(users), "--server", "local.test:25565", "5")
        self.assertEqual([a[-4:] for a in self.calls()],
                         [["--server", "local.test:25565", "--account", u] for u in users])

    def test_reject_invalid_requests_before_launch(self):
        for args in [("0",), ("6",), ("1", "2"), ("--server",), ("--world", "../other"),
                     ("--world", ".."), ("--world", "A", "--server", "B"),
                     ("2", "--server", "shared"), ("2", "--accounts", "only_one"),
                     ("2", "--server", "shared", "--accounts", "Name nAmE"),
                     ("2", "--accounts", "first --world"),
                     ("1", "--accounts", "   "), ("1", "--accounts", "first\nsecond")]:
            with self.subTest(args=args):
                self.launch(*args, code=2)
        self.assertEqual(self.calls(), [])

    def test_wrong_build_is_not_substituted(self):
        self.version.write_text("native-deadbee-123456789abc\n")
        self.launch("1", code=2)
        self.assertEqual(self.calls(), [])

    def test_launch_failure_aborts_batch(self):
        failed = self.launch("5", code=2, EXIT_CODE="7")
        self.assertIn("Launch failed", failed.stderr)
        self.assertEqual(len(self.calls()), 1)

    def test_existing_batch_lock_prevents_a_race(self):
        self.logs.mkdir()
        with (self.logs/"launch.lock").open("w") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.assertIn("in progress", self.launch("1", code=2).stderr)
        self.assertEqual(self.calls(), [])

    def test_profile_locks_release_when_the_client_exits(self):
        self.launch("1", SLOW_BOOT="1")
        self.shutdown()
        with (self.logs/"horizon.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
        (self.home/"stop").unlink()
        self.launch("1", SLOW_BOOT="1")
        self.assertEqual(len(self.calls()), 2)

    def test_missing_probe_does_not_assume_no_clients(self):
        (self.bin/"horizon-ctl").unlink()
        self.assertIn("horizon-ctl", self.launch("1", code=2).stderr)
        self.assertEqual(self.calls(), [])

    def test_missing_version_does_not_launch(self):
        self.version.unlink()
        self.assertIn("native-version", self.launch("1", code=2).stderr)
        self.assertEqual(self.calls(), [])

    def test_status_and_help_do_not_require_a_build(self):
        self.version.unlink()
        self.assertEqual(json.loads(self.launch("--status").stdout), ["--list-instances"])
        self.assertIn("Usage", self.launch("--help").stdout)
        self.assertEqual(self.calls(), [])


if __name__ == "__main__":
    unittest.main(verbosity=2)
