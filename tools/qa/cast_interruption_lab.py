"""Supplied disposable light mould, paused by one tagged zombie after seven casts.

The only two live commands are summon and removal. Horizon redacts the
arguments, so bracket each call with strict input audits and require its
server response plus an independent entity observation. Never credit eligible.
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
import ignition_stair_lab as stair
import mq
from archer_lab import server_line
from edge_cast_lab import FORBIDDEN, ORIGIN, POLICY as EDGE_POLICY
from field import check
from post_diamond_lab import nether_session
from rest_lab import emit
from stair_escape_lab import run

X, Y, Z = ORIGIN
# A valid throwaway material that cannot serve as an edge plug.
KIT = dict(iron_pickaxe=1, stone_axe=1, shield=1, iron_chestplate=1, iron_leggings=1,
           iron_boots=1, iron_helmet=1, cooked_porkchop=5, cobbled_deepslate=20,
           flint_and_steel=1, water_bucket=1, bucket=1)
POLICY = dict(EDGE_POLICY, seconds=320)
POOL = {(x, Y-1, z) for x in range(X+2, X+6) for z in range(Z-2, Z+3)}
REMOVE = "kill @e[type=minecraft:zombie,tag=cast_pause,limit=1]"


def prepare(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    field.reset()
    for rule in ("spawn_mobs", "mob_drops"):
        field.cmd(f"gamerule minecraft:{rule} false")
        check(server_line(f"gamerule minecraft:{rule}").endswith(" false"), rule)
    field.cmd("time set 18000")
    field.cmd(f"fill {X-17} {Y-3} {Z-17} {X+17} {Y+8} {Z+17} glass hollow")
    field.cmd(f"fill {X-16} {Y-2} {Z-16} {X+16} {Y-1} {Z+16} stone")
    field.cmd(f"fill {X+2} {Y-1} {Z-2} {X+5} {Y-1} {Z+2} lava")
    field.tp(X, Y, Z)
    field.ticks(12)
    field.supply(**KIT)
    field.cmd("difficulty normal")
    check(server_line("difficulty") == "The difficulty is Normal", "Wrong difficulty")
    stair.playing_tick(proc, epoch, cancelled)
    field_lab.session(proc, epoch)
    for k in FORBIDDEN + ("lava_bucket", "bucket", "water_bucket", "flint_and_steel"):
        field.server_items(k, KIT.get(k, 0))
    plan = mq.call("agent.progression", **dict(POLICY, goal="dragon", pinnedGather=True))["next"]
    emit("fixture", epoch=epoch, kit=KIT, policy=POLICY, plan=plan)
    check(plan.get("kind") == "speedcast" and plan.get("lightMould") is True
          and plan.get("blocksNeeded") == 20 and not plan.get("compactEdge")
          and plan["observedAt"] == [X+1, Y, Z] and plan["base"][0] < X, "Expected west light mould")
    return plan


def scene():
    blocks = mq.ctl("blocks", X-13, Y-1, Z-9, X+7, Y+5, Z+9)["blocks"]
    cells = {tuple(b[:3]): b[3].split("[")[0].removeprefix("minecraft:") for b in blocks}
    obs = sorted(p for p,b in cells.items() if b == "obsidian")
    portal = sorted(p for p,b in cells.items() if b == "nether_portal")
    donors = sum(tuple(b[:3]) in POOL and b[3] in ("minecraft:lava", "minecraft:lava[level=0]")
                 for b in blocks)
    return dict(frame=obs, portal=portal, donors=donors)


def summon(pos):
    x, y, z = pos
    check(X-12 <= x <= X+1 and Y <= y <= Y+4 and abs(z-Z) <= 6, "Outside work area")
    return (f"summon minecraft:zombie {x+.5} {Y} {z+.5+(5 if z>=Z else -5)} "
            '{NoAI:1b,PersistenceRequired:1b,IsBaby:0b,Tags:["cast_pause"]}')


def intervention(cursors, changes, row, remove):
    stair.audit(cursors, changes)
    command = REMOVE if remove else summon(row["pos"])
    receipt = server_line(command)
    check(("Killed" if remove else "Summoned") in receipt, ("Unexpected mob receipt", receipt))
    page = mq.ctl("input-log", "--since", cursors["input-log"])
    entries = page["events"]
    check(len(entries) == 1 and entries[0]["seq"] == page["last"] == cursors["input-log"] + 1
          and entries[0].get("origin") == "agent" and entries[0].get("kind") == "command"
          and entries[0].get("line") == "command <redacted>", "Unaccounted intervention input")
    cursors["input-log"] = page["last"]
    stair.audit(cursors, changes)
    row["intervention"] = dict(command=command, receipt=receipt, seq=page["last"], tick=entries[0]["tick"])
    emit("intervention", **row["intervention"])


def ready(row):
    t = row["trace"]
    return (len(row["frame"]) == t.get("confirmed") == 7 and t.get("waterRecovered") is True
            and t.get("pending") is False and t.get("suspended") is False and t.get("interruptions") == 0
            and row["items"].get("water_bucket") == 1 and row["items"].get("lava_bucket", 0) > 0
            and row["phase"] == "speedcasting" and not row["mobs"])


def verify(plan, rows, changes, events):
    first, last = rows[0], rows[-1]
    frames = rows[:-1]
    check(first["items"] == KIT and tuple(first["pos"]) == ORIGIN and not first["frame"]
          and not first["portal"] and first["donors"] == len(POOL), "Unverified setup")
    check(last["dim"] == stair.NETHER and all(r["dim"] == stair.OVER for r in frames)
          and len(changes) == 1 and changes[0]["from"] == stair.OVER and changes[0]["to"] == stair.NETHER,
          "Expected one Nether crossing")
    check(all(r["hp"] == 20 and not r["obsidian"] and not any(r["items"].get(k) for k in FORBIDDEN)
              for r in rows) and all(a["tick"] <= b["tick"] and a["cursor"] <= b["cursor"]
                                     for a,b in zip(rows, rows[1:])), "Damage, supply or clock change")
    check([e["id"] for e in events] == list(range(first["cursor"]+1, last["cursor"]+1))
          and all(e["type"] not in ("player_died", "world_left", "disconnected")
                  and not (e["type"] == "mission_step_started" and e["data"].get("tool") in
                           ("baritone.mine", "crafting.craft", "furnace.smelt")) for e in events),
          "Missing events or alternate acquisition")
    interventions = [i for i,r in enumerate(frames) if r.get("intervention")]
    check(len(interventions) == 2, "Expected one mob challenge")
    i, j = interventions
    start, end = frames[i], frames[j]
    a, b = start["intervention"], end["intervention"]
    check("Summoned" in a["receipt"] and "Killed" in b["receipt"], "Missing server receipt")
    check(ready(start) and a["command"] == summon(start["pos"]) and b["command"] == REMOVE
          and a["seq"] < b["seq"] and start["tick"] <= a["tick"] <= end["tick"] <= b["tick"]
          and 8 <= b["tick"] - a["tick"] <= 100, "Not a brief seven-cast interruption")
    suspended = [r for r in frames[i+1:j+1] if r["trace"].get("suspended")]
    check(all(r["trace"].get("confirmed") == 7 and r["trace"].get("pending") is False
              and r["items"] == start["items"] for r in frames[i:j+1]), "Changed transaction during interruption")
    check(len(suspended) >= 2 and suspended[-1] is end and end["tick"]-suspended[0]["tick"] >= 6
          and all(len(r["mobs"]) == 1 and r["mobs"][0]["id"] == end["mobs"][0]["id"]
                  and r["mobs"][0]["kind"] == "minecraft:zombie" and 0 < r["mobs"][0]["gap"] < 7
                  and r["trace"].get("interruptions") == 1 and r["trace"].get("confirmed") == 7
                  and r["trace"].get("pending") is False and r["trace"].get("waterRecovered") is True
                  and r["frame"] == start["frame"]
                  for r in suspended), "No stable suspension under threat")
    resumed = next((r for r in frames[j+1:] if not r["mobs"] and r["phase"] == "speedcasting"
                    and r["trace"].get("interruptions") == 1 and r["trace"].get("suspended") is False
                    and r["trace"].get("confirmed", 0) >= 8 and len(r["frame"]) >= 8), None)
    check(resumed and b["tick"] < resumed["tick"], "No native progress after removal")
    active = [r["trace"] for r in frames[j:] if r["trace"]]
    check(all(t.get("interruptions") == 1 for t in active)
          and all(u["confirmed"] <= v["confirmed"] for u,v in zip(active, active[1:])),
          "Interrupted mould restarted")
    x,y,z = plan["base"]
    target = {(x,y+h,z+w) for w in range(4) for h in ((0,4) if w in (1,2) else (1,2,3))}
    lit = next((r for r in frames if r["portal"] and stair.gate(
        {tuple(p): name for k,name in (("portal","nether_portal"),("frame","obsidian")) for p in r[k]})), None)
    check(lit and resumed["tick"] <= lit["tick"] < changes[0]["tick"] <= last["tick"]
          and lit["donors"] <= len(POOL)-10 and last["items"].get("water_bucket") == 1,
          "Missing ignition, donor expenditure, recovery or entry")
    # During the dimension swap the control socket can report the last
    # Overworld pose while the block cache already contains the Nether.
    # Require retention through ignition, then actual contact before transit.
    check(all(set(map(tuple, u["frame"])) <= set(map(tuple, v["frame"])) <= target
              for u,v in zip(frames, frames[1:frames.index(lit)+1])), "Original frame lost or replaced")
    check(any(r["tick"] >= lit["tick"] and tuple(r["pos"]) in set(map(tuple, lit["portal"]))
              and r["portal"] == lit["portal"] and r["frame"] == lit["frame"]
              for r in frames), "Missing contact with original lit aperture")
    return dict(interruptionTicks=b["tick"]-a["tick"], resumeProgressTicks=resumed["tick"]-b["tick"],
                partial=start["frame"], frame=lit["frame"], transition=changes[0],
                ignitionSeconds=lit["seconds"], entrySeconds=last["seconds"])


def observe(row):
    row["items"] = field.counts()
    if row["dim"] != stair.OVER:
        return
    row.update(scene())
    state = mq.call("game.get_state")
    row["mobs"] = [dict(id=e["id"], kind=e["type"], gap=math.dist(state["position"], e["pos"]))
                   for e in state["entities"] if e["hostile"] and e.get("health") != 0]
    status = mq.call("agent.campaign_status")
    row.update(trace=status.get("speedcastTrace") or {}, phase=status["phase"])


def trial(proc, epoch, cancelled):
    plan = prepare(proc, epoch, cancelled)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    first = stair.sample(proc, epoch, False)
    check(first, "Missing initial observation")
    observe(first)
    rows, changes, events = [first], [], []
    after = first["cursor"]
    began = time.monotonic()
    challenge = paused = removed = None
    check(mq.call("agent.campaign_start", **POLICY)["active"] is True, "Campaign refused")
    while time.monotonic() - began < POLICY["seconds"]-5:
        check(not cancelled(), "Trial cancelled")
        time.sleep(.05)
        row = stair.sample(proc, epoch, True)
        stair.audit(cursors, changes)
        if not row:
            continue
        row["seconds"] = round(time.monotonic()-began, 3)
        observe(row)
        if row["dim"] == stair.OVER:
            if challenge is None:
                if ready(row):
                    intervention(cursors, changes, row, False)
                    challenge = row["intervention"]["tick"]
                else:
                    check(len(row["frame"]) <= 7, "Missed dry seventh cast")
            elif removed is None:
                check(row["tick"]-challenge <= 80, "No sustained pause")
                if row["trace"].get("suspended") and row["mobs"]:
                    if paused is None:
                        paused = row["tick"]
                    elif row["tick"]-paused >= 8:
                        intervention(cursors, changes, row, True)
                        removed = row["intervention"]["tick"]
            if any(row.get(k) != rows[-1].get(k) for k in ("frame","portal","trace","items","mobs","intervention")):
                emit("mould", **row)
        rows.append(row)
        if row["cursor"]-after >= 64 or row["dim"] == stair.NETHER:
            page = mq.call("agent.wait", after=after, all=True, limit=128)
            check(page["epoch"] == epoch and not page["truncated"] and page["cursor"] >= row["cursor"],
                  "Lost native history")
            events.extend(e for e in page["events"] if e["id"] <= row["cursor"])
            after = row["cursor"]
        if row["dim"] == stair.NETHER:
            break
    else:
        raise RuntimeError("Timed out before Nether entry")
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still running")
    stair.audit(cursors, changes)
    return verify(plan, rows, changes, events)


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
        print(json.dumps(run(parser.parse_args().version, lambda: interrupted,
                             scenario=trial, final_session=nether_session)), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
