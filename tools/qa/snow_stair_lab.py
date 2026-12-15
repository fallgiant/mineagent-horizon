"""Supplied Series 8 snow-stair reconstruction on a private, disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/snow_stair_lab.py VERSION

The 13x13 footprint covers both stalled origins. Y-6 through Y+4 come
from credits7-s8-stair.json. Edge leaves are persistent without their
parent tree. Outer rock, daylight, fresh tools and inventory are supplied.
No artificial iron destination. Require exit zero and a passing verdict.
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
from field import X, Z, check
import field_lab
from field_lab import NAME, lab
import mq
from reserve_lab import GOAL, playing_tick
from rest_lab import audit, emit
from stair_escape_lab import AXES, run

Y = 71
ORIGIN = [X, Y, Z]
KIT = dict(furnace=1, dirt=20, cobblestone=1, rabbit_foot=1, stone_axe=1,
           stick=2, wooden_pickaxe=1, stone_pickaxe=1, cooked_rabbit=1,
           rabbit=1, crafting_table=1, rabbit_hide=1)
SNOW = "snow[layers=1]"
GRASS = "grass_block[snowy=true]"
MATERIAL = {".": "air", "s": "stone", "d": "dirt", "*": SNOW, "g": GRASS,
            "b": "grass_block[snowy=false]", "t": "short_grass",
            "l": "spruce_leaves[persistent=true]"}
# Increasing Y. Each group is a Z row with X increasing within the row.
LAYERS = [
    # Y-6
    """sssssssssssss sssssssssssss sssssssssssss sssssssssssss sssssssssssss
       sssssssssssss sssssssssssss sssssssssssss sssssssssssss sssssssssssss
       sssssssssssss sssssssssssss sssssssssssss""",
    # Y-5
    """sssssssssssss sssssssssssss sssssssssssss sssssssssssss sssssssssssss
       sssssssssssss sssssssssssss sssssssssssss sssssssssssss sssssssdsssss
       ssssddddddsss sddddddddddds ddddddddddddd""",
    # Y-4
    """ddsssssssssss dddssssssssss ddddsssssssss dddddssssssss dddddssssssss
       ddddddsssssss ddddddddsssss ddddddddddsss dddddddddddsd ddddddddddddd
       ddddddddddddd ddddddddddddd ddddddddddddd""",
    # Y-3
    """dddddssssssss ddddddsssssss ddddddsssssss ddddddsssssss dddddddssssss
       ddddddddddsss dddddddddddss dddddddddddds ddddddddddddd ddddddddddddd
       ddddddddddddd ddddddddddddd ddddddddddddd""",
    # Y-2
    """dddddssssssss ddddddsssssss ddddddsssssss dddddddssssss ddddddddsssss
       ddddddddddsss dddddddddddsd ddddddddddddd ddddddddddddd dddddddgddddd
       ddddggggggddd dgggggggggggd ggggggggbbbbb""",
    # Y-1
    """ggddddsssssss gggdddsssssss ggggdddssssss gggggddssssss gggggdddsssss
       ggggggddddsss ggggggggddddd ggggggggggddd gggggggggggdg ggggggg*ggggg
       ggbg******ggg g***********g ********.....""",
    # Y+0
    """**gggdsssssss ***gggsssssss ****ggdssssss *****gdssssss *****ggddssss
       ******ggggdsd ********gggdg **********ggg ***********g* *******.*****
       **t*......*** *...........* .............""",
    # Y+1
    """..***dsssssss ...***dssssss ....**dssssss .....*gdsssss .....**gddsss
       ......****ddd ........***g* ..........*** ...........*. .............
       ............. ............. .............""",
    # Y+2
    """.....gdssssss ......ddsssss ......gdsssss ......*ddssss .......*gddsd
       ..........gdg ...........*. ............. ............. .............
       ............. ............. .............""",
    # Y+3
    """.....*dssssss ......gdsssss ......*ddssss .......ddssss ........*gddd
       ..........*g* ............. ............. ............. .............
       ............. ............. ........lllll""",
    # Y+4
    """......gddssss ......*ddssss .......dddsss .......gddssd .........*gdg
       ...........*. ............. ............. ............. .............
       ............. ............. ........*****""",
]


def terrain():
    return {(x, y, z): MATERIAL[letter]
            for y, layer in enumerate(LAYERS, Y-6)
            for z, row in enumerate(layer.split(), Z-6)
            for x, letter in enumerate(row, X-6)}


def setup(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    field.reset()
    playing_tick(proc, epoch, cancelled)
    field.cmd(f"fill {X-12} {Y-14} {Z-12} {X+12} {Y-1} {Z+12} stone")
    field.cmd(f"fill {X-12} {Y} {Z-12} {X+12} {Y+42} {Z+12} air")
    cells = terrain()
    for y in range(Y-6, Y+5):
        playing_tick(proc, epoch, cancelled)
        for z in range(Z-6, Z+7):
            x = X-6
            while x <= X+6:
                block = cells[x,y,z]
                end = x
                while end < X+6 and cells[end+1,y,z] == block:
                    end += 1
                if block != ("stone" if y < Y else "air"):
                    field.cmd(f"fill {x} {y} {z} {end} {y} {z} {block}")
                x = end + 1
    field.tp(*ORIGIN)
    field.ticks(10)
    field.supply(**KIT)
    for dx, dz in [(0,0), *AXES]:
        for y in (Y, Y-1, Y-2):
            p = X+dx, y, Z+dz
            field.expect(p, cells[p])
    playing_tick(proc, epoch, cancelled)
    hint = mq.call("agent.progression", pinnedGather=True, **GOAL)["next"]
    check(hint["kind"] == "scout" and "iron_ore" in hint["lookFor"] and hint["nearbyMatches"] == 0,
          ("Expected initial iron scout", hint))
    emit("fixture", epoch=epoch, kit=KIT, cells=len(cells), origin=ORIGIN, policy=GOAL)


def sample(proc, epoch, cancelled, running):
    tick = playing_tick(proc, epoch, cancelled)
    state = mq.call("game.get_state", entities=False)
    status = mq.call("agent.campaign_status")
    nav = mq.call("baritone.get_status")
    check(state["instance"] == NAME and state["dimension"] == lab.credits.OVERWORLD
          and state["inWorld"] and not state["dead"] and not state["creative"]
          and status["active"] is running and (not running or
          (status["creativeSeen"] is False and status["respawns"] == 0)), "Lost campaign")
    last = (status.get("lastResult") or {}) if running else {}
    row = dict(tick=tick, pos=state["block"], hp=state["health"], air=state["air"],
               wet=state["inWater"], ground=state["onGround"], cursor=state["cursor"],
               running=running, strategy=last.get("strategy"), broken=nav["blocksBroken"])
    emit("sample", **row)
    return row


def verify(rows, epoch, page):
    start, end = rows[0], rows[-1]
    check(start["pos"] == ORIGIN and start["ground"] and not start["running"], "Bad origin")
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= end["cursor"]
          and [e["id"] for e in page["events"]] == list(range(start["cursor"]+1, page["cursor"]+1))
          and not any(e["type"] in ("player_died", "disconnected", "block_placed", "world_left")
                      for e in page["events"]), "Interrupted campaign or missing history")
    cells = terrain()
    previous = start
    treads, held = [], []
    stair = False
    broken = 0
    for row in rows[1:]:
        x, y, z = row["pos"]
        check(row["hp"] == 20 and row["air"] == 300 and row["wet"] is False
              and 0 <= row["tick"]-previous["tick"] <= 30 and row["cursor"] >= previous["cursor"]
              and abs(x-X) <= 6 and abs(z-Z) <= 6 and Y-5 <= y <= Y+1
              and abs(y-previous["pos"][1]) <= 1, "Unsafe or discontinuous descent")
        previous = row
        if not row["running"]:
            check(len(treads) >= 3 and row["ground"] and row["pos"] == treads[-1],
                  "Stop missed the landing")
            held.append(row)
            continue
        check(not held and row["tick"]-start["tick"] <= 500, "Late or restarted campaign")
        if row["strategy"] == "stone_stair":
            stair = True
            broken = max(broken, row["broken"])
        if row["ground"] and y == Y-1-len(treads):
            prev = treads[-1] if treads else ORIGIN
            check(stair and abs(x-prev[0])+abs(z-prev[2]) == 1 and
                  cells[x,y,z] in (GRASS,"dirt","stone"), "Missing mined adjacent tread")
            if not treads:
                check(cells[x,y+1,z] == SNOW and cells[x,y,z] == GRASS, "Not a snowy first step")
            treads.append(row["pos"])
    check(broken > 0 and held and end["tick"]-held[0]["tick"] >= 10, "Missing cuts or stable stop")
    return dict(treads=treads, broken=broken, elapsedTicks=held[0]["tick"]-start["tick"],
                heldTicks=end["tick"]-held[0]["tick"])


def receipts(proof):
    cells = terrain()
    field.expect((X,Y-1,Z), GRASS)
    for x,y,z in proof["treads"]:
        field.expect((x,y,z), "air")
        field.expect((x,y+1,z), "air")
        field.expect((x,y-1,z), cells[x,y-1,z])


def trial(proc, epoch, cancelled):
    setup(proc, epoch, cancelled)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    rows = [sample(proc, epoch, cancelled, False)]
    check(mq.call("agent.campaign_start", **GOAL)["active"] is True, "Campaign refused")
    deadline = time.monotonic()+25
    while time.monotonic() < deadline:
        time.sleep(.06)
        row = sample(proc, epoch, cancelled, True)
        rows.append(row)
        if len(rows) % 10 == 0:
            audit(cursors)
        if row["ground"] and row["pos"][1] <= Y-3:
            break
    else:
        raise RuntimeError("No grounded descent within 25 seconds")
    playing_tick(proc, epoch, cancelled)
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign remained active")
    # horizon-ctl wait is an agent command even after cancellation.
    # Observe natural ticks throughout the audited hold, without advancing them.
    deadline = time.monotonic() + 5
    rows.append(sample(proc, epoch, cancelled, False))
    stopped = rows[-1]["tick"]
    while rows[-1]["tick"] - stopped < 10:
        check(time.monotonic() < deadline, "Frozen clock during landing hold")
        time.sleep(.06)
        rows.append(sample(proc, epoch, cancelled, False))
    field_lab.session(proc, epoch)
    page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
    audit(cursors)
    proof = verify(rows, epoch, page)
    receipts(proof)
    return proof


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
        print(json.dumps(run(parser.parse_args().version, lambda: interrupted, scenario=trial)), flush=True)
    except Exception as exc:
        print(json.dumps(dict(event="verdict", passed=False, supplied=True, creditsEligible=False, reason=str(exc))), flush=True)
        sys.exit(1)
