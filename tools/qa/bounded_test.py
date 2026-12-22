"""CPU-only unit tests. No service, build or client is launched."""
from pathlib import Path
import shlex
import tempfile
import unittest
from unittest import mock

import bounded as b


class Admission(unittest.TestCase):
    def setUp(self):
        (Path.home()/".cache").mkdir(exist_ok=True)  # absent on fresh CI runners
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

        self.stats(self.group)

    def stats(self, group, **values):
        fields = dict(file=0, inactive_file=0, file_dirty=0, file_writeback=0, shmem=0, file_mapped=0)
        fields.update(values)
        (group / "memory.stat").write_text("".join(f"{k} {v*b.MIB}\n" for k, v in fields.items()))

    def admit(self, mib=2048, unit=None):
        b.admission(self.group, mib*b.MIB, unit, self.proc)

    def reserve(self, unit, mib):
        job = self.group / unit
        job.mkdir()
        (job / "memory.max").write_text(str(mib*b.MIB))
        (job / "memory.current").write_text("0")
        (job / "memory.swap.max").write_text(str(64*b.MIB))
        self.stats(job)
        return job

    def elastic(self):
        for name, value in (("memory.max", "max"), ("memory.high", "max"), ("cpu.max", "1200000 100000")):
            (self.group/name).write_text(value)
        (self.proc/"meminfo").write_text("MemAvailable: 24576000 kB\n")
        cache = self.group.parent/"allocations"
        cache.mkdir()
        change = mock.patch.object(b, "CACHE", cache)
        change.start()
        self.addCleanup(change.stop)

    def test_elastic_six_seats_and_simultaneous_workers(self):
        self.elastic()
        for i in range(6):
            unit = f"mineagentqa-{i:032x}.service"
            job = self.reserve(unit, 2048)
            (job/"memory.max").write_text("max")
            if i < 5:
                self.admit()
        with self.assertRaisesRegex(RuntimeError, "Six Horizon"):
            self.admit()
        (self.proc/"self/cgroup").write_text(f"0::/user.slice/{b.SLICE}/{unit}")
        self.admit(unit=unit)
        with self.assertRaisesRegex(RuntimeError, "Six Horizon"):
            b.admission(self.group, 2048*b.MIB, unit, self.proc, slots=2)

    def test_elastic_external_clients_and_duel(self):
        self.elastic()
        self.reserve(self.unit, 2048)
        folder = b.workspace(self.unit)
        folder.mkdir()
        (folder/"allocation").write_text("2048 2")
        for i in range(5):
            client = self.proc/str(i+10)
            client.mkdir()
            (client/"comm").write_text("horizon-client")
            (client/"cgroup").write_text("0::/" + (self.unit if i == 0 else "external"))
            if i < 4:
                self.admit()
        with self.assertRaisesRegex(RuntimeError, "Six Horizon"):
            self.admit()

    def test_cold_swap_is_not_memory_pressure_in_elastic_profile(self):
        self.elastic()
        (self.group/"memory.swap.current").write_text(str(140*b.MIB))
        self.admit()
        (self.group/"memory.pressure").write_text("some avg10=6\nfull avg10=0\n")
        with self.assertRaisesRegex(RuntimeError, "pressure"):
            self.admit()

    def test_elastic_host_pressure_and_headroom(self):
        self.elastic()
        self.reserve(self.unit, 2048)
        (self.proc/"meminfo").write_text("MemAvailable: 9000000 kB\n")
        with self.assertRaisesRegex(RuntimeError, "headroom"):
            self.admit()
        (self.proc/"pressure/memory").write_text("some avg10=10\nfull avg10=0\n")
        with self.assertRaisesRegex(RuntimeError, "pressure"):
            self.admit()
        cmd = b.launch_args(self.unit, 512, 60, "/cache", ["true"], elastic=True)
        self.assertIn("--property=MemoryMax=infinity", cmd)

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

    def test_rotation_credits_only_clean_inactive_cache(self):
        (self.group / "memory.current").write_text(str(4050*b.MIB))
        self.stats(self.group, file=2400, inactive_file=2200, file_mapped=200, shmem=20)
        pit = self.reserve("mineagent-pit-view.service", 2336)
        (pit / "memory.current").write_text(str(1350*b.MIB))
        self.admit(1536)
        self.reserve("mineagent-lake-fresh.service", 1536)
        with self.assertRaisesRegex(RuntimeError, "3872 MiB reserved"):
            self.admit(256)

    def test_residual_usage_cannot_erase_hard_limit_margin(self):
        self.reserve(self.unit, 2048)
        (self.group / "memory.current").write_text(str(1024*b.MIB))
        with self.assertRaisesRegex(RuntimeError, "Residual working set"):
            self.admit(2048)
        self.admit(1536)

    def test_dirty_or_busy_pages_are_not_discounted(self):
        (self.group / "memory.current").write_text(str(3072*b.MIB))
        self.stats(self.group, file=2048, inactive_file=1024)
        self.admit()
        for key in ("file_dirty", "file_writeback", "shmem", "file_mapped"):
            self.stats(self.group, file=2048, inactive_file=1024, **{key: 1})
            with self.subTest(key=key), self.assertRaisesRegex(RuntimeError, "unreserved"):
                self.admit()

    def test_managed_jobs_must_have_memory_and_swap_caps(self):
        job = self.reserve("mineagent-lab.service", 768)
        self.admit()
        for key, value in (("memory.max", "max"), ("memory.swap.max", "max"),
                           ("memory.swap.max", str(65*b.MIB))):
            path = job/key
            old = path.read_text()
            path.write_text(value)
            with self.subTest(key=key), self.assertRaises((ValueError, RuntimeError)):
                self.admit()
            path.write_text(old)

    def test_unused_sibling_budget_counts_towards_host_headroom(self):
        self.reserve(self.unit, 2048)
        (self.proc / "meminfo").write_text("MemAvailable: 9437184 kB")
        with self.assertRaisesRegex(RuntimeError, "pending"):
            self.admit(2048)
        self.admit(1024)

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

    def service(self, unit, suffix=""):
        (self.proc / "self/cgroup").write_text(f"0::/user.slice/{b.SLICE}/{unit}{suffix}\n")

    def test_lost_launcher_preserves_claim_until_service_cleanup(self):
        with mock.patch.object(b, "CACHE", self.group), mock.patch.object(b.subprocess, "Popen") as popen:
            child = popen.return_value.__enter__.return_value

            def lose_launcher(timeout):
                cmd = popen.call_args.args[0]
                unit = next(a.split("=")[1] for a in cmd if a.startswith("--unit="))
                post = next(a.split("=", 2)[2] for a in cmd if a.startswith("--property=ExecStopPost="))
                self.assertEqual(shlex.split(post), [b.sys.executable, "-B", str(Path(b.__file__).resolve()),
                                                     "--cleanup", unit])
                self.service(unit)
                folder = b.workspace(unit)
                with mock.patch.dict(b.os.environ, TMPDIR=str(folder)):
                    b.claim_workspace(unit, self.proc)
                    b.check_workspace(unit, claimed=True)
                (folder / "scratch").write_text("running")
                return 143

            child.wait.side_effect = lose_launcher
            self.assertEqual(b.run(512, 60, ["true"]), 143)
            folder, = self.group.glob("job-*")
            self.assertEqual((folder / "scratch").read_text(), "running")
            unit = next(folder.glob("*.claimed")).stem
            saved = self.group / "untouched"
            saved.write_text("keep")
            (folder / "external").symlink_to(saved)
            self.service(unit, "/.control")
            with mock.patch.dict(b.os.environ, TMPDIR=str(folder)):
                b.cleanup_worker(unit, self.proc)
                b.cleanup_worker(unit, self.proc)
            self.assertFalse(folder.exists())
            self.assertEqual(saved.read_text(), "keep")

    def test_private_workspace_guards_and_cancellation(self):
        with mock.patch.object(b, "CACHE", self.group):
            folder = b.workspace(self.unit)
            folder.mkdir(mode=0o700)
            permit = folder / self.unit
            permit.touch(mode=0o600)
            self.service(self.unit.replace("0", "1"))
            with mock.patch.dict(b.os.environ, TMPDIR=str(folder)):
                with self.assertRaisesRegex(RuntimeError, "outside"):
                    b.claim_workspace(self.unit, self.proc)
                self.service(self.unit)
                b.release_unclaimed(permit)
                with self.assertRaisesRegex(RuntimeError, "cancelled"):
                    b.claim_workspace(self.unit, self.proc)
                b.cleanup_worker(self.unit, self.proc)
                self.assertTrue(folder.is_dir())

    def test_foreign_path_unit_or_marker_never_removed(self):
        with mock.patch.object(b, "CACHE", self.group):
            self.service(self.unit)
            folder = b.workspace(self.unit)
            folder.mkdir(mode=0o700)
            other = self.group / "job-other"
            other.mkdir(mode=0o700)
            marker = folder / (self.unit + ".claimed")
            with mock.patch.dict(b.os.environ, TMPDIR=str(folder)):
                with self.assertRaisesRegex(RuntimeError, "cancelled"):
                    b.cleanup_worker(self.unit, self.proc)
                (other / "save").touch(mode=0o600)
                marker.symlink_to(other / "save")
                with self.assertRaisesRegex(RuntimeError, "marker"):
                    b.cleanup_worker(self.unit, self.proc)
                marker.unlink()
                marker.touch(mode=0o600)
                self.service(self.unit.replace("0", "1"))
                with self.assertRaisesRegex(RuntimeError, "outside"):
                    b.cleanup_worker(self.unit, self.proc)
                self.service(self.unit)
                with self.assertRaisesRegex(RuntimeError, "Invalid"):
                    b.cleanup_worker("../" + self.unit, self.proc)
                with mock.patch.dict(b.os.environ, TMPDIR=str(other)), self.assertRaises(RuntimeError):
                    b.cleanup_worker(self.unit, self.proc)
                self.assertTrue(folder.is_dir())
                self.assertTrue((other / "save").exists())

    def test_spawn_refusal_reclaims_unclaimed_workspace(self):
        with mock.patch.object(b, "CACHE", self.group), \
                mock.patch.object(b.subprocess, "Popen", side_effect=OSError("launch failed")):
            with self.assertRaisesRegex(OSError, "launch failed"):
                b.run(512, 60, ["true"])
            self.assertFalse(list(self.group.glob("job-*")))

    def test_job_teardown_and_status(self):
        args = ["echo", "a b", "$VAR"]
        with mock.patch.object(b, "CACHE", self.group), mock.patch.object(b.subprocess, "Popen") as popen:
            popen.return_value.__enter__.return_value.wait.return_value = 7
            self.assertEqual(b.run(768, 120, args), 7)
        cmd = popen.call_args.args[0]
        self.assertEqual(cmd[-3:], args)
        self.assertIn("--property=MemoryMax=768M", cmd)
        self.assertIn("--property=MemorySwapMax=64M", cmd)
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
        stop.return_value.returncode = 0
        popen.return_value.__enter__.return_value.wait.side_effect = KeyboardInterrupt
        with mock.patch.object(b, "CACHE", self.group):
            self.assertEqual(b.run(256, 80, ["true"]), 130)
        unit = next(x.split("=")[1] for x in popen.call_args.args[0] if x.startswith("--unit="))
        self.assertRegex(unit, b.UNIT)
        stop.assert_called_once_with(["systemctl", "--user", "stop", unit], timeout=100)
        self.assertEqual(list(self.group.glob("job-*")), [])


    @mock.patch.object(b.subprocess, "run")
    @mock.patch.object(b.subprocess, "Popen")
    def test_sigterm_during_spawn_revokes_launch_and_retries_stop(self, popen, stop):
        child = popen.return_value.__enter__.return_value
        timeout = b.subprocess.TimeoutExpired("launch", 0.5)
        child.wait.side_effect = timeout
        original = b.signal.getsignal(b.signal.SIGTERM)

        def spawn(cmd, **kwargs):
            unit = next(x.split("=")[1] for x in cmd if x.startswith("--unit="))
            folder = next(x.split("=", 2)[2] for x in cmd if x.startswith("--setenv=TMPDIR="))
            with mock.patch.dict(b.os.environ, TMPDIR=folder):
                b.check_workspace(unit)
            b.signal.getsignal(b.signal.SIGTERM)(b.signal.SIGTERM, None)
            return popen.return_value

        def stopping(cmd, **kwargs):
            b.signal.getsignal(b.signal.SIGHUP)(b.signal.SIGHUP, None)
            folder, = self.group.glob("job-*")
            with mock.patch.dict(b.os.environ, TMPDIR=str(folder)), self.assertRaisesRegex(RuntimeError, "cancelled"):
                b.check_workspace(cmd[-1])
            return mock.Mock(returncode=int(stop.call_count == 1))

        popen.side_effect = spawn
        stop.side_effect = stopping
        with mock.patch.object(b, "CACHE", self.group):
            self.assertEqual(b.run(512, 60, ["true"]), 130)
        self.assertEqual(stop.call_count, 2)
        self.assertEqual(stop.call_args_list[0], stop.call_args_list[1])
        self.assertEqual(b.signal.getsignal(b.signal.SIGTERM), original)
        self.assertFalse(list(self.group.glob("job-*")))


if __name__ == "__main__":
    unittest.main()
