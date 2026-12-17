"""Supplied S20 table handoff in a disposable FleetLab copy.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/canopy_table_lab.py VERSION --case rooted

Repeat with --case planks. Random block ticks are off in this throwaway
world so waiting for decay cannot open a worksite. No commands after setup.
"""
import argparse
import json
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import field
import field_lab
import mq
from expedition import random_tick_speed
from field import X, Y, Z, check
from rest_lab import audit, emit
from stair_escape_lab import run as disposable

CASES = ("rooted", "planks")
KIT = dict(crafting_table=1, oak_planks=6, stick=4)
GOAL = dict(goal="credits", freshWorld=True, explore=True, allowBreak=True,
            allowPlace=True, autoRespawn=False, seconds=120)
START = [X, Y+3, Z]
SUPPORT = (X, Y+2, Z)
CROWN = {(X+i, Y+h, Z+j) for i in range(-1, 2) for j in range(-1, 2)
         for h in (3, 4) if i or j}
STONE = {(X+4, Y, Z+i) for i in range(-2, 3)}
PICK = "minecraft:wooden_pickaxe"


def terrain():
    return {tuple(b[:3]): b[3].removeprefix("minecraft:")
            for b in mq.ctl("blocks", X-2, Y-1, Z-2, X+4, Y+4, Z+2)["blocks"]}


def inspect(case, cells, escaped=False):
    check(case in CASES, "Unknown case")
    for p in CROWN:
        leaf = cells.get(p, "")
        check(leaf.startswith("oak_leaves[") and "persistent=false" in leaf
              and "waterlogged=false" in leaf, ("Crown changed", p))
    check(cells.get((X, Y-1, Z)) == "dirt", "Invalid root soil")
    for y in (Y, Y+1, Y+2):
        p = X, y, Z
        expected = "oak_planks" if case == "planks" and p == SUPPORT else "oak_log[axis=y]"
        block = cells.get(p, "air")
        if escaped and (y > Y or block == "air"):
            check(block == "air", "Missing trunk clearance")
        else:
            check(block == expected, ("Invalid support", p, block))
    for p in STONE:
        check(cells.get(p, "air") in (("stone", "air") if escaped else ("stone",)),
              "Invalid stone shelf")


def setup(proc, epoch, case):
    field_lab.session(proc, epoch)
    field.reset()
    field.cmd("gamerule minecraft:random_tick_speed 0")
    check(random_tick_speed() == 0, "Cannot isolate leaf decay")
    field.tp(X-6, Y, Z-6)
    field.ticks()
    field.cmd(f"fill {X-7} {Y-1} {Z-7} {X+7} {Y-1} {Z+7} dirt")
    field.cmd(f"fill {X+4} {Y} {Z-2} {X+4} {Y} {Z+2} stone")
    field.cmd(f"fill {X} {Y} {Z} {X} {Y+2} {Z} oak_log[axis=y]")
    if case == "planks":
        field.cmd(f"setblock {field.xyz(SUPPORT)} oak_planks")
    field.cmd(f"fill {X-1} {Y+3} {Z-1} {X+1} {Y+4} {Z+1} oak_leaves[persistent=false,waterlogged=false]")
    field.cmd(f"fill {X} {Y+3} {Z} {X} {Y+4} {Z} air")
    for i, j in ((1, 0), (-1, 0), (0, 1), (0, -1)):
        field.cmd(f"setblock {X+i} {Y} {Z+j} leaf_litter[facing=west,segment_amount=2]")
    field.tp(*START)
    field.ticks(10)
    field.supply(**KIT)
    field.expect(SUPPORT, "oak_planks" if case == "planks" else "oak_log[axis=y]")
    field.server_items("cobblestone", 0)
    inspect(case, terrain())
    hint = mq.call("agent.progression", **dict(GOAL, goal="dragon", creditsRun=True, pinnedGather=True))["next"]
    check(hint["kind"] == "craft" and hint["arguments"]["item"] == PICK, ("Unexpected start", hint))
    emit("fixture", case=case, kit=KIT, policy=GOAL, epoch=epoch, randomTickSpeed=0, hint=hint)


def sample(proc, epoch, cancelled, active):
    check(not cancelled() and field_lab.lab.owns_control(proc, field_lab.NAME), "Lost client")
    host = field.guard()
    state = mq.call("game.get_state", entities=False)
    c = mq.call("agent.campaign_status")
    check(mq.call("mineagent.bridge_status")["epoch"] == epoch
          and state["player"] == "CourseQA2" and state["instance"] == field_lab.NAME
          and host["gamemode"] == "survival" and host["screen"] in ("playing", "inventory", "container")
          and state["inWorld"] and not state["creative"] and not state["dead"]
          and c["active"] is active and (not active or c["respawns"] == 0 and not c["creativeSeen"]),
          "Changed campaign or player")
    last = c.get("lastResult") or {}
    move = mq.call("baritone.get_status").get("next") or {}
    row = dict(tick=host["ticks"], cursor=state["cursor"], pos=state["block"], hp=state["health"],
               ground=state["onGround"], wet=state["inWater"], items=field.counts(),
               screen=host["screen"], strategy=last.get("strategy"), job=last.get("job"),
               phase=last.get("phase"), dest=last.get("destination"), move=move.get("kind"))
    emit("sample", **row)
    return row


def verify(case, rows, epoch, page, cells):
    first, end = rows[0], rows[-1]
    check(first["pos"] == START and first["ground"] and first["items"] == KIT, "Bad start")
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= end["cursor"]
          and [e["id"] for e in events] == list(range(first["cursor"]+1, page["cursor"]+1))
          and sum(e["type"] == "campaign_started" for e in events) == 1
          and all(e["type"] not in ("player_died", "world_left", "disconnected", "navigation_started")
                  for e in events), "Interrupted campaign")
    failed = [e for e in events if e["type"] == "job_failed"]
    check(failed, "No workshop refusal")
    failure = failed[0]["data"]
    check(any(e["type"] == "job_started" and e["data"]["id"] == failure["id"]
              and e["data"]["tool"] == "crafting.craft" and e["id"] < failed[0]["id"]
              for e in events) and failure["result"].get("failure") == "no_station_placement"
          and failure["result"].get("cleanupComplete") is True
          and failure["result"]["current"]["item"] == PICK, "Unexpected job failure")
    previous = first
    for r in rows:
        check(0 <= r["tick"]-previous["tick"] <= 24 and r["cursor"] >= previous["cursor"]
              and r["hp"] == 20 and not r["wet"] and Y <= r["pos"][1] <= START[1],
              "Missing samples or unsafe movement")
        previous = r
    rooted = case == "rooted"
    inspect(case, cells, rooted)
    duration = end["tick"]-first["tick"]
    if not rooted:
        check(duration >= 100 and len({e["data"]["id"] for e in failed}) >= 2
              and all(e["data"]["result"].get("failure") == "no_station_placement" for e in failed)
              and all(r["pos"] == START and r["ground"]
              and r["items"] == KIT and r["move"] != "downward" and r["strategy"] != "leave_canopy"
              for r in rows) and not any(e["type"] in ("block_mined", "block_placed", "job_completed")
              for e in events), "Unproven refusal or unauthorized escape")
        return dict(case=case, observedTicks=duration, refusals=len(failed))
    handoff = next((r for r in rows if r["strategy"] == "leave_canopy" and r["move"] == "downward"
                    and r["phase"] == "job_failed" and r["job"] == failure["id"]
                    and r["dest"] == list(SUPPORT) and r["pos"] == START), None)
    check(handoff and handoff["cursor"] >= failed[0]["id"], "Missing first-job rooted descent")
    mined = [e for e in events if e["type"] == "block_mined" and tuple(e["data"]["pos"]) in STONE]
    check(mined and cells.get(tuple(mined[0]["data"]["pos"]), "air") == "air"
          and handoff["cursor"] < mined[0]["id"] <= end["cursor"]
          and end["ground"] and end["pos"][1] == Y and end["pos"][::2] != [X, Z]
          and end["items"].get("wooden_pickaxe") == 1 and end["items"].get("cobblestone", 0) >= 1,
          "No dry exit and verified stone acquisition")
    return dict(case=case, elapsedTicks=duration, handoffTick=handoff["tick"], firstJob=failure["id"],
                mineEvent=mined[0]["id"], cobblestone=end["items"]["cobblestone"])


def trial(proc, epoch, cancelled, case):
    setup(proc, epoch, case)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    rows = [sample(proc, epoch, cancelled, False)]
    check(mq.call("agent.campaign_start", **GOAL)["active"], "Campaign refused")
    deadline = time.monotonic()+100
    while time.monotonic() < deadline:
        time.sleep(.06)
        row = sample(proc, epoch, cancelled, True)
        rows.append(row)
        if len(rows) % 8 == 0:
            audit(cursors)
        if case == "planks":
            check(row["pos"] == START and row["move"] != "downward", "Unsafe escape")
            if row["tick"]-rows[0]["tick"] >= 100 and row["screen"] == "playing":
                break
        elif row["ground"] and row["screen"] == "playing" and row["pos"][1] == Y and row["items"].get("cobblestone"):
            break
    else:
        raise RuntimeError("No verified outcome in 100 seconds")
    check(not mq.call("agent.campaign_cancel")["active"], "Cancellation failed")
    page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
    cells = terrain()
    audit(cursors)
    return verify(case, rows, epoch, page, cells)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=CASES, default="rooted")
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
        emit("verdict", passed=False, case=args.case, reason=str(exc))
        sys.exit(1)
