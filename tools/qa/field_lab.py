"""Run destructive QA only on one disposable private FleetLab copy per invocation.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 2400 -- python3 -B -u tools/qa/field_lab.py VERSION --suite all

Stdout is JSONL. Require exit 0 as well as every case (shutdown is checked last).
"""
import argparse
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

import course_lab as lab
from course_lab import NAME, WORLD
from field import check
import mq

# Independent inventory so a dropped case cannot silently shrink coverage.
SUITES = {
    "field": "craft craft_table craft_borrow craft_short smelt smelt_food smelt_occupied "
             "smelt_interrupt inventory_sort hunger food_cancel oxygen mine_pickup rollback cancel_resume",
    "building": "repair shortage occupied unsupported",
    "expedition": "locate missing explore immature seedless harvest_only wheat carrots potatoes "
                  "beetroots nether_wart turn_carrots turn_potatoes turn_beetroots",
    "utility": "hotbar transfer clicks placement discards invalid_inputs",
    "missions": "route cancel missing logs limits planks food provision iron",
}
SUMMARIZED = {"field", "building", "utility"}


def session(proc, epoch=None):
    check(lab.owns_control(proc, NAME), "Lost field client")
    state = mq.ctl("state", instance=NAME, timeout=5)
    server = mq.ctl("status", instance=NAME, timeout=5)["server"]
    bridge = mq.call("mineagent.bridge_status", instance=NAME, timeout=5)
    check(state["screen"] == "playing" and state["world"] == WORLD
          and state["dimension"] == server["dimension"] == lab.credits.OVERWORLD
          and server["address"] == "local" and server["players"] == ["CourseQA2"]
          and server["name"] == bridge["player"] == "CourseQA2"
          and bridge["instance"] == NAME and bridge["inWorld"] is True
          and isinstance(bridge["epoch"], str) and bridge["epoch"]
          and (epoch is None or bridge["epoch"] == epoch), "Wrong field session")
    return bridge["epoch"]


def verify_field(name, row):
    if name.startswith(("craft", "smelt")) or name in ("rollback", "cancel_resume"):
        states = {"craft_short": ["failed", "completed"], "smelt_occupied": ["failed"],
                  "cancel_resume": ["cancelled", "completed"]}.get(name, ["completed"])
        jobs = row["jobs"]
        ids = [j["id"] for j in jobs]
        check([j["state"] for j in jobs] == states and all(ids)
              and [s["id"] for s in row["starts"]] == (ids * 2 if name == "craft" else ids),
              "Wrong job history")
        if name in ("rollback", "cancel_resume"):
            check(jobs[-1]["result"]["verified"] is True and 5 <= row["partial"] < 25
                  and (len(row["restored"]) == 3 if name == "rollback" else row["atRest"] > 0),
                  "Incomplete clearance")
        else:
            inventories = {
                "craft": dict(oak_planks=4, stick=11),
                "craft_table": dict(chest=1, crafting_table=1, iron_axe=1),
                "craft_borrow": dict(bread=2), "craft_short": dict(bread=1),
                "smelt": dict(diamond_pickaxe=1, furnace=1, coal=1, iron_ingot=5),
                "smelt_food": dict(cooked_beef=1, coal=1),
                "smelt_occupied": dict(raw_iron=2, coal=1),
                "smelt_interrupt": dict(iron_ingot=2, stick=1),
            }
            check(row["inventory"] == inventories[name], "Wrong workshop inventory")
    if name in ("hunger", "food_cancel", "smelt_food"):
        check(0 < row["before"] <= 14 and row["before"] < row["after"] <= 20, "Missing meal")
    elif name == "inventory_sort":
        check(row["held"]["item"] == "minecraft:diamond_pickaxe" and any(
            a["part"] == "chest" and a["item"] == "minecraft:diamond_chestplate"
            for a in row["armor"]), "Missing equipment")
    elif name == "oxygen":
        check(row["minAir"] <= 120 and row["surface"][1] > 130, "Missing dive")
    elif name == "mine_pickup":
        check(row["inventory"]["gold_block"] == 2, "Missing drops")


def verify_expedition(name, row):
    result = row["result"]
    tool = {"locate": "goto_block", "missing": "goto_block", "explore": "explore"}.get(name, "farm")
    check(result["finished"] is True and result["tool"] == "baritone." + tool
          and len(row["end"]) == 3, "Incomplete expedition")
    if name == "missing":
        check(result["completed"] is False and result["reason"] == "block_not_found", name)
    elif name == "locate":
        check(result["completed"] is True and result["target"] == [-28, 124, 0], name)
    elif name == "explore":
        check(result["completed"] is True and result["visited"] == 4, name)
    else:
        check(row["randomTickSpeedRestored"] is True and row["phases"]
              and len(row["afterStates"]) == 2, "Missing crop evidence")
        if name in ("immature", "seedless"):
            reason = "missing_seeds" if name == "seedless" else "no_mature_crops"
            check(result["reason"] == reason and result["harvested"] == 0, name)
        else:
            expected = "air" if name == "harvest_only" else name.removeprefix("turn_") + "[age=0]"
            check(result["completed"] is True and result["harvested"] == 1
                  and result["replanted"] == int(name != "harvest_only")
                  and result["serverState"].removeprefix("minecraft:") == expected
                  and 1 <= result["harvestClicks"] <= 3 and 0 <= result["harvestHoldTicks"] <= 6,
                  "Wrong harvest")


def verify(suite, name, row):
    if suite == "field":
        verify_field(name, row)
    elif suite == "expedition":
        verify_expedition(name, row)
    elif suite == "building":
        if name == "occupied":
            check(row["starts"][0]["error"] and not row["starts"][0].get("started"), name)
        elif name == "repair":
            first, repeat = row["results"]
            check(first["completed"] and repeat["completed"]
                  and all(len(r["cells"]) == 4 and all(c["verified"] for c in r["cells"])
                          for r in (first, repeat))
                  and sum(c["placementConfirmed"] for c in first["cells"]) == 3
                  and sum(c["breakConfirmed"] for c in first["cells"]) == 1
                  and not any(c["placementConfirmed"] for c in repeat["cells"]), name)
        else:
            reason = "missing_materials" if name == "shortage" else "no_support"
            check(row["results"][0]["reason"] == reason, name)
    elif suite == "utility":
        expected = {
            "hotbar": [None] * 3,
            "transfer": [None] * 6,
            "clicks": [None, None, "cursor_occupied", None, "cursor_occupied", None, None],
            "placement": ["target_obstructed", "out_of_reach", "no_support", None, "target_occupied"],
            "discards": [None, "item_mismatch", "insufficient_items", "unsupported_guard",
                         None, None, None],
            "invalid_inputs": ["invalid_arguments"] * 8 + ["no_container", "empty_target"],
        }[name]
        actions = row["actions"]
        check([a["reply"].get("error") for a in actions] == expected and all(
            a["tool"] and (error or "stage" in a["reply"])
            for a, error in zip(actions, expected)), "Wrong inventory action results")
    elif suite == "missions":
        phase = {"cancel": "cancelled", "missing": "needs_assistance", "limits": "step_limit"}
        check(row["phase"] == phase.get(name, "completed") and type(row["steps"]) is int
              and row["steps"] >= 0 and isinstance(row["inventory"], dict)
              and (14 if name == "provision" else -1) < row["food"] <= 20, name)
        items = dict(logs=("oak_log", 2), planks=("oak_planks", 8), iron=("iron_ingot", 1),
                     food=("bread", 4), limits=("oak_log", 1))
        if name in items:
            item, count = items[name]
            actual = row["inventory"][item]
            check(actual == count if name == "limits" else actual >= count, name)


def unique(pairs):
    obj = dict(pairs)
    check(len(obj) == len(pairs), "Duplicate JSON key")
    return obj


def evidence(suite, output, epoch):
    names = SUITES[suite].split()
    summarized = suite in SUMMARIZED
    lines = output.split(b"\n")
    check(lines.pop() == b"" and len(lines) == len(names) + int(summarized),
          f"Incomplete or extra {suite} output")
    rows = [json.loads(line, object_pairs_hook=unique) for line in lines]
    if summarized:
        totals = rows.pop()
        check(totals == dict(instance=NAME, total=len(names), failed=[])
              and type(totals["total"]) is int, f"Invalid {suite} summary")
    for name, row in zip(names, rows):
        check(row["scenario" if summarized else "case"] == name
              and row["ok" if summarized else "passed"] is True and "error" not in row
              and row.get("instance", NAME if suite == "missions" else None) == NAME
              and row.get("epoch", epoch) == epoch and row.get("suite", suite) == suite
              and row.get("case", name) == name and row.get("passed", True) is True
              and row.get("ok", True) is True, f"Invalid {suite} result for {name}")
        verify(suite, name, row)
        print(json.dumps(dict(row, suite=suite, case=name, passed=True, instance=NAME, epoch=epoch),
                         allow_nan=False), flush=True)


def run_suite(proc, runtime, cancelled, suite, epoch):
    check(suite in SUITES and not cancelled() and mq.RUN == runtime/"horizon-mineagent", "Invalid field runtime")
    session(proc, epoch)
    env = dict(HOME=str(Path.home()), XDG_RUNTIME_DIR=str(runtime), MQ_INSTANCE=NAME,
               PATH="/usr/bin", LANG="C.UTF-8")
    script = Path(__file__).resolve().with_name(suite + ".py")
    with tempfile.TemporaryFile(dir=lab.CACHE) as spool:
        runner = subprocess.Popen([sys.executable, "-B", "-u", script], env=env,
                                  stdin=subprocess.DEVNULL, stdout=spool)
        try:
            deadline = time.monotonic() + 150 * len(SUITES[suite].split())
            while runner.poll() is None:
                check(not cancelled() and proc.poll() is None, "Interrupted or lost field client")
                check(time.monotonic() < deadline, f"{suite} timeout")
                time.sleep(.25)
        finally:
            lab.stop(runner)
        session(proc, epoch)
        spool.seek(0)
        output = spool.read(8 * 1024 * 1024 + 1)
        check(len(output) <= 8 * 1024 * 1024, "Oversized suite output")
        try:
            evidence(suite, output, epoch)
            check(runner.returncode == 0 and not cancelled(), f"{suite} failed or interrupted")
        except Exception:
            print(output.decode(errors="replace"), file=sys.stderr)
            raise


def run(version, cancelled, suite="all"):
    check(suite == "all" or suite in SUITES, "Unknown field suite")
    lab.private_display()
    folder = lab.build(version)
    check((lab.RESOURCES/"horizon-resources.json").is_file(), "Missing pinned resources")
    cache = lab.CACHE
    cache.mkdir(mode=0o700, exist_ok=True, parents=True)
    check(cache.resolve() == cache and cache.stat().st_uid == os.getuid()
          and not cache.stat().st_mode & 0o022, "Unsafe field workspace")
    with tempfile.TemporaryDirectory(prefix="field-", dir=cache) as home, \
            tempfile.TemporaryDirectory(prefix="field-", dir="/tmp") as tmp:
        game, runtime = Path(home), Path(tmp)
        lab.copy_world(game)
        check(not cancelled(), "Field interrupted")
        previous = mq.RUN
        mq.RUN = runtime/"horizon-mineagent"
        try:
            mq.RUN.mkdir(mode=0o700)
            proc = lab.launch(game, folder, runtime)
            try:
                lab.wait_course(proc, cancelled)
                epoch = session(proc)
                for selected in SUITES if suite == "all" else (suite,):
                    print(f"Running {selected} on {NAME}", file=sys.stderr, flush=True)
                    run_suite(proc, runtime, cancelled, selected, epoch)
            finally:
                lab.shutdown(proc, NAME)
                print(f"Field client exited {proc.returncode}", file=sys.stderr, flush=True)
            check(proc.returncode == 0 and not cancelled(), "Field shutdown failed or interrupted")
        finally:
            mq.RUN = previous
    return 0


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--suite", choices=["all", *SUITES], default="all")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        sys.exit(run(args.version, lambda: interrupted, args.suite))
    except Exception as exc:
        sys.exit(f"Field failed: {exc}")
