"""CPU-only unit tests. No service, build or client is launched."""
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import bounded as b


class Admission(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir=Path.home()/".cache")
        self.addCleanup(tmp.cleanup)
        path = Path(tmp.name)
        self.proc = path / "proc"
        self.group = path / "user.slice" / b.SLICE
        self.group.mkdir(parents=True)
        (self.proc / "pressure").mkdir(parents=True)
        (self.proc / "self").mkdir()
        patch = mock.patch.object(b, "CGROUP", path)
        patch.start()
        self.addCleanup(patch.stop)
        self.unit = "mineagentqa-"+"0"*32+".service"
        self.idle = "some avg10=0.1 avg60=0.5\nfull avg10=0.0 avg60=0.2\n"
        (self.proc / "pressure/memory").write_text(self.idle)
        (self.proc / "meminfo").write_text("MemAvailable: 10485760 kB\n")
        for name, value in (("memory.high", b.HIGH), ("memory.max", 5120*b.MIB),
                            ("memory.swap.max", 256*b.MIB), ("cpu.max", "400000 100000"),
                            ("memory.current", 0), ("memory.swap.current", 0),
                            ("memory.pressure", self.idle)):
            (self.group / name).write_text(str(value))

    def admit(self, mib=2048, unit=None):
        b.admission(self.group, mib*b.MIB, unit, self.proc)

    def reserve(self, unit, mib):
        job = self.group / unit
        job.mkdir()
        (job / "memory.max").write_text(str(mib*b.MIB))
        (job / "memory.current").write_text("0")

    def test_full_reservation_cannot_be_oversubscribed(self):
        self.reserve(self.unit, 2048)
        self.admit(2048)
        with self.assertRaisesRegex(RuntimeError, "unreserved"):
            self.admit(2049)
        self.reserve("manual.service", 512)
        with self.assertRaisesRegex(RuntimeError, "Unmanaged"):
            self.admit(256)

    def test_worker_rechecks_cgroup_and_other_simultaneous_services(self):
        self.reserve(self.unit, 2048)
        membership = self.proc / "self/cgroup"
        membership.write_text("0::/user.slice/session.scope")
        with self.assertRaisesRegex(RuntimeError, "outside"):
            self.admit(unit=self.unit)
        membership.write_text(f"0::/user.slice/{b.SLICE}/{self.unit}")
        self.admit(unit=self.unit)
        with self.assertRaisesRegex(RuntimeError, "worker limit"):
            self.admit(1024, self.unit)
        self.reserve(self.unit.replace("0","1"), 2304)
        with self.assertRaisesRegex(RuntimeError, "unreserved"):
            self.admit(unit=self.unit)

    def test_unlimited_or_changed_kernel_settings(self):
        for key, value in (("memory.max", "max"), ("memory.swap.max", "max"),
                           ("memory.high", "0"), ("cpu.max", "500000 100000")):
            f = self.group / key
            old = f.read_text()
            f.write_text(value)
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                self.admit()
            f.write_text(old)

    def test_pressure_failures_and_invalid_readings(self):
        for p in (self.proc / "pressure/memory", self.group / "memory.pressure"):
            for value in ("some avg10=5\nfull avg10=0", "some avg10=0\nfull avg10=2",
                          "some avg10=0\nfull avg10=nan", "some avg10=0"):
                p.write_text(value)
                with self.subTest(path=p, row=value), self.assertRaises((RuntimeError, KeyError)):
                    self.admit()
                p.write_text(self.idle)

    def test_used_memory_swap_and_headroom(self):
        (self.group / "memory.current").write_text(str(3000*b.MIB))
        with self.assertRaisesRegex(RuntimeError, "unreserved"):
            self.admit()
        (self.group / "memory.swap.current").write_text(str(128*b.MIB))
        with self.assertRaisesRegex(RuntimeError, "swapping"):
            self.admit()
        (self.proc / "meminfo").write_text("MemAvailable: 7000000 kB")
        with self.assertRaisesRegex(RuntimeError, "Host"):
            self.admit()

    def test_ram_cache_rejected(self):
        with mock.patch.object(b, "CACHE", self.group), mock.patch.object(b, "output", return_value="tmpfs"):
            with self.assertRaisesRegex(RuntimeError, "disk cache"):
                b.disk_cache()

    def test_desktop_is_pinned_to_caller(self):
        with mock.patch.dict(b.os.environ, {"DISPLAY": ":42"}, clear=True):
            cmd = b.launch_args(self.unit, 512, 60, "/cache", ["true"])
        self.assertIn("--setenv=DISPLAY", cmd)
        self.assertIn("--setenv=WAYLAND_DISPLAY=", cmd)
        self.assertIn("--setenv=SWAYSOCK=", cmd)

    def test_job_teardown_and_status(self):
        args = ["echo", "a b", "$VAR"]
        with mock.patch.object(b, "CACHE", self.group), mock.patch.object(b.subprocess, "Popen") as popen:
            popen.return_value.__enter__.return_value.wait.return_value = 7
            self.assertEqual(b.run(768, 120, args), 7)
        cmd = popen.call_args.args[0]
        self.assertEqual(cmd[-3:], args)
        self.assertIn("--property=MemoryMax=768M", cmd)
        self.assertIn("--property=RuntimeMaxSec=120s", cmd)
        self.assertIn("--expand-environment=no", cmd)
        self.assertIn("--slice=mineagentqa.slice", cmd)
        tmp = Path(next(x.split("=", 2)[2] for x in cmd if x.startswith("--setenv=TMPDIR=")))
        self.assertIn(f"--setenv=CARGO_TARGET_DIR={tmp}/target", cmd)
        self.assertEqual(tmp.parent, self.group)
        self.assertFalse(tmp.exists())

    @mock.patch.object(b.signal, "signal")
    @mock.patch.object(b.subprocess, "run")
    @mock.patch.object(b.subprocess, "Popen")
    def test_interrupt_stops_only_this_service(self, popen, stop, signals):
        popen.return_value.__enter__.return_value.wait.side_effect = KeyboardInterrupt
        with mock.patch.object(b, "CACHE", self.group):
            self.assertEqual(b.run(256, 80, ["true"]), 130)
        unit = next(x.split("=")[1] for x in popen.call_args.args[0] if x.startswith("--unit="))
        self.assertRegex(unit, b.UNIT)
        stop.assert_called_once_with(["systemctl", "--user", "stop", unit], timeout=100)
        self.assertEqual(list(self.group.glob("job-*")), [])


if __name__ == "__main__":
    unittest.main()
