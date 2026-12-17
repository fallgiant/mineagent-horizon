"""Blind iron survey from an off-center start in a disposable solo FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 300 -- python3 -B -u tools/qa/shaft_lab.py VERSION --case return

Supply one short-lived pick and no handles. The campaign decides when to
return. Pit and lava trials must leave the original column safely covered.
No navigation coordinates, manual moves or commands after handoff.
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
from field import X, Z, check
from reserve_lab import playing_tick
from rest_lab import audit, emit
from stair_escape_lab import run as disposable

CASES = ("return", "pit", "lava")
Y = 70
DEPTH = 8
START = [X+.87, Y, Z+.5]
POLICY = dict(goal="credits", freshWorld=True, fastStart=True, autoRespawn=False,
              allowBreak=True, allowPlace=True, explore=True, surveyLakes=True, seconds=100)
# A full stone pick would prolong the search. With 55 uses and no wood,
# after eight cuts the campaign's return supply check needs new handles.
PICK = "stone_pickaxe[minecraft:damage=76]"
KIT = dict(dirt=24, bread=4, crafting_table=1, furnace=1, coal=4, stone_axe=1, shield=1)


def col(depth):
    return (X, Y-depth, Z)


def envelope(case):
    check(case in CASES, "Unknown shaft case")
    cells = {(x,y,z): "stone" for x in range(X-1, X+2)
             for y in range(Y-DEPTH-1, Y) for z in range(Z-1, Z+2)}
    if case == "pit":
        for depth in range(3, DEPTH+1):
            cells[col(depth)] = "air"
    elif case == "lava":
        cells[col(3)] = "lava"
    return cells


def observe():
    blocks = mq.ctl("blocks", X-1, Y-DEPTH-1, Z-1, X+1, Y-1, Z+1)["blocks"]
    return {tuple(b[:3]): b[3].removeprefix("minecraft:").split("[")[0] for b in blocks}


def setup(proc, epoch, cancelled, case):
    field_lab.session(proc, epoch)
    field.reset()
    playing_tick(proc, epoch, cancelled)
    field.cmd(f"fill {X-12} {Y-16} {Z-12} {X+12} {Y-1} {Z+12} stone")
    field.cmd(f"fill {X-12} {Y} {Z-12} {X+12} {Y+14} {Z+12} air")
    if case == "pit":
        field.cmd(f"fill {field.xyz(col(DEPTH))} {field.xyz(col(3))} air")
    elif case == "lava":
        field.cmd(f"setblock {field.xyz(col(3))} lava")
    field.cmd(f"tp @s {field.xyz(START)} 0 0")
    field.ticks(10)
    field.cmd("kill @e[type=minecraft:item,distance=..18]")
    field.supply(**KIT)
    field.cmd(f"item replace entity @s hotbar.8 with minecraft:{PICK}")
    field.ticks(6)
    field.server_items(PICK, 1, slots="hotbar.8")
    for item in ("stick", "iron_ingot", "raw_iron"):
        field.server_items(item, 0)
    expected = envelope(case)
    for depth in (1, 2, 3, DEPTH, DEPTH+1):
        p = col(depth)
        field.expect(p, expected[p])
    actual = observe()
    check(all(actual.get(p, "air") == block for p, block in expected.items()), "Bad shaft envelope")
    playing_tick(proc, epoch, cancelled)
    hint = mq.call("agent.progression", **dict(POLICY, goal="dragon", creditsRun=True, pinnedGather=True))["next"]
    check(hint["kind"] == "scout" and "iron_ore" in hint["lookFor"] and hint["nearbyMatches"] == 0,
          ("No initial blind iron survey", hint))
    emit("fixture", case=case, origin=START, epoch=epoch, policy=POLICY, pick=PICK, kit=KIT, hint=hint)


def sample(proc, epoch, cancelled, running):
    tick = playing_tick(proc, epoch, cancelled)
    state = mq.call("game.get_state", entities=False)
    status = mq.call("agent.campaign_status")
    nav = mq.call("baritone.get_status")
    check(state["instance"] == field_lab.NAME and state["inWorld"] and not state["dead"]
          and state["dimension"] == field_lab.lab.credits.OVERWORLD and not state["creative"]
          and status["active"] is running and (not running or
          status["creativeSeen"] is False and status["respawns"] == 0), "Invalid shaft campaign")
    last = status.get("lastResult") or {}
    row = dict(tick=tick, running=running, cursor=state["cursor"], pos=state["position"],
               ground=state["onGround"], hp=state["health"], wet=state["inWater"],
               air=state["air"], strategy=last.get("strategy"), move=nav.get("next"),
               handles=(last.get("next") or {}).get("returnForHandles") is True)
    emit("sample", **row)
    return row


def verify(case, rows, epoch, page, cells):
    expected = envelope(case)
    first, last = rows[0], rows[-1]
    check(not first["running"] and first["ground"] and math.dist(first["pos"], START) < .03,
          "Missing off-center start")
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= last["cursor"]
          and [e["id"] for e in events] == list(range(first["cursor"]+1, page["cursor"]+1))
          and sum(e["type"] == "campaign_started" for e in events) == 1
          and not any(e["type"] in ("player_died", "world_left", "disconnected", "navigation_started")
                      for e in events), "Intervention or missing campaign history")
    previous, arrival = first, None
    centered = down = bottom = up = stair = None
    for i, row in enumerate(rows):
        x, y, z = row["pos"]
        offset = math.hypot(x-X-.5, z-Z-.5)
        dt = row["tick"]-previous["tick"]
        check(0 <= dt <= 24 and row["cursor"] >= previous["cursor"] and row["hp"] == 20
              and row["air"] == 300 and row["wet"] is False and Y-DEPTH-.02 <= y <= Y+1.4
              and math.dist(row["pos"], previous["pos"]) <= 1.1+.42*dt and offset <= 7,
              ("Unsafe or discontinuous shaft trial", row))
        if i and not row["running"]:
            check(arrival and row["ground"] and abs(y-arrival["pos"][1]) < .02,
                  "Early stop or unstable landing")
        if row["running"]:
            check(not arrival, "Resumed after landing")
            strategy, move = row["strategy"], row["move"] or {}
            if case == "return":
                check(offset < .49, "Left shaft column")
                if y < Y-.1:
                    check(offset <= .2, "Dug before centering")
                if not bottom and row["ground"] and offset <= .2 and abs(y-Y) < .02:
                    centered = row["tick"]
                if strategy == "shaft_down" and move.get("kind") == "downward":
                    check(not up, "Descent resumed before safe return")
                    down = down or row["tick"]
                if row["ground"] and abs(y-(Y-DEPTH)) < .02:
                    bottom = bottom or row["tick"]
                if strategy == "shaft_up" and move.get("kind") == "pillar" and row["handles"]:
                    up = up or row["tick"]
                if bottom and row["ground"] and abs(y-Y) < .02:
                    arrival = row
            else:
                check(strategy != "shaft_down" and move.get("kind") != "downward"
                      and (offset >= .5 or y >= Y-.02), "Committed above a hidden hazard")
                if strategy == "stone_stair" and move.get("kind") == "descend":
                    stair = stair or row["tick"]
                if row["ground"] and y <= Y-3+.02 and offset >= 2.5:
                    arrival = row
        previous = row
    check(arrival and not last["running"] and last["tick"]-arrival["tick"] >= 8,
          "Missing stable arrival")
    if case == "return":
        check(centered and down and bottom and up and max(centered, down) < bottom <= up < arrival["tick"],
              "Missing centered descent, bottom or autonomous handle return")
        for p, name in expected.items():
            if p[0] == X and p[2] == Z and p[1] >= Y-DEPTH:
                check(cells.get(p) in ("dirt", "cobblestone"), ("Missing confirmed scaffold", p))
            else:
                check(cells.get(p) == name, ("Changed shaft wall or base", p))
    else:
        check(stair and stair < arrival["tick"], "No verified alternative staircase")
        for p, name in expected.items():
            if p[0] == X and p[2] == Z or p[1] <= Y-3:
                check(cells.get(p, "air") == name, ("Breached hazard seal", p))
    return dict(case=case, centeredTick=centered, downwardTick=down, bottomTick=bottom, pillarTick=up,
                stairTick=stair, elapsedTicks=arrival["tick"]-first["tick"], landing=arrival["pos"],
                column=[cells.get(col(i), "air") for i in range(1, DEPTH+2)])


def trial(proc, epoch, cancelled, case):
    setup(proc, epoch, cancelled, case)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    rows = [sample(proc, epoch, cancelled, False)]
    check(mq.call("agent.campaign_start", **POLICY)["active"] is True, "Campaign refused")
    deadline, bottom = time.monotonic()+85, False
    while time.monotonic() < deadline:
        time.sleep(.04)
        r = sample(proc, epoch, cancelled, True)
        rows.append(r)
        if len(rows) % 8 == 0:
            audit(cursors)
        x, y, z = r["pos"]
        if r["ground"]:
            bottom |= abs(y-(Y-DEPTH)) < .02
            if case == "return" and bottom and abs(y-Y) < .02:
                break
            if case != "return" and y <= Y-3+.02 and math.hypot(x-X-.5, z-Z-.5) >= 2.5:
                break
    else:
        raise RuntimeError("No autonomous arrival in 85 seconds")
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign remained active")
    landed = rows[-1]["tick"]
    deadline = time.monotonic()+5
    while rows[-1]["tick"]-landed < 8:
        check(time.monotonic() < deadline, "Frozen after landing")
        time.sleep(.06)
        rows.append(sample(proc, epoch, cancelled, False))
    cells = observe()
    page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
    audit(cursors)
    return verify(case, rows, epoch, page, cells)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=CASES, default="return")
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
