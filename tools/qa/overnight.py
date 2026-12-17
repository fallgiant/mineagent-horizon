"""One bounded lane running independent fresh credits_streak series until verified 3/3.

Run via isolated_lane.py. Each rejection ends a series, including any wins
in its prefix. The world limit applies separately to all three trials.
"""
import argparse
import json
import math
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time

import bounded
import credits
import credits_lab
import credits_resume
import credits_streak as streak
from credits import check


def parse(line):
    return json.loads(line, object_pairs_hook=streak.unique_object)


class Plateau:
    """Retire stationary dry-route and fruitless fortress surveys only."""
    def __init__(self):
        self.key = self.first = self.last = None

    def observe(self, row):
        nav = row.get("navigation") or {}
        goal = row.get("lastNext") or {}
        plan = row.get("previousPlanSnapshot") or {}
        retry = row.get("phase") == "retrying"
        # A mine survey is offered to the mission between failed retries.
        # An unchanged, idle offer can bridge samples but cannot retire a run.
        # Nearby matches may be inaccessible. Keep the full goal and
        # count in the equality key and reject any actionable handoff.
        matches = goal.get("nearbyMatches")
        blocked = (type(matches) is int and matches > 0
                   and row.get("strategy") == "no_dry_survey_route"
                   and row.get("dimension") == "minecraft:overworld")
        iron = (plan.get("stage") in ("iron", "armor")
                and goal.get("lookFor") == ["iron_ore", "deepslate_iron_ore"])
        diamond = (plan.get("stage") == "eyes" and matches == 0
                   and row.get("dimension") == "minecraft:overworld"
                   and row.get("strategy") == "no_dry_survey_route"
                   and goal.get("lookFor") == ["diamond_ore", "deepslate_diamond_ore"])
        mine = (goal.get("kind") == "scout" and (iron or diamond)
                and type(matches) is int and (matches == 0 or blocked)
                and row.get("lastPhase") == "needs_assistance")
        offered = row.get("planSnapshot")
        handoff = (mine and row.get("phase") == "mission" and row.get("next") == goal
                   and isinstance(offered, dict)
                   and {k:v for k,v in offered.items() if k != "tick"}
                       == {k:v for k,v in plan.items() if k != "tick"})
        # A stranded Nether arrival alternates between a fortress offer
        # and observation. Never retire while scouting a bank or crossing.
        fortress = (goal.get("kind") == "fortress" and plan.get("stage") == "eyes"
                    and row.get("dimension") == "minecraft:the_nether"
                    and row.get("lastPhase") == "needs_assistance"
                    and row.get("strategy") is None and row.get("action") == "game.get_state"
                    and row.get("island") == dict(attempts=0, bankVisible=False, decision="",
                                                  heading=0, length=0, returning=False, steps=0))
        if fortress:
            retry = row.get("phase") == "endgame"
            handoff = (row.get("phase") == "mission" and row.get("next") == goal
                       and isinstance(offered, dict)
                       and {k:v for k,v in offered.items() if k != "tick"}
                           == {k:v for k,v in plan.items() if k != "tick"})
        dry = (row.get("strategy") in ("no_dry_survey_route", "no_dry_forage_route")
               and goal.get("kind") in ("scout", "forage") and row.get("action") is None)
        if not (row["event"] == "campaign" and (retry or handoff) and (dry or fortress)
                and row["active"] is True and row["complete"] is False
                and row["screen"] == "playing" and row["onGround"] is True
                and (handoff or (row["planSnapshot"] is None and row["next"] is None)) and not row.get("deepLakeProbe")
                and row["combat"] == "idle" and row["threats"] == []
                and all(row[k] is False for k in ("inWater", "eyeInWater", "usingItem", "blocking"))
                and all(row[k] is None for k in ("destination", "jobFailure"))
                and nav.get("state") == "idle" and nav["task"] is None and nav["planning"] is False
                and nav["pathLength"] == 0 and nav.get("next") is None
                and "action" in row and "strategy" in row and isinstance(row.get("foodAnimals"), dict)
                and not any(k in goal for k in ("tool", "arguments", "observedAt"))
                and plan.get("stage") and plan.get("block") == row["position"]
                and len(row["position"]) == 3 and isinstance(row["inventory"], dict)
                and all(type(row[k]) is int for k in ("steps", "attempts", "observedTick"))):
            self.key = None
            return False
        keys = (
            "instance", "strategy", "steps", "dimension", "position", "health", "food", "air",
            "inventory", "pickWear", "respawns", "lastNext", "lastPhase", "foodAnimals",
            "lakeLegs", "deepLakeLegs", "freeSlots", "dragonPhase", "bedSupply", "fleece")
        if not all(k in row for k in keys):
            self.key = None
            return False
        stable = {k: row[k] for k in keys}
        if mine:
            # Distant livestock moving above the mine is irrelevant to this
            # search. Retain all nearby animals and all non-mining telemetry.
            radius = 24
            if blocked or diamond:
                if plan.get("onGround") is not True or plan.get("inWater") is not False:
                    self.key = None
                    return False
                stable.update(navigation=nav, lakeStalls=row.get("lakeStalls"),
                              inventorySelected=row.get("inventorySelected"))
                # A fed, stocked iron scout does not hunt passing rabbits.
                # Keep changes inside the six-block local survey, where a
                # passive animal can still obstruct the player's route.
                if blocked and row["food"] == row["health"] == 20 and any(
                        row["inventory"].get("minecraft:cooked_" + meat, 0) > 0
                        for meat in ("beef", "chicken", "mutton", "porkchop", "rabbit", "salmon", "cod")):
                    radius = 6
            stable["foodAnimals"] = {k:v for k,v in row["foodAnimals"].items()
                                     if not isinstance(v, dict) or not isinstance(v.get("nearest"), (float, int))
                                     or not v["nearest"] > radius}
        stable["plan"] = {k: v for k, v in plan.items() if k != "tick"}
        now, attempts, tick = row["seconds"], row["attempts"], row["observedTick"]
        if (self.key != stable or not 0 <= now - self.last[0] <= 15
                or attempts < self.last[1] or tick <= self.last[2]):
            if handoff:
                self.key = None
                return False
            self.first = now, attempts, tick
        self.key, self.last = stable, (now, attempts, tick)
        return (retry and now - self.first[0] >= 600 and attempts - self.first[1] >= 40
                and tick - self.first[2] >= 6000)


def rejected(game, policy, series, index, events, retirement):
    config = parse(credits_resume.regular(game / "config.json").read_bytes())
    check(streak.exact(config, dict(policy, series=series, ordinal=index, inherited=None))
          and not (game / "resumes").exists(), "Unexpected trial policy or resume")
    # history checks fresh spawn, profiles, game mode, passive events, shutdown
    # and the recovery budget. This reads evidence only and never calls prepare.
    info = credits_resume.history(game, policy["instance"])
    check(info["attempt"] == 1 and info["difficulty"] == "normal", "Not a fresh Normal run")
    launch, create = events[:2]
    shutdown, failure = events[-2:]
    check(launch["version"] == policy["version"] and create["seed"] == str(info["seed"])
          and streak.exact(shutdown["exitCode"], 0), "Unverified client shutdown or version")
    clock = -1
    plateau = Plateau()
    for i, row in enumerate(events):
        check(math.isfinite(row["seconds"]) and row["seconds"] >= clock, "Invalid audit clock")
        clock = row["seconds"]
        if i < len(events) - 2:
            stalled = plateau.observe(row)
    end = events[-3]
    check(end["event"] == "campaign" and end["complete"] is False, "Missing campaign tail")
    reason = failure["reason"]
    if retirement is not None:
        check(stalled and retirement == (str(game), end["observedTick"])
              and reason == "KeyboardInterrupt: SIGTERM", "Unproven plateau retirement")
        return "plateau"
    if end["active"] is True:
        spawn = next(r for r in events if r["event"] == "spawn")
        check(reason == f"RuntimeError: Timeout in {end['phase']}"
              and shutdown["seconds"] - spawn["seconds"] >= policy["seconds"]
              and end["seconds"] - spawn["seconds"] >= policy["seconds"] - 15,
              "Interrupted or premature timeout")
        return "timeout"
    check(end["active"] is False and end["phase"] in ("inventory_full", "attempt_limit", "respawn_limit")
          and reason.startswith("RuntimeError: Campaign stopped before confirmed credits: "),
          "Unexpected campaign stop")
    return end["phase"]


def verdict(out, code, policy, retirement, prior):
    """Cross-check the worker transcript byte-for-byte with every private audit."""
    with out.open("rb") as stream:
        header = parse(stream.readline())
        path = Path(header["evidence"])
        check(header == dict(event="series", evidence=str(path)) and path.name == "series.jsonl"
              and path.parent.parent == credits.LAB_ROOT and path.parent.name.startswith("streak-")
              and path not in prior and code in (0, 1), "Unexpected series, reuse or worker failure")
        credits_resume.private(path.parent)
        prior.add(path)
        rows = [parse(line) for line in credits_resume.regular(path).read_bytes().splitlines()]
        check(streak.exact(rows[0], dict(policy=policy)), "Series policy changed")
        if code == 0:
            check(retirement is None, "Unexpected win after retirement")
            seeds = streak.audit(path)
            count = streak.REQUIRED
        else:
            count = len(rows) // 2
            check(1 <= count <= streak.REQUIRED and len(rows) == count * 2 + 1
                  and streak.exact(rows[-1], dict(failed=count)), "Incomplete failed series")
        seen = set()
        for i in range(1, count+1):
            start = rows[2*i-1]
            game = Path(start["game"])
            check(streak.exact(start, dict(begin=i, game=str(game))), "Missing or reordered trial")
            credits_resume.managed(game, policy["instance"])
            events = []
            with credits_resume.regular(game / "audit.jsonl").open("rb") as audit:
                for line in audit:
                    check(line.endswith(b"\n") and stream.readline() == line, "Audit transcript mismatch")
                    if code and i == count:
                        events.append(parse(line))
            if code and i < count:
                seed = streak.verify(game, policy, path.parent.name, i, seen)
                check(streak.exact(rows[2*i], dict(won=i, seed=seed)), "Invalid prefix victory")
        if code:
            result = rejected(game, policy, path.parent.name, count, events, retirement)
        else:
            check(streak.exact(parse(stream.readline()), dict(verifiedConsecutiveCredits=3, seeds=seeds)),
                  "Unverified success summary")
            result = "credits"
        check(stream.read(1) == b"", "Trailing evidence")
    return dict(result=result, evidence=str(path), worlds=count)


def resources(admit=False):
    proc = Path("/proc")
    group = bounded.group_path()
    unit = Path((proc/"self/cgroup").read_text().strip()).name
    bounded.verify_service(unit, proc)
    bounded.check_workspace(unit, claimed=True)
    if admit:
        credits_lab.private_display(credits_lab.USER_RUNTIME)
        bounded.disk_cache()
        check(bounded.allocation(group / unit)[1] == 1, "Need one isolated client lane")
        bounded.admission(group, bounded.job_limit(group / unit, bounded.limits(group)), unit)
    else:
        quiet = bounded.pressure(group/"memory.pressure")
        free = next(int(r.split()[1]) for r in (proc/"meminfo").read_text().splitlines()
                    if r.startswith("MemAvailable:"))
        check(free >= 4096*1024, "Host memory reserve reached")
        bounded.pressure(proc/"pressure/memory", running_with_reserve=free >= 8192*1024,
                         ample=quiet and free >= 12288*1024)
    check(shutil.disk_usage(credits.LAB_ROOT).free >= 4096*bounded.MIB
          and shutil.disk_usage("/tmp").free >= 256*bounded.MIB, "Low disk space")


def emit(**record):
    print(json.dumps(record), flush=True)


def admit_series(stopped):
    # Between worlds the prior client has shut down, but concurrent
    # builds and launches can still be drawing on their estimates. Wait with
    # no client and recheck every admission rule before creating evidence.
    deadline = time.monotonic() + 300
    while True:
        check(not stopped(), "Lane stopped")
        try:
            resources(admit=True)
            return
        except bounded.PendingHeadroom:
            if time.monotonic() >= deadline:
                raise
            time.sleep(5)


def run_one(policy, folder, index, prior, stopped):
    admit_series(stopped)
    out = folder / f"series-{index}.jsonl"
    cmd = [sys.executable, "-B", "-u", str(Path(streak.__file__).resolve()), policy["version"],
           "--instance", policy["instance"], "--seconds", str(policy["seconds"])]
    emit(series=index, transcript=str(out))
    plateau, retirement = Plateau(), None
    with out.open("xb") as log, out.with_suffix(".stderr").open("xb") as err, out.open("rb") as reader:
        check(not stopped(), "Lane stopped")
        child = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=log, stderr=err,
                                 start_new_session=True)
        try:
            next_check = time.monotonic() + 20
            while child.poll() is None:
                check(not stopped(), "Lane interrupted")
                if time.monotonic() >= next_check:
                    resources()
                    next_check = time.monotonic() + 20
                ready = False
                while True:
                    offset = reader.tell()
                    line = reader.readline()
                    if not line.endswith(b"\n"):
                        reader.seek(offset)
                        break
                    row = parse(line)
                    if row["event"] == "launch":
                        game = row["directory"]
                    ready = plateau.observe(row)
                if ready and not line and child.poll() is None:
                    emit(retirement=(game, row["observedTick"]), reason="stationary route retries")
                    child.terminate()
                    retirement = (game, row["observedTick"])
                    break
                time.sleep(0.3)
        finally:
            if child.poll() is None and retirement is None:
                child.terminate()
            child.wait(timeout=100)
    check(not stopped(), "Lane interrupted")
    return verdict(out, child.returncode, policy, retirement, prior)


def run(policy, attempts, stopped):
    streak.validate_policy(policy)
    check(1 <= attempts <= 24 and 3600 <= policy["seconds"] <= 21600, "Invalid run bounds")
    credits_resume.private(credits.LAB_ROOT)
    folder = Path(tempfile.mkdtemp(prefix="overnight-", dir=credits.LAB_ROOT))
    prior = set()
    for i in range(1, attempts+1):
        check(not stopped(), "Lane stopped")
        result = run_one(policy, folder, i, prior, stopped)
        emit(series=i, **result)
        check(not stopped(), "Lane stopped")
        if result["result"] == "credits":
            return 0
    emit(event="exhausted", attempts=attempts)
    return 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--instance", choices=credits.ISOLATED, required=True)
    parser.add_argument("--seconds", type=int, default=14400, help="Per-world limit, 3600..21600")
    parser.add_argument("--attempts", type=int, default=3, help="Maximum independent series, 1..24")
    args = parser.parse_args()
    os.umask(0o077)
    stopped = []
    for sig in bounded.STOP_SIGNALS:
        signal.signal(sig, lambda signum, frame: stopped.append(signum))
    return run(dict(version=args.version, instance=args.instance, seconds=args.seconds,
                    fast_start=True, recovery=True, agent_display=True, seed=None, resume=None),
               args.attempts, lambda: bool(stopped))


if __name__ == "__main__":
    sys.exit(main())
