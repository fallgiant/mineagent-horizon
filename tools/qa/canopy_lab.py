"""Disposable survival replay of a rooted dark oak canopy and short dry drops.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/canopy_lab.py VERSION --case rooted

Each invocation uses one private FleetLab copy. Every fixture is supplied.
Commands end before campaign handoff. Score from motion, read-only terrain,
native events and an uninterrupted input audit through the landing hold.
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
from field import X, Y, Z, check
from reserve_lab import playing_tick
from rest_lab import audit, emit
from stair_escape_lab import run as disposable

CASES = ("rooted", "drop", "blocked")
KIT = dict(wooden_pickaxe=1, stone_axe=1, crafting_table=1, stick=4, bread=3)
POLICY = dict(goal="tools", freshWorld=True, allowBreak=True, allowPlace=False,
              autoRespawn=False, explore=True, seconds=60)
LOG = "dark_oak_log"
LEAF = "dark_oak_leaves"
PIT = X+2, Y-1, Z


def height(case):
    check(case in CASES, "Unknown canopy case")
    return 6 if case == "rooted" else 3


def trunk(case):
    return {(x, y, z): LOG for x in (X-1, X) for z in (Z, Z+1)
            for y in range(Y, Y+(5 if case == "rooted" else 3))}


def observe():
    cells = mq.ctl("blocks", X-2, Y-6, Z-3, X+3, Y+7, Z+2)["blocks"]
    return {tuple(b[:3]): b[3].removeprefix("minecraft:") for b in cells}


def terrain(case, cells, landed):
    def name(p):
        return cells.get(p, "air").split("[")[0]

    for x in range(X-2, X+4):
        for z in range(Z-3, Z+3):
            base = (x, Y-1, z)
            if case == "blocked" and base == PIT:
                check(all(name((x, y, z)) == "air" for y in range(Y-5, Y))
                      and name((x, Y-6, z)) == "glass", "Missing blocked runout")
            else:
                check(name(base) == "dirt", "Damaged landing shelf")
    for p in trunk(case):
        cut = landed and case == "rooted" and p[0] == X and p[2] == Z and p[1] >= Y+3
        check(name(p) == "air" if cut else name(p) == LOG and "axis=y" in cells[p],
              ("Wrong trunk cut", p, cells.get(p)))
    cap = (X, Y+5, Z)
    if case == "rooted" and not landed:
        check(name(cap) == LEAF and "persistent=false" in cells[cap] and "waterlogged=false" in cells[cap],
              "No natural leaf cap")
    else:
        check(name(cap) == "air", "Leaf cap not removed")
    for dx, dz in [(1, 0), (0, -1)]:
        for step in (1, 2):
            for dy in range(0, height(case)+2):
                p = X+dx*step, Y+dy, Z+dz*step
                check(name(p) == ("leaf_litter" if not dy and step == 1 else "air"),
                      ("Obstructed or altered drop", p))
    return sorted([list(p) for p in trunk(case) if name(p) == "air"])


def setup(proc, epoch, cancelled, case):
    field_lab.session(proc, epoch)
    field.reset()
    field.tp(X-6, Y, Z-6)
    field.ticks(5)
    field.cmd(f"fill {X-7} {Y-1} {Z-7} {X+7} {Y-1} {Z+7} dirt")
    field.cmd(f"fill {X-1} {Y} {Z} {X} {max(p[1] for p in trunk(case))} {Z+1} {LOG}[axis=y]")
    if case == "rooted":
        field.cmd(f"setblock {X} {Y+5} {Z} {LEAF}[distance=1,persistent=false,waterlogged=false]")
    if case == "blocked":
        field.cmd(f"fill {X+2} {Y-5} {Z} {X+2} {Y-1} {Z} air")
        field.cmd(f"setblock {X+2} {Y-6} {Z} glass")
    for p in [(X+1, Y, Z), (X, Y, Z-1)]:
        field.cmd(f"setblock {field.xyz(p)} leaf_litter[facing=west,segment_amount=2]")
    origin = [X, Y+height(case), Z]
    field.tp(*origin)
    field.ticks(10)
    field.supply(**KIT)
    playing_tick(proc, epoch, cancelled)
    field.expect((X, Y-1, Z), "dirt")
    field.expect((X, Y, Z), LOG+"[axis=y]")
    field.expect((X, origin[1]-1, Z), LEAF+"[persistent=false]" if case == "rooted" else LOG+"[axis=y]")
    field.expect(PIT, "air" if case == "blocked" else "dirt")
    terrain(case, observe(), False)
    hint = mq.call("agent.progression", pinnedGather=True, **POLICY)["next"]
    check(hint["kind"] == "scout" and "stone" in hint["lookFor"] and hint["nearbyMatches"] == 0,
          ("Expected an initial stone scout", hint))
    emit("fixture", case=case, epoch=epoch, origin=origin, kit=KIT, policy=POLICY, hint=hint)


def sample(proc, epoch, cancelled, running):
    tick = playing_tick(proc, epoch, cancelled)
    state = mq.call("game.get_state", entities=False)
    campaign = mq.call("agent.campaign_status")
    check(state["instance"] == field_lab.NAME and state["inWorld"] and not state["dead"]
          and not state["creative"] and state["dimension"] == field_lab.lab.credits.OVERWORLD
          and campaign["active"] is running and (not running or
          campaign["creativeSeen"] is False and campaign["respawns"] == 0), "Invalid campaign")
    last = campaign.get("lastResult") or {}
    row = dict(tick=tick, pos=state["block"], hp=state["health"], ground=state["onGround"],
               wet=state["inWater"], air=state["air"], running=running, cursor=state["cursor"],
               strategy=last.get("strategy"), move=mq.call("baritone.get_status").get("next"))
    emit("sample", **row)
    return row


def verify(case, rows, epoch, page, cells):
    first = rows[0]
    check(first["pos"] == [X, Y+height(case), Z] and first["ground"] and not first["running"],
          "Missing grounded tree start")
    fall = False
    previous = first
    landing = None
    strategy = False
    descent = False
    for i, r in enumerate(rows):
        x, y, z = r["pos"]
        dt = r["tick"]-previous["tick"]
        check(all(type(v) is int for v in r["pos"]) and r["hp"] == 20 and r["wet"] is False
              and r["air"] == 300 and 0 <= dt <= 20 and r["cursor"] >= previous["cursor"]
              and Y <= y <= previous["pos"][1] <= Y+height(case)
              and abs(x-X)+abs(z-Z) <= 3 and previous["pos"][1]-y <= 3,
              ("Unsafe or discontinuous descent", r))
        if case == "blocked":
            check(x <= X, "Chose the blocked runout")
        if r["running"]:
            check(landing is None, "Campaign restarted after landing")
            strategy |= r["strategy"] == "leave_canopy"
            descent |= (r["move"] or {}).get("kind") == "downward" and r["strategy"] == "leave_canopy"
            if not r["ground"] or (r["move"] or {}).get("kind") == "fall":
                fall = True
            if y == Y and r["ground"]:
                landing = r
        elif i:
            check(landing and r["ground"] and y == Y, "Unstable landing or premature stop")
        previous = r
    check(landing and strategy and fall
          and rows[-1]["tick"]-landing["tick"] >= 8, "No observed campaign descent and landing hold")
    x, _, z = landing["pos"]
    check((z == Z and x in (X+1, X+2)) or (x == X and z in (Z-1, Z-2)), "Not a dry side exit")
    check(case != "rooted" or descent, "No tracked trunk descent")
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= rows[-1]["cursor"]
          and [e["id"] for e in events] == list(range(first["cursor"]+1, page["cursor"]+1))
          and sum(e["type"] == "campaign_started" for e in events) == 1
          and all(e["type"] not in ("player_died", "world_left", "disconnected", "block_placed")
                  for e in events), "Missing or invalid event history")
    return dict(case=case, landing=landing["pos"], elapsedTicks=landing["tick"]-first["tick"],
                holdTicks=rows[-1]["tick"]-landing["tick"], logCuts=terrain(case, cells, True))


def trial(proc, epoch, cancelled, case):
    setup(proc, epoch, cancelled, case)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    rows = [sample(proc, epoch, cancelled, False)]
    check(mq.call("agent.campaign_start", **POLICY)["active"] is True, "Campaign refused")
    deadline = time.monotonic()+45
    while time.monotonic() < deadline:
        time.sleep(.05)
        r = sample(proc, epoch, cancelled, True)
        rows.append(r)
        if len(rows) % 8 == 0:
            audit(cursors)
        if r["ground"] and r["pos"][1] <= Y:
            break
    else:
        raise RuntimeError("No grounded landing within 45 seconds")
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
