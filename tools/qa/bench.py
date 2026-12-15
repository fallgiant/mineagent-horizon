"""Destructive QA on five already running private FleetLab worlds.

--quick repeats the original smoke plan. --full adds every registered case,
including every combat kit and skill in each mode. Run with -B from any cwd.
Stdout and results.json contain the same report. Raw streams stay in the run
directory. The advisory lock excludes other bench runs, not manual QA clients.
"""
import argparse
import concurrent.futures as cf
import fcntl
import json
import os
from pathlib import Path
import re
import shlex
import signal
import subprocess
import sys
import tempfile
import time

from lab import LABS, LOG, check

ROOT = Path(__file__).resolve().parent
TIMEOUT = 240
QUICK = [
    ["scenarios.py clear_area clear_area"],
    ["scenarios.py pillar bridge"],
    ["scenarios.py eat lava"],
    ["scenarios.py self_defense creeper"],
    ["scenarios.py fall_clutch_20 fall_clutch"],
]
# Pin the inventory independently of observed output. A dropped test must fail.
CASES = {
    "campaign": "chain floor budget cancel shelter armor pocket",
    "expedition_chain": "iron pool frame transit",
    "parkour": "walk_gap sprint_two sprint_three double_gap rise_gap ladder_east ladder_west",
    "speedbridge": "diagonal_se diagonal_sw diagonal_nw diagonal_ne straight_e straight_w straight_s straight_n tower",
    "combat_matrix": "sword axe shield mace cobweb fire bow crossbow trident auto",
    "combat_skills": "drop wind elytra crystal",
    "flight_test": "reserve ceiling runway",
    "missions": "route cancel missing logs limits planks food provision iron",
    "building": "repair shortage occupied unsupported",
    "navigation": "wall changed_wall changed_floor dry_route half_slabs step_up reserve turn_back lava_channel magma_appears web_detour protected_detour",
    "utility": "hotbar transfer clicks placement discards invalid_inputs",
    "expedition": "locate missing explore immature seedless harvest_only wheat carrots potatoes beetroots nether_wart turn_carrots turn_potatoes turn_beetroots",
    "underground": "underfoot_stone underfoot_log covered_stone covered_log buried_stone buried_log",
    "field": "craft craft_table craft_borrow craft_short smelt smelt_food smelt_occupied smelt_interrupt inventory_sort hunger food_cancel oxygen mine_pickup rollback cancel_resume",
    "rescue": "fall20 fall30 slime lava",
    "scenarios": "clear_area pillar bridge fall_clutch fall_clutch_20 lava eat self_defense creeper",
}
COMBAT = {"combat_matrix": "style", "combat_skills": "test"}
MODES = ("legit", "insane")
FIELD = {"campaign", "expedition_chain", "building", "utility", "field", "underground"}


def full_plan():
    plan = [lane.copy() for lane in QUICK]
    index = 0
    for suite, cases in CASES.items():
        if suite == "scenarios":
            continue
        for mode in MODES if suite in COMBAT else ("",):
            # Flight has no selector and always emits three records.
            for case in [""] if suite == "flight_test" else cases.split():
                command = " ".join(part for part in (suite + ".py", mode, case) if part)
                plan[index % len(plan)].append(command)
                index += 1
    return plan


def job(instance, command):
    script, *args = shlex.split(command)
    suite = script.removesuffix(".py")
    if suite not in CASES or script != suite + ".py":
        raise ValueError(f"unsupported script {script}")
    mode = None
    if suite in COMBAT:
        if not args or args[0] not in MODES:
            raise ValueError(command)
        mode = args.pop(0)
        if not args and suite == "combat_matrix":
            args = "sword axe shield mace bow".split()
        if not args:
            raise ValueError(command)
    if (suite == "flight_test" and args) or not set(args) <= set(CASES[suite].split()):
        raise ValueError(command)
    return dict(instance=instance, command=command, suite=suite, mode=mode,
                expected=args or CASES[suite].split(), status="skipped", rows=[])


def unique_object(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON key")
    return obj


def invalid_number(value):
    raise ValueError(f"invalid JSON number {value}")


def parse(run, output):
    suite, instance = run["suite"], run["instance"]
    lines = output.splitlines()
    names = run["expected"]
    summary = suite in FIELD or suite == "scenarios"
    if len(lines) != len(names) + int(summary):
        raise ValueError(f"expected {len(names)} cases and {int(summary)} summaries, got {len(lines)} lines")
    failed = []
    for name, line in zip(names, lines):
        if suite == "scenarios":
            match = re.fullmatch(r"(PASS|FAIL) (\w+) \| (.+)", line)
            if not match:
                raise ValueError("malformed scenario")
            prefix, actual, evidence = match.groups()
            passed = prefix == "PASS"
            if name == "fall_clutch" and (passed or actual == "fall_clutch_30"):
                name = "fall_clutch_30"
            row = dict(case=actual, passed=passed, evidence=evidence)
        else:
            if suite in COMBAT:
                prefix, _, line = line.partition(" ")
            row = json.loads(line, object_pairs_hook=unique_object, parse_constant=invalid_number)
            if not isinstance(row, dict):
                raise ValueError("expected JSON object")
            json.dumps(row, allow_nan=False)
            if row.get("instance", instance) != instance:
                raise ValueError("wrong instance")
            if suite in FIELD | {"navigation", "parkour", "speedbridge", "expedition"} and "instance" not in row:
                raise ValueError("missing instance")
            actual = row[COMBAT.get(suite, "scenario" if suite in FIELD else "case")]
            passed = row["ok" if suite in FIELD else "passed"]
            if type(passed) is not bool or (passed and row.get("error")):
                raise ValueError("invalid verdict")
            if suite in COMBAT:
                if row["mode"] != run["mode"] or prefix != ("PASS" if passed else "FAIL"):
                    raise ValueError("combat mode or verdict mismatch")
        if actual != name:
            raise ValueError(f"expected {name}, got {actual}")
        run["rows"].append(row)
        if not passed:
            failed.append(name)
    if suite in FIELD:
        totals = json.loads(lines[-1], object_pairs_hook=unique_object)
        if totals != dict(instance=instance, total=len(names), failed=failed) or type(totals["total"]) is not int:
            raise ValueError("field summary mismatch")
    elif suite == "scenarios" and lines[-1] != f"summary {len(names)-len(failed)} / {len(names)}":
        raise ValueError("scenario summary mismatch")
    return failed


def snapshot(name):
    state = check(name)  # checks private local FleetLab and bridge identity
    if state["instance"] != name or state["epoch"] is None:
        raise RuntimeError(f"wrong bridge for {name}")
    return state


def execute(run, base, lock):
    name = run["instance"]
    env = dict(os.environ, MQ_INSTANCE=name, PYTHONDONTWRITEBYTECODE="1", PYTHONOPTIMIZE="0")
    with base.with_suffix(".out").open("wb") as out, base.with_suffix(".err").open("wb") as err:
        # Keep the lock in the child even if the coordinator is interrupted.
        with subprocess.Popen([sys.executable, "-u", *shlex.split(run["command"])],
                              cwd=ROOT, env=env, stdout=out, stderr=err, stdin=subprocess.DEVNULL,
                              start_new_session=True, pass_fds=(lock,)) as proc:
            try:
                run["returncode"] = proc.wait(timeout=TIMEOUT)
            except subprocess.TimeoutExpired:
                os.killpg(proc.pid, signal.SIGKILL)
                run["returncode"] = proc.wait()
                raise
    return parse(run, base.with_suffix(".out").read_text(encoding="utf-8"))


def lane(jobs, initial, folder, lock):
    name = initial["instance"]
    last_tick = initial["tick"]
    for i, run in enumerate(jobs):
        start = time.monotonic()
        run.update(status="failed", log=f"{name}-{i:03}")
        try:
            before = snapshot(name)
            if before["epoch"] != initial["epoch"] or before["tick"] < last_tick:
                raise RuntimeError("world restarted")
            failed = execute(run, folder / run["log"], lock)
            after = snapshot(name)
            if after["epoch"] != before["epoch"] or after["tick"] <= before["tick"]:
                raise RuntimeError("world restarted or stalled")
            last_tick = after["tick"]
            run.update(startTick=before["tick"], endTick=after["tick"])
            if failed or run["returncode"]:
                run["error"] = f"failed cases {failed}, exit {run['returncode']}"
                if run["returncode"] != 1 or not failed:
                    break
            else:
                run["status"] = "passed"
        except Exception as exc:
            run["error"] = f"{type(exc).__name__}: {exc}"
            break  # Never reuse a world after a timeout or uncertain teardown.
        finally:
            run["seconds"] = round(time.monotonic() - start, 4)


def batch(plan):
    start = time.monotonic()
    folder = Path(tempfile.mkdtemp(dir=LOG, prefix=time.strftime("%Y%m%d-%H%M%S-")))
    report = dict(directory=str(folder), runs=[], passed=False)
    try:
        plan = list(plan)
        if not 1 <= len(plan) <= len(LABS) or len(set(LABS)) != 5:
            raise ValueError("expected one to five distinct lanes")
        lanes = [[job(name, cmd) for cmd in commands] for name, commands in zip(LABS, plan)]
        report["runs"] = runs = [run for jobs in lanes for run in jobs]
        if not runs:
            raise ValueError("empty plan")
        with (LOG / "bench.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            active = [(jobs, snapshot(jobs[0]["instance"])) for jobs in lanes if jobs]
            report["worlds"] = [state for _, state in active]
            if len({state["epoch"] for _, state in active}) != len(active):
                raise RuntimeError("shared control epoch")
            with cf.ThreadPoolExecutor(max_workers=5) as pool:
                futures = [pool.submit(lane, jobs, state, folder, lock.fileno()) for jobs, state in active]
                for future in futures:
                    future.result()
        report["passed"] = all(run["status"] == "passed" for run in runs)
    except Exception as exc:
        report["error"] = f"{type(exc).__name__}: {exc}"
    report["commands"] = {
        status: sum(run["status"] == status for run in report["runs"])
        for status in ("passed", "failed", "skipped")
    }
    report.update(seconds=round(time.monotonic() - start, 4),
                  expected=sum(len(r["expected"]) for r in report["runs"]),
                  received=sum(len(r["rows"]) for r in report["runs"]))
    result = json.dumps(report, allow_nan=False, indent=2)
    (folder / "results.json").write_text(result + "\n")
    print(result, flush=True)
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--quick", action="store_true", help="original ten smoke trials (default)")
    group.add_argument("--full", action="store_true", help="smoke trials plus complete suite")
    options = parser.parse_args()
    raise SystemExit(int(not batch(full_plan() if options.full else QUICK)["passed"]))
