"""Two matched underground bed trials. Run VERSION --case safe and VERSION --case blocked.

Both supply the chamber and a persistent zombie behind stone. Only the zombie's
distance changes. Require both clean exits. Neither trial counts toward credits.
"""
import argparse
import json
import math
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import field
import field_lab
import mq
import rest_lab as rest
from archer_lab import server_line
from end_arena import damage_baseline, stopped_hurts
from field import X, Z, check
from stair_escape_lab import run as disposable

Y = 28
HEAD = [X+3, Y, Z]
ORIGIN = [X+.5, Y, Z+.5]
# Both outside player melee range, only the closer one within eight of the pillow.
OFFSETS = {"blocked": 10, "safe": 14}
POLICY = dict(rest.POLICY, allowBreak=False, allowPlace=False, explore=False)
BED = {(X+i, Y, Z): f"red_bed[facing=east,occupied=false,part={p}]"
       for i, p in ((2, "foot"), (3, "head"))}


def zombie(case):
    return [X+OFFSETS[case]+.5, Y, Z+.5]


def check_room():
    for pos, block in BED.items():
        field.expect(pos, block)
        field.expect((pos[0], Y-1, Z), "stone")
        field.expect((pos[0], Y+1, Z), "air")
    for p in [(X, Y+3, Z), (X, Y-1, Z), (X+6, Y, Z), (X+6, Y+1, Z)]:
        field.expect(p, "stone")
    field.inventory({})


def setup(case):
    field.reset()
    for rule in ("spawn_mobs false", "advance_time true", "players_sleeping_percentage 100"):
        field.cmd(f"gamerule minecraft:{rule}")
    field.cmd("weather clear")
    field.cmd(f"fill {X-4} {Y-3} {Z-4} {X+16} {Y+5} {Z+4} stone")
    field.cmd(f"fill {X-2} {Y} {Z-2} {X+5} {Y+2} {Z+2} air")
    field.cmd(f"setblock {X-1} {Y+3} {Z} sea_lantern")
    for dx in OFFSETS.values():
        field.cmd(f"fill {X+dx} {Y} {Z} {X+dx} {Y+1} {Z} air")
    for pos, block in BED.items():
        field.cmd(f"setblock {field.xyz(pos)} minecraft:{block} strict")
    field.tp(X, Y, Z)
    field.ticks(5)
    field.cmd("difficulty normal")
    check(server_line("difficulty") == "The difficulty is Normal"
          and server_line("gamerule minecraft:spawn_mobs").endswith(" false"), "Invalid rules")
    field.cmd(f"summon minecraft:zombie {field.xyz(zombie(case))} "
              "{NoAI:1b,PersistenceRequired:1b,IsBaby:0b}")
    check_room()
    field.cmd("time set 18000")
    field.ticks(8)


def observe(proc, epoch, cancelled):
    row = rest.sample(proc, epoch, cancelled)
    state = mq.call("game.get_state")
    mobs = [e for e in state["entities"] if e["hostile"] or e["player"]]
    check(len(mobs) == 1 and mobs[0]["type"] == "minecraft:zombie"
          and mobs[0]["health"] == 20 and not state["dead"] and state["health"] == 20
          and not state["inWater"] and not state["inventory"], "Lost zombie or unsafe cave")
    return dict(row, pos=state["position"], mob=mobs[0]["id"], at=mobs[0]["pos"])


def verify(case, start, rows, damage):
    check(damage["available"] is True and damage["scope"] == "setup_to_stop"
          and damage["possiblyTruncated"] is False and damage["records"] == [],
          "Damage or missing server history")
    check(math.dist(start["pos"], ORIGIN) < .1 and start["sleeping"] is None
          and 18000 <= start["clock"] % 24000 < 18200, "Bad nighttime handoff")
    for row in [start, *rows]:
        x, y, z = row["pos"]
        check(row["mob"] == start["mob"] and math.dist(row["at"], zombie(case)) < .1
              and X-2 < x < X+6 and Z-2 < z < Z+3 and Y-.1 <= y <= Y+2, "Changed cave encounter")
    if case == "safe":
        return rest.verify(start, rows, head=HEAD)
    previous = start
    for row in rows:
        r = row["rest"]
        check(0 < row["tick"]-previous["tick"] <= 15 and row["active"] is True
              and row["respawns"] == 0 and row["creativeSeen"] is False
              and row["canSleepNow"] is True and abs(row["dayTime"]-row["clock"] % 24000) <= 10
              and previous["clock"] <= row["clock"]
              and abs(row["clock"]-start["clock"]-(row["tick"]-start["tick"])) <= 10,
              "Interrupted night")
        check(math.dist(row["pos"], ORIGIN) < .25, "Left the tested bed approach")
        check(row["sleeping"] is row["sleepingHead"] is r["head"] is None
              and row["uses"] == start["uses"] and r["status"] == "idle"
              and r["clicks"] == r["sleeps"] == r["mornings"] == r["refusals"] == 0,
              "Tried sleeping next to a hidden zombie")
        previous = row
    elapsed = previous["clock"]-start["clock"]
    check(elapsed >= 90 and len(rows) >= 8, "Insufficient blocked observation")
    return dict(head=HEAD, observedTicks=elapsed, clicks=0)


def trial(proc, epoch, cancelled, case):
    field_lab.session(proc, epoch)
    setup(case)
    field_lab.session(proc, epoch)
    baseline = damage_baseline(epoch)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    start = observe(proc, epoch, cancelled)
    rest.emit("start", case=case, policy=POLICY, head=HEAD, **start)
    check(mq.call("agent.campaign_start", **POLICY)["active"] is True, "Campaign did not start")
    rows = []
    deadline = time.monotonic()+24
    while time.monotonic() < deadline:
        time.sleep(.1)
        row = observe(proc, epoch, cancelled)
        status = mq.call("agent.campaign_status")
        row.update({k: status[k] for k in ("rest", "active", "respawns", "creativeSeen",
                                           "sleepingHead", "canSleepNow", "dayTime")})
        rows.append(row)
        rest.emit("sample", **row)
        check(row["active"] is True, "Inactive campaign")
        if len(rows) % 8 == 0:
            rest.audit(cursors)
        if case == "blocked":
            if row["clock"]-start["clock"] >= 100:
                break
        elif row["rest"]["status"] == "morning" and row["clock"] % 24000 <= 60:
            break
    else:
        raise RuntimeError("Cave trial timed out")
    stopped = mq.call("agent.campaign_cancel")
    check(stopped["active"] is False and stopped["phase"] == "cancelled", "No cancellation")
    field_lab.session(proc, epoch)
    rest.audit(cursors)
    proof = verify(case, start, rows, stopped_hurts(baseline, epoch))
    check_room()
    return dict(case=case, zombie=zombie(case), **proof)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=tuple(OFFSETS), required=True)
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        print(json.dumps(disposable(args.version, lambda: interrupted,
                                    scenario=lambda *a: trial(*a, args.case))), flush=True)
    except Exception as exc:
        rest.emit("verdict", passed=False, case=args.case, reason=str(exc))
        sys.exit(1)
