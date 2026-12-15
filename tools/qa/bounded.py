"""Run one foreground build/test inside the shared MineAgent systemd slice."""
import argparse
import math
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import uuid

SLICE = "mineagentqa.slice"
MIB = 1024 ** 2
HIGH = 4096 * MIB
CACHE = Path.home() / ".cache/horizon-mineagent/tmp"
CGROUP = Path("/sys/fs/cgroup")
UNIT = re.compile(r"mineagentqa-[0-9a-f]{32}\.service")
# Preserve the invoking private desktop, QA profile and command search path.
DESKTOP = ("DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "SWAYSOCK")
FORWARD = ("PATH", "MQ_INSTANCE", "MINEAGENT_INSTANCE", "LAB_COUNT", "RUSTUP_HOME", "CARGO_HOME")


def require(valid, reason):
    if not valid:
        raise RuntimeError(reason)


def output(*args):
    return subprocess.check_output(args, text=True, timeout=10).strip()


def group_path():
    raw = output("systemctl", "--user", "show", SLICE, "--property=ControlGroup", "--value")
    require(raw.startswith("/") and Path(raw).name == SLICE and ".." not in Path(raw).parts,
            f"Missing active {SLICE}. See docs/bounded-qa.md")
    return CGROUP / raw.lstrip("/")


def limits(group):
    # Verify the kernel's actual cgroup v2 limits, including after a reboot.
    for name, expected in (("memory.high", HIGH), ("memory.max", 5120*MIB),
                           ("memory.swap.max", 256*MIB)):
        require((group / name).read_text().strip() == str(expected), f"Unsafe {SLICE} {name}")
    quota, period = map(int, (group / "cpu.max").read_text().split())
    require(period > 0 and quota == 4 * period, f"Unsafe {SLICE} CPU limit")


def pressure(path):
    rows = {row.split()[0]: dict(item.split("=") for item in row.split()[1:])
            for row in path.read_text().splitlines()}
    for key, cap in (("some", 5), ("full", 2)):
        value = float(rows[key]["avg10"])
        require(math.isfinite(value) and 0 <= value < cap, f"Memory pressure at {path}: {key} {value}%")


def admission(group, requested, unit=None, proc=Path("/proc")):
    require(256*MIB <= requested <= HIGH, "Choose --mib between 256 and 4096")
    limits(group)
    pressure(proc / "pressure/memory")
    pressure(group / "memory.pressure")
    available = next(line for line in (proc / "meminfo").read_text().splitlines()
                     if line.startswith("MemAvailable:"))
    _, amount, scale = available.split()
    require(scale == "kB" and int(amount)*1024 >= 6144*MIB + requested,
            "Host needs 6 GiB of available memory beyond the job's budget")
    used = int((group / "memory.current").read_text())
    require(int((group / "memory.swap.current").read_text()) < 128*MIB,
            "QA slice is already swapping")
    # Check twice. Inside the service every concurrent launch has its own
    # kernel-visible reservation before the payload is allowed to execute.
    if unit is not None:
        require(UNIT.fullmatch(unit), "Invalid test unit")
        own = group / unit
        require((proc / "self/cgroup").read_text().strip() == "0::/" + str(own.relative_to(CGROUP)),
                "Worker is outside its assigned cgroup")
        require(int((own / "memory.max").read_text()) == requested, "Unexpected worker limit")
        used = max(0, used - int((own / "memory.current").read_text()))
    reserved = 0
    for child in group.iterdir():
        if not child.is_dir() or child.name == unit:
            continue
        require(UNIT.fullmatch(child.name), f"Unmanaged job in {SLICE}: {child.name}")
        reserved += int((child / "memory.max").read_text())
    require(max(reserved, used) + requested <= HIGH, "QA slice has insufficient unreserved memory")


def disk_cache():
    CACHE.mkdir(mode=0o700, parents=True, exist_ok=True)
    require(CACHE.resolve() == CACHE and CACHE.stat().st_uid == os.getuid()
            and not CACHE.stat().st_mode & 0o022, "Unsafe QA cache directory")
    fs = output("findmnt", "-n", "-o", "FSTYPE", "--target", CACHE)
    require(fs in {"ext4", "btrfs", "xfs", "zfs", "f2fs"}, f"Expected disk cache, found {fs!r}")
    require(shutil.disk_usage(CACHE).free >= 4096*MIB, "Less than 4 GiB free on QA volume")


def launch_args(unit, mib, runtime, folder, argv):
    return [
        "systemd-run", "--user", "--wait", "--collect", "--quiet", "--pipe", "--same-dir",
        "--expand-environment=no", "--service-type=exec", "--slice=" + SLICE, "--unit=" + unit,
        "--property=KillMode=mixed", "--property=TimeoutStopSec=90s",
        f"--property=RuntimeMaxSec={runtime}s", f"--property=MemoryMax={mib}M",
        "--property=OOMPolicy=kill", "--property=UMask=0077",
        *(f"--setenv={key}" if key in os.environ else f"--setenv={key}=" for key in DESKTOP),
        *(f"--setenv={key}" for key in FORWARD if key in os.environ),
        f"--setenv=TMPDIR={folder}", f"--setenv=CARGO_TARGET_DIR={folder}/target",
        "--setenv=CARGO_BUILD_JOBS=2", "--", sys.executable, "-B", str(Path(__file__).resolve()),
        "--inside", unit, "--mib", str(mib), "--", *argv,
    ]


def interrupted(signum, frame):
    raise KeyboardInterrupt


def run(mib, runtime, argv):
    unit = f"mineagentqa-{uuid.uuid4().hex}.service"
    print(f"{unit} under {SLICE}, {mib} MiB reserved", file=sys.stderr, flush=True)
    with tempfile.TemporaryDirectory(prefix="job-", dir=CACHE) as folder:
        cmd = launch_args(unit, mib, runtime, folder, argv)
        try:
            # Suppress the caller's Ctrl+C in systemd-run itself. Stop the
            # service's main process first so audited runners can save/quit.
            with subprocess.Popen(cmd, start_new_session=True) as child:
                try:
                    return child.wait()
                except KeyboardInterrupt:
                    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
                        signal.signal(sig, signal.SIG_IGN)
                    subprocess.run(["systemctl", "--user", "stop", unit], timeout=100)
                    return 130
        except FileNotFoundError as exc:
            raise RuntimeError("Missing systemd user tools") from exc


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mib", type=int, default=2048, help="Reserve and cap MiB for the entire job")
    parser.add_argument("--seconds", type=int, default=15000, help="Outer wall-clock limit, including cleanup")
    parser.add_argument("--check", action="store_true", help="Check admission without starting a job")
    parser.add_argument("--inside", help=argparse.SUPPRESS)
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    argv = args.command[1:] if args.command[:1] == ["--"] else args.command
    require(1 <= args.seconds <= 86400, "Expected --seconds between 1 and 86400")
    require(bool(argv) != args.check, "Use --check or provide -- COMMAND [ARG ...]")
    admission(group_path(), args.mib * MIB, args.inside)
    disk_cache()
    if args.check:
        print(f"{SLICE} can admit {args.mib} MiB")
        return 0
    if args.inside:
        os.execvp(argv[0], argv)
    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, interrupted)
    return run(args.mib, args.seconds, argv)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (RuntimeError, OSError, KeyError, StopIteration, ValueError, subprocess.SubprocessError) as exc:
        sys.exit(f"Bounded QA refused or failed: {exc}")
