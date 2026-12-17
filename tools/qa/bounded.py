"""Run one foreground build/test inside the shared MineAgent systemd slice."""
import argparse
import json
import math
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import stat
import uuid

SLICE = "mineagentqa.slice"
MIB = 1024 ** 2
HIGH = 4096 * MIB
CACHE = Path.home() / ".cache/horizon-mineagent/tmp"
CGROUP = Path("/sys/fs/cgroup")
UNIT = re.compile(r"mineagentqa-[0-9a-f]{32}\.service")
MANAGED = re.compile(r"mineagent-[a-z0-9][a-z0-9-]*\.service")
STOP_SIGNALS = (signal.SIGINT, signal.SIGTERM, signal.SIGHUP)
# Preserve the invoking private desktop, QA profile and command search path.
DESKTOP = ("DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "SWAYSOCK")
FORWARD = ("PATH", "MQ_INSTANCE", "MINEAGENT_INSTANCE", "LAB_COUNT", "RUSTUP_HOME", "CARGO_HOME")


class PendingHeadroom(RuntimeError):
    """Other admitted jobs may still consume their reserved working sets."""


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
    if (group / "memory.max").read_text().strip() == "max":
        require((group / "memory.high").read_text().strip() == "max"
                and (group / "memory.swap.max").read_text().strip() == str(256*MIB),
                "Incomplete elastic QA profile")
        quota, period = map(int, (group / "cpu.max").read_text().split())
        require(period > 0 and quota == 12 * period, "Unexpected elastic CPU quota")
        return True
    # Verify the kernel's actual cgroup v2 limits, including after a reboot.
    for name, expected in (("memory.high", HIGH), ("memory.max", 5120*MIB),
                           ("memory.swap.max", 256*MIB)):
        require((group / name).read_text().strip() == str(expected), f"Unsafe {SLICE} {name}")
    quota, period = map(int, (group / "cpu.max").read_text().split())
    require(period > 0 and quota == 4 * period, f"Unsafe {SLICE} CPU limit")


def pressure(path, *, running_with_reserve=False, ample=False):
    rows = {row.split()[0]: dict(item.split("=") for item in row.split()[1:])
            for row in path.read_text().splitlines()}
    quiet = True
    for key, cap in (("some", 5), ("full", 2)):
        value = float(rows[key]["avg10"])
        if running_with_reserve:
            # Only existing clients with ample host memory and healthy
            # local pressure may ride out a short system-wide spike.
            avg = float(rows[key]["avg60"])
            # A decaying minute average alone can outlast the stall.
            # Keep the acute cap and reject sustained current pressure.
            # With 12 GiB available and negligible QA stalls, a host-only
            # burst can span a minute. Still stop on acute or long pressure.
            long_avg = float(rows[key]["avg300"]) if ample else cap
            require(math.isfinite(long_avg) and long_avg >= 0, "Invalid long pressure")
            require(math.isfinite(avg) and avg >= 0 and (avg < cap or value < cap or long_avg < cap),
                    f"Sustained memory pressure at {path}: {key} {avg}%")
            cap *= 2.5
        require(math.isfinite(value) and 0 <= value < cap, f"Memory pressure at {path}: {key} {value}%")
        quiet &= value < 0.1
    return quiet


def working_set(group):
    # Exited game/build cgroups can leave substantial disk cache charged
    # to the parent. Credit only cold file pages, conservatively withholding
    # all dirty, writeback, shared and mapped pages from the estimate.
    current = int((group / "memory.current").read_text())
    stats = dict(row.split() for row in (group / "memory.stat").read_text().splitlines())
    cold = min(int(stats["inactive_file"]), int(stats["file"]))
    protected = sum(int(stats[k]) for k in ("file_dirty", "file_writeback", "shmem", "file_mapped"))
    require(0 <= cold <= current and protected >= 0, "Inconsistent memory statistics")
    return current - max(0, cold - protected)


def allocation(child):
    # Previously launched, single-client jobs may have no reservation file.
    f = workspace(child.name) / "allocation"
    if not f.exists():
        return 2048*MIB, 1
    mib, slots = map(int, f.read_text().split())
    require(256 <= mib <= 4096 and slots in (1, 2), "Invalid job estimate")
    return mib*MIB, slots


def check_sessions(group, unit, slots, proc):
    # Count reservations as well as live clients so overlapping launches
    # cannot both claim the sixth seat. Budget one seat even for builds.
    reservations = {}
    for child in group.iterdir():
        if child.is_dir() and child.name != unit:
            reservations[child.name] = allocation(child)[1] if UNIT.fullmatch(child.name) else 1
    live = {}
    for process in proc.glob("[0-9]*"):
        try:
            if (process / "comm").read_text().strip() != "horizon-client":
                continue
            name = Path((process / "cgroup").read_text().strip()).name
        except (ProcessLookupError, FileNotFoundError):
            continue
        live[name] = live.get(name, 0) + 1
    occupied = sum(max(live.get(k, 0), reservations.get(k, 0)) for k in live.keys() | reservations.keys())
    require(occupied + slots <= 6, "Six Horizon sessions reserved or running")


def job_limit(child, elastic=False):
    if elastic and (child / "memory.max").read_text().strip() == "max":
        require(UNIT.fullmatch(child.name), "Unlimited unmanaged worker")
        return allocation(child)[0]
    cap = int((child / "memory.max").read_text())
    swap = int((child / "memory.swap.max").read_text())
    require(0 < cap <= HIGH and 0 <= swap <= 64*MIB, f"Unsafe job limits for {child.name}")
    return cap


def admission(group, requested, unit=None, proc=Path("/proc"), slots=1):
    require(256*MIB <= requested <= HIGH, "Choose --mib between 256 and 4096")
    elastic = limits(group)
    if elastic:
        check_sessions(group, unit, slots, proc)
    pressure(proc / "pressure/memory")
    pressure(group / "memory.pressure")
    available = next(line for line in (proc / "meminfo").read_text().splitlines()
                     if line.startswith("MemAvailable:"))
    _, amount, scale = available.split()
    require(scale == "kB" and int(amount)*1024 >= 6144*MIB + requested,
            "Host needs 6 GiB of available memory beyond the job's budget")
    used = working_set(group)
    # A resident swap charge can persist long after any paging has stopped.
    # The elastic profile already enforces kernel swap ceilings and checks
    # both host and group pressure above. Keep the base profile unchanged.
    if not elastic:
        require(int((group / "memory.swap.current").read_text()) < 128*MIB,
                "QA slice is already swapping")
    # Check twice. Inside the service every concurrent launch has its own
    # kernel-visible reservation before the payload is allowed to execute.
    if unit is not None:
        require(UNIT.fullmatch(unit), "Invalid test unit")
        own = group / unit
        require((proc / "self/cgroup").read_text().strip() == "0::/" + str(own.relative_to(CGROUP)),
                "Worker is outside its assigned cgroup")
        require(job_limit(own, elastic) == requested, "Unexpected worker limit")
        used = max(0, used - int((own / "memory.current").read_text()))
    reserved = pending = 0
    for child in group.iterdir():
        if not child.is_dir() or child.name == unit:
            continue
        require(UNIT.fullmatch(child.name) or MANAGED.fullmatch(child.name),
                f"Unmanaged job in {SLICE}: {child.name}")
        cap = job_limit(child, elastic)
        reserved += cap
        # Another job may still be starting. Its unspent allocation can
        # disappear from MemAvailable before this worker reaches peak use.
        pending += max(0, cap - working_set(child))
    require(elastic or max(reserved, used) + requested <= HIGH,
            f"QA slice has insufficient unreserved memory ({reserved//MIB} MiB reserved, "
            f"{used//MIB} MiB working set, {requested//MIB} MiB requested)")
    # Charge residual non-reclaimable memory even when idle workers hold
    # larger reservations. Keep 256 MiB below the slice's hard stop.
    require(elastic or used + pending + requested <= 4864*MIB,
            "Residual working set leaves insufficient room below the slice hard limit")
    if int(amount)*1024 < 6144*MIB + requested + pending:
        raise PendingHeadroom("Host lacks 6 GiB headroom for all pending job allocations")


def disk_cache():
    CACHE.mkdir(mode=0o700, parents=True, exist_ok=True)
    require(CACHE.resolve() == CACHE and CACHE.stat().st_uid == os.getuid()
            and not CACHE.stat().st_mode & 0o022, "Unsafe QA cache directory")
    fs = output("findmnt", "-n", "-o", "FSTYPE", "--target", CACHE)
    require(fs in {"ext4", "btrfs", "xfs", "zfs", "f2fs"}, f"Expected disk cache, found {fs!r}")
    require(shutil.disk_usage(CACHE).free >= 4096*MIB, "Less than 4 GiB free on QA volume")


def launch_args(unit, mib, runtime, folder, argv, elastic=False):
    # ExecStopPost belongs to the service manager, not to the terminal.
    # Keep the actual payload as MainPID so KillMode=mixed still lets it save.
    cleanup = [sys.executable, "-B", str(Path(__file__).resolve()), "--cleanup", unit]
    post = " ".join(json.dumps(arg, ensure_ascii=False) for arg in cleanup)
    return [
        "systemd-run", "--user", "--wait", "--collect", "--quiet", "--pipe", "--same-dir",
        "--expand-environment=no", "--service-type=exec", "--slice=" + SLICE, "--unit=" + unit,
        "--property=ExecStopPost=" + post,
        "--property=KillMode=mixed", "--property=TimeoutStopSec=90s",
        f"--property=RuntimeMaxSec={runtime}s", ("--property=MemoryMax=infinity" if elastic else f"--property=MemoryMax={mib}M"),
        "--property=MemorySwapMax=64M", "--property=OOMPolicy=kill", "--property=UMask=0077",
        *(f"--setenv={key}" if key in os.environ else f"--setenv={key}=" for key in DESKTOP),
        *(f"--setenv={key}" for key in FORWARD if key in os.environ),
        f"--setenv=TMPDIR={folder}", f"--setenv=CARGO_TARGET_DIR={folder}/target",
        "--setenv=CARGO_BUILD_JOBS=2", "--", sys.executable, "-B", str(Path(__file__).resolve()),
        "--inside", unit, "--mib", str(mib), "--", *argv,
    ]


def workspace(unit):
    require(UNIT.fullmatch(unit), "Invalid QA unit")
    return CACHE / ("job-" + unit.removeprefix("mineagentqa-").removesuffix(".service"))


def check_workspace(unit, *, claimed=False):
    folder = workspace(unit)
    marker = folder / (unit + ".claimed" if claimed else unit)
    require(Path(os.environ["TMPDIR"]) == folder and folder.resolve() == folder
            and folder.is_dir() and folder.stat().st_uid == os.getuid()
            and not folder.stat().st_mode & 0o077 and marker.is_file(),
            "Job was cancelled or lost its private workspace")
    info = marker.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
            and not info.st_mode & 0o077 and info.st_nlink == 1, "Unsafe workspace marker")
    return marker


def verify_service(unit, proc):
    require(UNIT.fullmatch(unit), "Invalid QA unit")
    membership = (proc / "self/cgroup").read_text().strip()
    require(membership.startswith("0::/")
            and membership.removesuffix("/.control").endswith(f"/{SLICE}/{unit}"),
            "Worker is outside its assigned service")


def claim_workspace(unit, proc=Path("/proc")):
    # Atomic with respect to the launcher's revocation. A losing worker
    # must never start the payload after its scratch has been withdrawn.
    verify_service(unit, proc)
    permit = check_workspace(unit)
    permit.rename(permit.with_suffix(".service.claimed"))


def release_unclaimed(permit):
    try:
        permit.rename(permit.with_suffix(".service.revoked"))
    except FileNotFoundError:
        pass


def cleanup_worker(unit, proc=Path("/proc")):
    # Do not re-run admission: the slice may be at its limit or the disk full.
    # No cache sweep, and no references to another job or the user's saves.
    folder = workspace(unit)
    verify_service(unit, proc)
    if not folder.exists() or (folder / (unit + ".revoked")).exists():
        return
    check_workspace(unit, claimed=True)
    shutil.rmtree(folder)


def stop_job(child, unit, permit):
    # A signal can arrive before systemd-run registers its service. Revoke
    # permission to exec, then retry stop until the unit or launcher settles.
    release_unclaimed(permit)
    while True:
        try:
            stopped = subprocess.run(["systemctl", "--user", "stop", unit], timeout=100)
            if stopped.returncode == 0:
                return
        except subprocess.TimeoutExpired:
            pass
        try:
            child.wait(timeout=0.5)
            return
        except subprocess.TimeoutExpired:
            continue


def run(mib, runtime, argv, elastic=False, slots=1):
    unit = f"mineagentqa-{uuid.uuid4().hex}.service"
    print(f"{unit} under {SLICE}, {mib} MiB reserved", file=sys.stderr, flush=True)
    # Never raise from a signal handler while Popen is creating the launcher
    # or cleanup is waiting for the client's save. Repeated signals are safe.
    cancelled = False

    def interrupt(signum, frame):
        nonlocal cancelled
        cancelled = True

    previous = {sig: signal.signal(sig, interrupt) for sig in STOP_SIGNALS}
    try:
        folder = workspace(unit)
        folder.mkdir(mode=0o700)
        permit = folder / unit
        try:
            permit.touch(mode=0o600, exist_ok=False)
        except OSError:
            folder.rmdir()
            raise
        try:
            if elastic:
                (folder / "allocation").write_text(f"{mib} {slots}\n")
            cmd = launch_args(unit, mib, runtime, folder, argv, elastic)
            if cancelled:
                return 130
            with subprocess.Popen(cmd, start_new_session=True) as child:
                while not cancelled:
                    try:
                        return child.wait(timeout=0.5)
                    except subprocess.TimeoutExpired:
                        continue
                    except KeyboardInterrupt:
                        cancelled = True
                stop_job(child, unit, permit)
                return 130
        finally:
            # A launcher exit need not imply a service exit. Only remove
            # scratch here when no service could have claimed it.
            release_unclaimed(permit)
            if permit.with_suffix(".service.revoked").is_file():
                shutil.rmtree(folder)
    finally:
        for sig, handler in previous.items():
            signal.signal(sig, handler)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mib", type=int, default=2048, help="Estimated peak MiB (also enforced in the legacy profile)")
    parser.add_argument("--seconds", type=int, default=15000, help="Outer wall-clock limit, including cleanup")
    parser.add_argument("--check", action="store_true", help="Check admission without starting a job")
    parser.add_argument("--inside", help=argparse.SUPPRESS)
    parser.add_argument("--cleanup", help=argparse.SUPPRESS)
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    argv = args.command[1:] if args.command[:1] == ["--"] else args.command
    if args.cleanup:
        require(not argv and not args.inside and not args.check, "Unexpected cleanup options")
        cleanup_worker(args.cleanup)
        return 0
    require(1 <= args.seconds <= 86400, "Expected --seconds between 1 and 86400")
    require(bool(argv) != args.check, "Use --check or provide -- COMMAND [ARG ...]")
    if args.inside:
        require(not args.check, "Unexpected worker options")
        claim_workspace(args.inside)
    group = group_path()
    elastic = limits(group)
    slots = 2 if any(Path(a).name == "duel.py" for a in argv) else 1
    admission(group, args.mib * MIB, args.inside, slots=slots)
    disk_cache()
    if args.check:
        print(f"{SLICE} can admit {args.mib} MiB")
        return 0
    if args.inside:
        check_workspace(args.inside, claimed=True)
        os.execvp(argv[0], argv)
    return run(args.mib, args.seconds, argv, elastic, slots)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (RuntimeError, OSError, KeyError, StopIteration, ValueError, subprocess.SubprocessError) as exc:
        sys.exit(f"Bounded QA refused or failed: {exc}")
