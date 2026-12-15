"""Two live archers against a supplied Survival campaign in a disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/archer_lab.py VERSION

Require both a successful exit and the post-shutdown verdict. Player position
and HP come from integrated-server queries. No driving or damage injection.
"""
import argparse
import json
import math
import os
from pathlib import Path
import re
import signal
import sys
import tempfile
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import field
from field import check, X, Y, Z
import field_lab
from field_lab import NAME, lab
import mq

ORIGIN = (X+.5, Y, Z+.5)
TAG = "archer_lab"
SELECTOR = f"@e[type=minecraft:skeleton,tag={TAG},distance="
KIT = {"armor.chest": "iron_chestplate", "weapon.offhand": "shield"}
POLICY = dict(goal="credits", freshWorld=True, seconds=60, autoRespawn=False,
              allowBreak=False, allowPlace=False)


def emit(event, **values):
    print(json.dumps(dict(event=event, supplied=True, creditsEligible=False, **values)), flush=True)


def server_line(command, *, allow_empty=False):
    try:
        reply = field.cmd(command)
    except Exception as exc:
        raise RuntimeError(f"{command}: {exc}") from exc
    chat = reply.get("chat") if isinstance(reply, dict) else None
    check(isinstance(chat, list) and reply.get("ok") is True
          and (allow_empty or chat) and all(isinstance(line, str) for line in chat),
          ("Missing or invalid server receipt", command, reply))
    return chat[-1] if chat else None


def both_beyond():
    command = f"execute if entity {SELECTOR}16..]"
    line = server_line(command, allow_empty=True)
    # A selector with no matches can return no chat. Require a positive
    # complementary observation before treating that as a near pair.
    if line is None:
        near = f"execute if entity {SELECTOR}..16]"
        receipt = server_line(near)
        check(receipt == "Test passed. Count: 2", ("Unconfirmed separation", command, near, receipt))
        return False
    check(line in ("Test failed", "Test passed. Count: 1", "Test passed. Count: 2"),
          ("Unexpected archer count", command, line))
    return line == "Test passed. Count: 2"


def read_data(path):
    line = server_line(f"data get entity @s {path}")
    prefix = "CourseQA2 has the following entity data: "
    check(line.startswith(prefix), ("Unexpected player query", path, line))
    raw = line[len(prefix):]
    if path == "Pos":
        check(raw.startswith("[") and raw.endswith("]"), line)
        parts = raw[1:-1].split(", ")
    else:
        parts = [raw]
    check(len(parts) == (3 if path == "Pos" else 1)
          and all(re.fullmatch(r"-?\d+(?:\.\d+)?(?:[eE][-+]?\d+)?[dDfF]?", p) for p in parts), line)
    values = [float(p.rstrip("dDfF")) for p in parts]
    check(all(map(math.isfinite, values)), line)
    return values if path == "Pos" else values[0]


def verify(start, rows):
    previous, pos = start, ORIGIN
    clear = None
    peak = 0
    low = 20
    evaded = False
    for row in rows:
        tick, player, hp = row["tick"], row["position"], row["health"]
        dt = tick - previous
        check(type(tick) is int and 0 < dt <= 24 and type(hp) in (float, int)
              and 12 <= hp <= 20 and row["active"] is True and row["respawns"] == 0,
              ("Unsafe or discontinuous sample", row))
        check(len(player) == 3 and all(math.isfinite(v) for v in player)
              and Y-.01 <= player[1] <= Y+1.5 and abs(player[0]-X-.5) < 34
              and abs(player[2]-Z-.5) < 16 and math.dist(player, pos) <= 2 + .45*dt,
              ("Implausible displacement", row))
        away = ORIGIN[0]-player[0]
        check(away >= peak-3, ("Turned back toward the starting archers", row))
        peak = max(peak, away)
        low = min(low, hp)
        evaded |= row["phase"] == "evading_mobs"
        if clear is None and away >= 11 and row["bothBeyond16"] is True:
            check(evaded and tick-start <= 100, "No prompt native retreat")
            clear = tick
        if clear is not None:
            check(row["bothBeyond16"] is True and away >= 9, "Reentered firing range")
        previous, pos = tick, player
    check(clear is not None and previous-clear >= 60, "Missing sustained separation")
    return dict(clearTicks=clear-start, holdTicks=previous-clear, minHealth=low, peakAway=peak)


def sample(tick):
    try:
        status = mq.call("agent.campaign_status")
        return dict(tick=tick, position=read_data("Pos"), health=read_data("Health"),
                    phase=status["phase"], active=status["active"],
                    respawns=status["respawns"], bothBeyond16=both_beyond())
    except Exception as exc:
        raise RuntimeError(f"Archer sample tick {tick}: {exc}") from exc


def trial(proc, epoch, cancelled):
    def guard():
        check(not cancelled(), "Interrupted")
        field_lab.session(proc, epoch)
        state = mq.ctl("state")
        check(state["gamemode"] == "survival" and state["screen"] == "playing", state)
        return state["ticks"]

    guard()
    field.reset()
    # The stone floor is enclosed. No natural spawns, daylight burns,
    # liquids, pits, resources or paths to another surface.
    for cmd in ("gamerule minecraft:spawn_mobs false", "time set 18000",
                f"fill {X-34} {Y-1} {Z-16} {X+34} {Y+9} {Z+16} glass hollow",
                f"fill {X-33} {Y-1} {Z-15} {X+33} {Y-1} {Z+15} smooth_stone"):
        field.cmd(cmd)
    for slot, item in KIT.items():
        field.cmd(f"item replace entity @s {slot} with minecraft:{item}")
        field.server_items(item, 1, slots=slot)
    for dx in (-32, 0, 9):
        field.expect((X+dx, Y-1, Z), "smooth_stone")
        field.expect((X+dx, Y, Z), "air")
    field.cmd("difficulty normal")
    check(server_line("difficulty") == "The difficulty is Normal", "Wrong difficulty")
    check(math.dist(read_data("Pos"), ORIGIN) < .1 and read_data("Health") == 20, "Wrong start")
    guard()
    for dz in (-3, 3):
        reply = server_line(f'summon skeleton {X+8.5} {Y} {Z+dz+.5} {{Tags:["{TAG}"]}}')
        check("Summoned" in reply, reply)
    check(server_line(f"execute if entity {SELECTOR}..12]") == "Test passed. Count: 2",
          "Missing archers")
    field.cmd(f"item replace entity {SELECTOR}..12] weapon.mainhand with minecraft:bow")
    field.server_items("bow", 2, owner=f"entity {SELECTOR}..12]", slots="weapon.mainhand")
    start = guard()
    emit("start", epoch=epoch, tick=start, kit=KIT, policy=POLICY, origin=ORIGIN)
    check(mq.call("agent.campaign_start", **POLICY).get("active") is True, "Failed to start")
    field.ticks(2)
    rows = []
    deadline = time.monotonic()+25
    while time.monotonic() < deadline:
        tick = guard()
        row = sample(tick)
        emit("sample", **row)
        rows.append(row)
        if tick-start >= 160:
            break
        time.sleep(.05)
    guard()
    return verify(start, rows)


def run(version, cancelled):
    check(field.INSTANCE == mq.INSTANCE == NAME, "Wrong control instance")
    lab.private_display()
    folder = lab.build(version)
    check((lab.RESOURCES/"horizon-resources.json").is_file(), "Missing pinned resources")
    cache = lab.CACHE
    cache.mkdir(mode=0o700, exist_ok=True, parents=True)
    check(cache.resolve() == cache and cache.stat().st_uid == os.getuid()
          and not cache.stat().st_mode & 0o022, "Unsafe field workspace")
    with tempfile.TemporaryDirectory(prefix="archer-", dir=cache) as home, \
            tempfile.TemporaryDirectory(prefix="archer-", dir="/tmp") as tmp:
        game, runtime = Path(home), Path(tmp)
        lab.copy_world(game)
        previous = mq.RUN
        try:
            mq.RUN = runtime/"horizon-mineagent"
            mq.RUN.mkdir(mode=0o700)
            check(not cancelled(), "Interrupted")
            proc = lab.launch(game, folder, runtime)
            try:
                lab.wait_course(proc, cancelled)
                epoch = field_lab.session(proc)
                proof = trial(proc, epoch, cancelled)
                field_lab.session(proc, epoch)
                mq.call("agent.stop", reason="archer lab complete")
            finally:
                lab.shutdown(proc, NAME)
            check(proc.returncode == 0 and not cancelled(), "Unclean shutdown")
        finally:
            mq.RUN = previous
    return dict(passed=True, instance=NAME, epoch=epoch, **proof)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        emit("verdict", **run(parser.parse_args().version, lambda: interrupted))
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
