"""One supplied dimension fixture on a disposable FleetLab copy. Never credits evidence.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 900 -- python3 -B -u tools/qa/dimension_lab.py VERSION --suite blaze

Watch only. Barter and bastion score verified trades, including non-pearl rolls.
Use --suite blaze-waves --seconds 120 for three staggered, unmodified blazes.
Use --suite fortress-stairs for a four-block ascent to a stationary blaze.
Nether cases allow 15..180 seconds (30 minimum for waves), cycle 15..1200 and ordinary End 15..1800.
The default remains 90 seconds. To compare longer supplied no-bed runs, use
--suite end --seconds 1800 and pass --seconds 2400 to the outer bounded.py.
This leaves room for world startup, the 240-second runner allowance and cleanup.
Save each JSONL stream separately, then run dragon_compare.py BASELINE CANDIDATE.
Compare the same duration when measuring totals. A timeout is still a failure.
Add --minimal-kit to --suite end for a separate supplied survival stress case.
It assumes full iron, an iron pick, a stone axe, shield, water, crafting table,
64 cobble, two steaks, bow and 24 arrows. Real arrivals can have less or no bow.
For partial bed stocks use --suite end --minimal-kit --arrival-beds 1 (or 3, 6).
The supplied controller can fall back to ordinary combat. Neither the outcome
nor observed bed damage certifies a pure cycle. Use --suite cycle for that.
Compare like kits only. This is a modeled loadout, not a measured fresh arrival.
Use --suite cycle --seconds 1200 to supply beds and test a zero or one cycle.
Add --stop-failed-cycle to end failed attempts after collecting window evidence.
Pure cycle requires all ten crystals after the win plus persisted fight evidence.
For the separate recovery benchmark use --suite cycle --iron-kit --warm-start
--elevated-cycle --require-fallback --seconds 1200. See end_fallback.py.
For a cold iron arrival with beds, tower clearance, conventional damage and
optional later perches use --suite cycle --iron-kit --require-mixed --seconds 1500.
Allow 2100 seconds in the outer wrapper. Only mixed_audit followed by a
successful supplied_mixed_win verdict certifies this separate checkpoint.
For 5x End tests put env MINEAGENT_QA_TPS=100 MINEAGENT_QA_INCIDENTS=/private/path
after the wrapper's --. Trial seconds still bound both native game time and wall
time. Effective TPS is measured from the observed client tick counter.
All End kits require a clean initial save and persisted kill and credits on exit.
Only the final verdict after
restoration and client exit can pass. No retries or attachment to a running lab.
"""
import argparse
from collections import Counter
import json
import math
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

import blaze_waves
import fortress_stairs
from barter_lab import REWARDS
import course_lab as course
from credits import OVERWORLD
from credits_lab import owns_control, shutdown
from duel import stop
from field import check
import end_arena
import end_fallback
import mq
import qa_incidents
from nether_field import rod_failure

NETHER = "mineagent-lab-4"
END = "mineagent-lab-3"
SUITES = {
    "fortress-stairs": (NETHER, "fortress_stairs.py", ()),
    "blaze-waves": (NETHER, "blaze_waves.py", ()),
    "blaze": (NETHER, "nether_field.py", ("--blaze-only",)),
    "barter": (NETHER, "barter_lab.py", ("--case", "trade")),
    "bastion": (NETHER, "barter_lab.py", ("--case", "bastion")),
    "end": (END, "end_arena.py", ()),
    "cycle": (END, "end_arena.py", ("--bed-cycle",)),
}


def guard(proc, name, epoch=None):
    check(owns_control(proc, name), "Lost disposable client")
    state = mq.ctl("state", instance=name)
    server = mq.ctl("status", instance=name)["server"]
    bridge = mq.call("mineagent.bridge_status", instance=name)
    current = bridge["epoch"]
    check(isinstance(current, str) and current.strip() and (epoch is None or epoch == current)
          and bridge["instance"] == name and bridge["inWorld"] is True
          and server["address"] == "local" and server["players"] == ["CourseQA2"]
          and server["name"] == bridge["player"] == "CourseQA2"
          and state["world"] == course.WORLD and state["dimension"] == server["dimension"] == OVERWORLD
          and state["screen"] == "playing" and state["gamemode"] == "survival"
          and mq.call("agent.campaign_status", instance=name)["active"] is False,
          "Expected idle solo FleetLab survival session with unchanged epoch")
    return current


def verify_trade(rows, suite):
    case = "trade" if suite == "barter" else "bastion"
    trial, start, *play, result, restored, summary = rows
    check(summary["event"] == "summary" and trial["event"] == "trial"
          and trial["case"] == summary["case"] == case
          and trial["trial"] == summary["trials"] == 1 and trial["gold"] == 4
          and start["event"] == "start" and start["kit"]["gold_ingot"] == 4
          and start["kit"]["blaze_powder"] == 1 and result["event"] == "result"
          and restored["event"] == "restored",
          "Wrong trade fixture or incomplete trial")
    receipts = []
    totals = Counter()
    pending = False
    sample = None
    for row in play:
        if row["event"] == "sample":
            sample = row
        elif row["event"] == "offer":
            check(not pending and row["spent"] == len(receipts)+1, "Unmatched offer")
            pending = True
        else:
            check(row["event"] == "receipt" and pending and row["delayTicks"] >= 80
                  and len(row["loot"]) == 1, "Unmatched receipt")
            item, count = next(iter(row["loot"].items()))
            check(item in REWARDS and type(count) is int and count > 0, "Invalid reward")
            receipts.append(row["loot"])
            totals.update(row["loot"])
            pending = False
    eye = bool(totals["ender_pearl"])
    outcome = "eye" if eye else "rng_miss"
    check(sample and sample["health"] > 0 and not pending and result["routed"] is True
          and sample["inventory"].get("gold_ingot", 0) == 4 - len(receipts)
          and sample["inventory"].get("ender_eye", 0) == int(eye)
          and 1 <= len(receipts) == result["spent"] <= 4 and receipts == result["receipts"]
          and dict(totals) == result["total"] and result["completed"] is eye
          and result["outcome"] == outcome and summary["outcomes"] == {outcome: 1},
          "Missing trade or route evidence")
    return outcome


def blaze_diagnostic(rows, epoch):
    """Never a verdict. Attribute a failed pickup only with a confirmed kill."""
    events = [r["event"] for r in rows]
    if (events[:1] != ["start"] or rows[0].get("epoch") != epoch
            or rows[0].get("blazeOnly") is not True or rows[0].get("kit", {}).get("blaze_rod")
            or events[-1:] != ["restored"] or rows[-1].get("dimension") != OVERWORLD):
        return "incomplete_trial"
    if events[-2:] == ["kill_check", "restored"] and rows[-2].get("chat", [])[-1:] == ["Test failed"]:
        return "kill_unconfirmed"
    if (events[-4:] != ["exposure", "kill_check", "rod_failure", "restored"]
            or rows[-4].get("minimumHealth", 0) <= 0 or rows[-4].get("loot", {}).get("blaze_rod")
            or rows[-3].get("mob") != "blaze" or rows[-3].get("chat", [])[-1:] != ["Test passed"]):
        return "trial_failed"
    r = rows[-2]
    reason = rod_failure(r["inventoryChat"], r["inventory"], r["observedItemIds"],
                         r["groundChat"], r["groundRodChat"])
    return reason if r.get("reason") == reason else "conflicting_evidence"


def saved_cycle(game, won):
    """Read persisted server facts before launch and after normal process exit."""
    world = game/"saves"/course.WORLD
    fight = world/"dimensions/minecraft/the_end/data/minecraft/ender_dragon_fight.dat"
    players = list((world/"players/data").glob("*.dat"))
    check(players and not fight.is_symlink() and all(not p.is_symlink() for p in players),
          "Invalid save layout")
    killed = fight.exists() and course.credits.read_dat(fight)["data"]["dragon_killed"] == 1
    records = [course.credits.read_dat(p) for p in players]
    seen = any(r["seenCredits"] == 1 for r in records)
    check(killed == seen == won and all(r["playerGameType"] == 0 for r in records),
          "Saved dragon kill, credits or survival mismatch")
    return dict(dragonKilled=killed, seenCredits=seen)


def verify_cycle(rows, epoch):
    check(len(rows) >= 6 and [r["event"] for r in rows[-4:]] ==
          ["result", "cycle_trace", "server_check", "restored"], "Missing cycle receipts")
    opening, result, trace, server = rows[0], rows[-4], rows[-3]["trace"], rows[-2]
    if "warmStart" in opening:
        warm = opening["warmStart"]
        last = end_arena.verify_warm(warm)
        check(result.get("initialInputSeq") == warm["inputSeq"] and trace
              and trace[0]["boss"] == last["boss"] and trace[0]["hp"] == 200
              and 0 <= trace[0]["tick"] - last["tick"] <= 8,
              "Unobserved or disturbed warm handoff")
    check("cycleFailure" not in result, "Cycle failure was latched")
    check(opening.get("minimalKit", False) is False, "Unexpected minimal cycle kit")
    iron = opening.get("ironKit", False)
    check(type(iron) is bool, "Invalid cycle kit tag")
    if iron:
        end_arena.verify_iron_stock(opening["inventory"])
    beds = end_arena.IRON_BEDS if iron else end_arena.BEDS
    check(opening["bedCycle"] is True and opening["inventory"]["white_bed"] == beds
          and result["campaign"]["respawns"] == 0 and result["campaign"]["creativeSeen"] is False
          and rows[-5]["beds"] == server["beds"] and server["absent"] == ["Test passed"],
          "Missing supplied bed, survival or server receipt")
    verify(rows[:-3]+rows[-1:], "end", epoch)
    outcome = end_arena.classify(trace, result["campaign"], server["beds"], result["clearedCaps"], iron_kit=iron)
    if server["crystals"] != ["Test passed. Count: 10"]:
        return "crystal_clearance" if result["clearedCaps"] else "unverified_crystals"
    return outcome


def verify(rows, suite, epoch):
    events = [r["event"] for r in rows]
    if suite == "cycle":
        return verify_cycle(rows, epoch)
    opening = "platform" if suite == "end" else "start"
    check(events.count(opening) == events.count("restored") == 1
          and rows[events.index(opening)]["epoch"] == epoch
          and rows[events.index("restored")]["dimension"] == OVERWORLD,
          "Missing session or restoration evidence")
    if suite in ("barter", "bastion"):
        return verify_trade(rows, suite)
    if suite == "fortress-stairs":
        return fortress_stairs.verify(rows)
    if suite == "blaze-waves":
        return blaze_waves.verify(rows)
    if suite == "blaze":
        check(events[0] == "start" and rows[0]["blazeOnly"] is True
              and not rows[0]["kit"].get("blaze_rod") and "tick" in events
              and all(e in ("tick", "damage_taken", "jump") for e in events[1:-4])
              and events[-4:] == ["exposure", "kill_check", "verified", "restored"]
              and rows[-4]["minimumHealth"] > 0 and rows[-4]["loot"]["blaze_rod"] == 1
              and rows[-3]["mob"] == "blaze" and rows[-3]["chat"][-1:] == ["Test passed"]
              and rows[-2].get("inventoryChat", [])[-1:] == ["Test passed. Count: 1"]
              and rows[-2]["item"] == "blaze_rod" and rows[-2]["inventory"]["blaze_rod"] == 1,
              "Missing blaze kill or rod evidence")
        return "blaze_rod"
    minimal = rows[0].get("minimalKit", False)
    check(type(minimal) is bool, "Invalid minimal kit tag")
    arrival = rows[0].get("arrivalBeds", 0)
    end_arena.check_arrival(arrival, minimal)
    if minimal:
        end_arena.verify_minimal_stock(rows[0]["inventory"], arrival)
        check(rows[0].get("bedCycle") is False and rows[0].get("ironKit", False) is False
              and rows[0].get("elevatedRequested", False) is False
              and type(rows[-2]["campaign"].get("respawns")) is int
              and rows[-2]["campaign"]["respawns"] == 0
              and rows[-2]["campaign"].get("creativeSeen") is False,
              "Invalid minimal End trial")
    check(suite == "end" and events[0] == "platform" and events[-2:] == ["result", "restored"]
          and all(e in ("sample", "inventory_gain", "cleared_cap") for e in events[1:-2])
          and rows[0]["inventory"]["arrow"] == (end_arena.MINIMAL_ARROWS if minimal else 192) and rows[0]["difficulty"] == "normal"
          and events[-3] == "sample" and rows[-3]["dimension"] == "minecraft:the_end"
          and rows[-3]["screen"] == "win" and rows[-2]["ok"] is True
          and all(rows[-2]["campaign"][key] is True for key in ("complete", "creditsSeen", "visitedEnd")),
          "Missing supplied End win evidence")
    if arrival:
        return "supplied_bed_arrival_win"
    return "supplied_minimal_end_win" if minimal else "supplied_end_win"


def cycle_geometry(row):
    """Comparisons only. Controller, contact and status observations can differ by ticks.

    Dragon parts are the observed base positions, just as in cycle::opportunity.
    Bed offsets use the planned head center, not a claim that a bed still exists.
    Neither these distances nor the ground sample prove a safe click.
    """
    def point(v):
        return (isinstance(v, list) and len(v) == 3
                and all(type(n) in (int, float) and abs(n) <= 3e7 for n in v))

    def tick(n):
        return n if type(n) is int and n >= 0 else None

    try:
        dragon = row.get("dragon") or {}
        phase = dragon.get("phase")
        if type(phase) is not int or phase not in (2, 3, *end_arena.PERCH):
            return None
        obs = row.get("observations") or {}
        cycle = row.get("dragonCycle") or {}
        sample = row.get("_cycleParts") or {}
        native_phase = sample.get("phase")
        geometry = dict(contactTick=tick(sample.get("tick")), statusTick=tick(obs.get("clientTick")),
                        contactPhase=native_phase if type(native_phase) is int and 0 <= native_phase <= 10 else None,
                        grounded=obs.get("grounded") if type(obs.get("grounded")) is bool else None)
        head, foot = cycle.get("head"), cycle.get("foot")
        pos = obs.get("pos")
        floor = row.get("floor")
        if point(pos):
            f = [math.floor(n) for n in pos]
            support = [f[0], f[1]-1, f[2]]
            if isinstance(floor, list):
                for block in floor[:4]:
                    if isinstance(block, list) and len(block) == 4 and block[:3] == support:
                        geometry["support"] = {"minecraft:bedrock":"bedrock", "minecraft:end_stone":"end_stone",
                                               "minecraft:obsidian":"obsidian"}.get(block[3], "other")
                        break
            fire = (obs.get("podium") or {}).get("fire")
            if isinstance(fire, list) and max(abs(f[0]), abs(f[2])) <= 4:
                geometry["fireAtFeet"] = f in fire
        if point(head) and point(foot) and math.dist(head,foot) == 1 and head[1] == foot[1]:
            center = [n+0.5 for n in head]
            pick = obs.get("aimedBlock")
            if point(pick):
                geometry["aim"] = "foot" if pick == foot else "head" if pick == head else "other"
        else:
            center = None
        for name in ("head", "neck"):
            part = sample.get(name)
            if not point(part) or geometry["contactTick"] is None:
                continue
            data = dict(pos=[round(x,3) for x in part])
            if center is not None:
                delta = [x-y for x,y in zip(part,center)]
                data.update(bedDistance=round(math.dist(part,center),3), vertical=round(delta[1],3),
                            along=round(sum(d*(a-b) for d,a,b in zip(delta,head,foot)),3),
                            across=round(delta[0]*(head[2]-foot[2])-delta[2]*(head[0]-foot[0]),3))
            geometry[name] = data
        return geometry
    except (TypeError, AttributeError, OverflowError, ValueError):
        return None


def emit(row, suite, epoch):
    if suite == "cycle" and row.get("event") == "sample":
        geometry = cycle_geometry(row)
        row = {k:v for k,v in row.items() if k != "_cycleParts"}
        if geometry is not None:
            row["cycleGeometry"] = geometry
    tags = dict(suite=suite, instance=SUITES[suite][0], epoch=epoch, supplied=True, creditsEligible=False)
    check(all(k not in row or (type(row[k]) is type(v) and row[k] == v) for k, v in tags.items()),
          "Conflicting evidence scope")
    print(json.dumps({**row, **tags}, allow_nan=False), flush=True)


def verify_fallback(rows, epoch, metrics, *, mixed=False):
    # The ordinary auditor rejects ammunition events in a pure bed win.
    # Verify their exact deltas separately, then reuse all other receipts.
    if mixed:
        result = rows[-4]
        check(rows[0].get("mixedFight") is True and rows[0].get("ironKit") is True
              and "warmStart" not in rows[0] and "elevatedRequested" not in rows[0]
              and type(result["inputSeq"]) is int and result["inputSeq"] == result["initialInputSeq"]
              and result["exitSeen"] is True and result["island"] is True
              and result["dragonHpRange"] == [0,200] and metrics.get("bedHitTick")
              and metrics.get("deathTick") and metrics.get("firstDamageTick")
              and metrics["firstDamageTick"] <= metrics["deathTick"],
              "Missing mixed fight evidence")
    else:
        check(rows[0].get("ironKit") is True and rows[0].get("elevatedRequested") is True
              and "warmStart" in rows[0], "Missing fallback loadout or handoff")
    check(metrics == end_fallback.measure(rows, mixed=mixed), "Changed fallback measurements")
    base = verify_cycle([r for r in rows if r["event"] != "cycle_ammo_loss"], epoch)
    check(base == "crystal_clearance" and metrics["cleared"] and metrics["afterClearDamage"] > 0,
          "Missing post-bed crystal clearance or subsequent dragon damage")
    check(rows[-2]["spectatorProbe"] is True and rows[-2]["crystals"] in (
          [["Test failed"]] + [[f"Test passed. Count: {n}"] for n in range(1,10)]),
          "Missing server confirmation of fewer than ten crystals")
    return "supplied_mixed_win" if mixed else "supplied_fallback_win"


def fallback_options(required, suite, stop_failed, iron, elevated, warm, mixed=False):
    check(not mixed or suite == "cycle" and iron and not (required or stop_failed or elevated or warm),
          "--require-mixed needs --suite cycle --iron-kit without warm, elevated, fallback or early stop")
    check(not required or suite == "cycle" and not stop_failed and iron and elevated and warm,
          "--require-fallback needs --suite cycle --iron-kit --elevated-cycle --warm-start and no early stop")


def run_suite(proc, runtime, cancelled, suite, seconds, epoch, stop_failed_cycle=False, iron_kit=False, elevated=False, minimal_kit=False, arrival_beds=0, warm_start=False, require_fallback=False, require_mixed=False):
    fallback_options(require_fallback, suite, stop_failed_cycle, iron_kit, elevated, warm_start, require_mixed)
    check(not warm_start or suite == "cycle", "--warm-start requires --suite cycle")
    end_arena.check_arrival(arrival_beds, minimal_kit)
    check(not minimal_kit or suite == "end", "--minimal-kit requires --suite end")
    check(not elevated or suite == "cycle", "--elevated-cycle requires --suite cycle")
    check(not iron_kit or suite == "cycle", "--iron-kit requires --suite cycle")
    check(not stop_failed_cycle or suite == "cycle", "--stop-failed-cycle requires --suite cycle")
    check(valid_duration(suite, seconds, require_mixed), "Invalid trial")
    name, script, options = SUITES[suite]
    env = dict(HOME=str(Path.home()), XDG_RUNTIME_DIR=str(runtime), MQ_INSTANCE=name,
               PATH="/usr/bin", LANG="C.UTF-8")
    rate = os.environ.get("MINEAGENT_QA_TPS") if name == END else None
    if rate:
        env["MINEAGENT_QA_TPS"] = rate
    args = [sys.executable, "-B", "-u", Path(__file__).resolve().with_name(script),
            "--epoch", epoch, "--seconds", str(seconds), *options]
    if minimal_kit:
        args.append("--minimal-kit")
    if arrival_beds:
        args.extend(["--arrival-beds", str(arrival_beds)])
    if iron_kit:
        args.append("--iron-kit")
    if elevated:
        args.append("--elevated-cycle")
    if require_mixed:
        args.append("--mixed-fight")
    if warm_start:
        args.append("--warm-start")
    if stop_failed_cycle:
        args.append("--stop-failed-cycle")
    metrics = None
    rows = []
    deadline = time.monotonic() + seconds + 240
    # Spool outside the game directory so a verbose runner cannot block on stdout.
    with tempfile.TemporaryFile(dir=course.CACHE) as spool:
        runner = subprocess.Popen(args, env=env, stdin=subprocess.DEVNULL, stdout=spool)
        try:
            offset, pending = 0, b""
            while True:
                check(not cancelled() and proc.poll() is None and time.monotonic() < deadline,
                      "Interrupted, timed out or lost client")
                done = runner.poll() is not None
                chunk = os.pread(spool.fileno(), 65536, offset)
                offset += len(chunk)
                check(offset <= 32*2**20, "Oversized trial evidence")
                *lines, pending = (pending + chunk).split(b"\n")
                for line in lines:
                    row = json.loads(line)
                    check(isinstance(row, dict) and row.get("event") != "verdict", "Invalid event")
                    emit(row, suite, epoch)
                    rows.append(row)
                if not chunk:
                    if done:
                        break
                    time.sleep(.25)
            if suite == "blaze" and not pending and runner.returncode:
                reason = blaze_diagnostic(rows, epoch)
                emit(dict(event="diagnostic", passed=False, outcome=reason), suite, epoch)
                raise RuntimeError(f"Unsuccessful blaze trial: {reason}")
            if (require_fallback or require_mixed) and not pending and any(r["event"] == "cycle_trace" for r in rows):
                metrics = end_fallback.measure(rows, mixed=require_mixed)
                emit(dict(event="mixed_metrics" if require_mixed else "fallback_metrics", **metrics), suite, epoch)
            check(not pending and runner.returncode == 0, "Incomplete or unsuccessful trial")
        finally:
            stop(runner)
    guard(proc, name, epoch)
    if rate:
        verify_speed(rows, rate)
    check(rows and rows[0].get("arrivalBeds", 0) == arrival_beds, "Unexpected arrival bed count")
    check(rows and rows[0].get("minimalKit", False) is minimal_kit, "Unexpected minimal kit")
    check(("warmStart" in rows[0]) == warm_start, "Unexpected warm checkpoint")
    if suite == "cycle":
        check(rows and rows[0].get("elevatedRequested", False) is elevated, "Unexpected elevated cycle setting")
        check(rows and rows[0].get("ironKit", False) is iron_kit, "Unexpected cycle kit")
    check(rows[0].get("mixedFight", False) is require_mixed, "Unexpected mixed trial")
    if require_fallback or require_mixed:
        check(metrics is not None, "Missing fallback trace")
        if not metrics["arrowsSpent"]:
            # A pure bed win still needs the post-shutdown save audit. It
            # cannot pass --require-fallback, even if every receipt agrees.
            return verify_cycle(rows, epoch)
        return verify_fallback(rows, epoch, metrics, mixed=require_mixed)
    return verify(rows, suite, epoch)


def verify_speed(rows, rate):
    check(rate in ("40", "60", "100", "200", "400", "1000") and rows
          and rows[0].get("speed") == dict(rate=int(rate), multiplier=int(rate)//20),
          "Missing End speed confirmation")
    samples = [row for row in rows if row["event"] == "sample"]
    check(len(samples) >= 2 and all(type(r.get("gameTick")) is int and r["gameTick"] >= 0
                                    for r in samples)
          and all(a["gameTick"] <= b["gameTick"] and a["seconds"] < b["seconds"]
                  for a, b in zip(samples, samples[1:])), "Invalid End speed clock")
    results = [r for r in rows if r["event"] == "result"]
    check(len(results) == 1 and results[0].get("timing") ==
          end_arena.timing(samples[0], samples[-1]), "Changed End timing receipt")


def valid_duration(suite, seconds, mixed=False):
    maximum = {"end": 1800, "cycle": 1500 if mixed else 1200}.get(suite, 180)
    minimum = 30 if suite == "blaze-waves" else 15
    return suite in SUITES and type(seconds) is int and minimum <= seconds <= maximum


def run(version, cancelled, suite, seconds=90, stop_failed_cycle=False, iron_kit=False, elevated=False, minimal_kit=False, arrival_beds=0, warm_start=False, require_fallback=False, require_mixed=False):
    fallback_options(require_fallback, suite, stop_failed_cycle, iron_kit, elevated, warm_start, require_mixed)
    check(not warm_start or suite == "cycle", "--warm-start requires --suite cycle")
    end_arena.check_arrival(arrival_beds, minimal_kit)
    check(not minimal_kit or suite == "end", "--minimal-kit requires --suite end")
    check(not elevated or suite == "cycle", "--elevated-cycle requires --suite cycle")
    check(not iron_kit or suite == "cycle", "--iron-kit requires --suite cycle")
    check(not stop_failed_cycle or suite == "cycle", "--stop-failed-cycle requires --suite cycle")
    check(valid_duration(suite, seconds, require_mixed), "Invalid trial")
    name = SUITES[suite][0]
    course.private_display()
    folder = course.build(version)
    check((course.RESOURCES/"horizon-resources.json").is_file(), "Missing pinned resources")
    cache = course.CACHE
    cache.mkdir(mode=0o700, exist_ok=True, parents=True)
    check(cache.resolve() == cache and cache.stat().st_uid == os.getuid()
          and not cache.stat().st_mode & 0o022, "Unsafe workspace")
    with tempfile.TemporaryDirectory(prefix="dimension-", dir=cache) as home, \
            tempfile.TemporaryDirectory(prefix="dim-", dir="/tmp") as tmp:
        game, runtime = Path(home), Path(tmp)
        course.copy_world(game)
        if suite in ("cycle", "end"):
            saved_cycle(game, False)
        check(not cancelled(), "Interrupted")
        # course.launch and wait_course use NAME. SOURCE stays pinned to lab 2.
        previous = course.NAME, mq.RUN
        course.NAME, mq.RUN = name, runtime/"horizon-mineagent"
        try:
            mq.RUN.mkdir(mode=0o700)
            # Horizon lan/entity/cells.rs caps tracking at view_distance*16.
            # During v140 the dragon left the 80-block radius for 35 ticks
            # in a strafe. Seven chunks also lost it during the walk from
            # the platform. Use the native dragon limit (lan/tracking.rs)
            # only for this trial. The strict 8-tick audit is unchanged.
            distance = 10 if suite == "cycle" else 5
            proc = course.launch(game, folder, runtime, render_distance=distance)
            try:
                course.wait_course(proc, cancelled)
                epoch = guard(proc, name)
                check(not cancelled(), "Interrupted")
                outcome = run_suite(proc, runtime, cancelled, suite, seconds, epoch, stop_failed_cycle, iron_kit, elevated, minimal_kit, arrival_beds, warm_start, require_fallback, require_mixed)
            finally:
                try:
                    shutdown(proc, name)
                finally:
                    qa_incidents.retain(game)
            check(proc.returncode == 0 and not cancelled(), "Unclean shutdown or interrupted")
            if suite == "end":
                audit = "arrival_audit" if arrival_beds else "minimal_audit" if minimal_kit else "end_audit"
                emit(dict(event=audit, **saved_cycle(game, True)), suite, epoch)
            if suite == "cycle":
                save = saved_cycle(game, True)
                audit = "fallback_audit" if require_fallback else "cycle_audit"
                allowed = ("supplied_fallback_win",) if require_fallback else ("zero_cycle", "one_cycle")
                failure = "Fallback not verified" if require_fallback else "Failed cycle"
                if require_mixed:
                    audit, allowed, failure = "mixed_audit", ("supplied_mixed_win",), "Mixed combat not verified"
                emit(dict(event=audit, outcome=outcome, renderDistance=distance, warmStart=warm_start, **save), suite, epoch)
                check(outcome in allowed, f"{failure}: {outcome}")
        finally:
            course.NAME, mq.RUN = previous
    emit(dict(event="verdict", passed=True, outcome=outcome, version=version,
              **({"saveAuditRequired": True} if suite == "end" else {}),
              **({"arrivalBeds": arrival_beds} if arrival_beds else {}),
              **({"minimalKit": True} if minimal_kit else {}),
              **({"requireMixed": True} if require_mixed else {}),
              **({"requireFallback": True} if require_fallback else {}),
              **({"warmStart": True} if warm_start else {}),
              **({"ironKit": True} if iron_kit else {})), suite, epoch)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--require-mixed", action="store_true",
                        help="Require witnessed bed damage, crystal clearance, conventional hits, death and saved credits.")
    parser.add_argument("--require-fallback", action="store_true",
                        help="Require a real failed bed attempt, tower clearance, further dragon damage and credits.")
    parser.add_argument("--warm-start", action="store_true", help="Cycle only. Wait for 360 loaded chunks at the supplied End platform.")
    parser.add_argument("--elevated-cycle", action="store_true", help="Request an experimental raised bed in the supplied End trial.")
    parser.add_argument("--arrival-beds", type=int, choices=end_arena.ARRIVAL_BEDS, default=0,
                        help="Add stored beds to --suite end --minimal-kit and allow fallback combat.")
    parser.add_argument("--minimal-kit", action="store_true",
                        help="Only for --suite end. Iron armor, stone axe, 24 arrows, two steaks, no beds.")
    parser.add_argument("--iron-kit", action="store_true",
                        help="Only for --suite cycle. Supply iron armor, sword, pickaxe and six beds.")
    parser.add_argument("--stop-failed-cycle", action="store_true",
                        help="Only for --suite cycle. Stop after irreversible failure and telemetry.")
    parser.add_argument("--suite", choices=SUITES, required=True)
    parser.add_argument("--seconds", type=int, default=90, metavar="SECONDS", help="15..180 (30 minimum for blaze-waves), up to 1200 for cycle or 1800 for ordinary end (default 90)")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        run(args.version, lambda: interrupted, args.suite, args.seconds, args.stop_failed_cycle, args.iron_kit, args.elevated_cycle, args.minimal_kit, args.arrival_beds, args.warm_start, args.require_fallback, args.require_mixed)
    except Exception as exc:
        sys.exit(f"Dimension trial failed: {exc}")
