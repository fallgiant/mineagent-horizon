"""Disposable negative-Y conventional portal supply test. Never credits evidence.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/deep_lake_lab.py VERSION
python3 -B tools/qa/bounded.py --mib 2336 --seconds 540 -- python3 -B -u tools/qa/deep_lake_lab.py VERSION --vein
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
from emergency_food_lab import require_test
from reserve_lab import playing_tick
from rest_lab import audit, emit
from stair_escape_lab import run

TOP, BANK = -50, -54
START = [X, TOP, Z]
SOURCE = [X+8, BANK-1, Z]
VEIN = [[X+d, BANK-1, Z+side] for d in (8,9) for side in range(-2,3)]
GOAL = dict(goal="credits", freshWorld=True, allowBreak=True, allowPlace=True,
            explore=True, autoRespawn=False, surveyLakes=True, seconds=120)
KIT = dict(diamond_pickaxe=1, water_bucket=1, flint_and_steel=1, cooked_beef=4,
           iron_sword=1, shield=1, iron_chestplate=1, iron_leggings=1,
           iron_helmet=1, iron_boots=1, cobblestone=32, crafting_table=1, furnace=1)
CUTS = [(X+d, TOP-d+h, Z) for d in range(1, 5) for h in range(3)]


# Keep the foot cuts sealed laterally. The stone step behind each remains
# intact after cutting the preceding tread, as in a buried dirt seam.
LENS = [(X+d, TOP-d, Z) for d in (2, 3)]


def setup(proc, epoch, cancelled, vein=False, lens=False):
    goal = dict(GOAL, seconds=420) if vein else GOAL
    field_lab.session(proc, epoch)
    field.reset()
    playing_tick(proc, epoch, cancelled)
    # Closed rock envelope, an existing retreat stair, one ordinary stone
    # seam and a dry gallery behind it. No route coordinates in the goal.
    field.cmd(f"fill {X-7} -59 {Z-7} {X+14} -40 {Z+7} red_sandstone")
    for d in range(5):
        field.cmd(f"fill {X-d} {TOP+d} {Z} {X-d} {TOP+d+2} {Z} air")
    field.cmd(f"fill {X+1} {BANK} {Z} {X+4} {TOP+2} {Z} stone")
    field.cmd(f"fill {X+5} {BANK} {Z-3} {X+11} {BANK+3} {Z+3} air")
    field.cmd(f"fill {X+4} {BANK-2} {Z-3} {X+11} {BANK-1} {Z+3} stone")
    if lens:
        for x,y,z in LENS:
            field.cmd(f"fill {x} {y} {z-1} {x} {y} {z+1} dirt")
            for side in (-1, 1):
                field.expect((x,y,z+side), "dirt")
        field.cmd("scoreboard objectives add deep_soil minecraft.mined:minecraft.dirt")
        field.cmd("scoreboard players set @s deep_soil 0")
        require_test("if score @s deep_soil matches 0")
    if vein:
        field.cmd(f"fill {field.xyz(VEIN[0])} {field.xyz(VEIN[-1])} lava")
    else:
        field.cmd(f"setblock {field.xyz(SOURCE)} lava")
    field.tp(*START)
    field.ticks(10)
    field.supply(**KIT)
    playing_tick(proc, epoch, cancelled)
    field.server_items("obsidian",0)
    # Peaceful regeneration between samples must never conceal a hit.
    for name, stat in (("deep_hurt","custom:minecraft.damage_taken"),
                       ("deep_mined","mined:minecraft.obsidian")):
        field.cmd(f"scoreboard objectives add {name} minecraft.{stat}")
        field.cmd(f"scoreboard players set @s {name} 0")
        require_test(f"if score @s {name} matches 0")
    for x,y,z in VEIN if vein else [SOURCE]:
        field.expect((x,y,z), "lava[level=0]")
        field.expect((x,y-1,z), "stone")
    for p in CUTS:
        field.expect(p, "dirt" if lens and p in LENS else "stone")
    for d in range(4):
        field.expect((X-d, TOP+d-1, Z), "red_sandstone")
        for h in range(3):
            field.expect((X-d, TOP+d+h, Z), "air")
    hint = mq.call("agent.progression", **dict(goal, goal="dragon", pinnedGather=True))["next"]
    check(hint["kind"]=="scout" and set(hint["lookFor"])=={"obsidian","lava"},
          ("Expected conventional cooling scout", hint))
    emit("fixture", origin=START, source=SOURCE, cuts=CUTS, kit=KIT, goal=goal, epoch=epoch,
         lens=LENS if lens else [], **({"vein": VEIN} if vein else {}))


def source():
    blocks = mq.ctl("blocks", *SOURCE, *SOURCE)["blocks"]
    check(len(blocks) <= 1 and all(b[:3] == SOURCE for b in blocks), "Unexpected source scan")
    return blocks[0][3].split("[")[0].removeprefix("minecraft:") if blocks else "air"


def pool():
    cells = mq.ctl("blocks", *VEIN[0], *VEIN[-1])["blocks"]
    states = {tuple(b[:3]): b[3].split("[")[0].removeprefix("minecraft:") for b in cells}
    check(len(states) == len(cells) and set(states) <= set(map(tuple, VEIN)), "Unexpected pool scan")
    return [states.get(tuple(p), "air") for p in VEIN]


def sample(proc, epoch, cancelled, running, vein=False):
    tick = playing_tick(proc, epoch, cancelled)
    state = mq.call("game.get_state", entities=False)
    safety = mq.call("agent.survival_status")
    status = mq.call("agent.campaign_status")
    check(state["instance"] == NAME and state["dimension"] == lab.credits.OVERWORLD
          and state["inWorld"] and not state["dead"] and not state["creative"]
          and status["active"] is running
          and (not running or status["creativeSeen"] is False and status["respawns"] == 0),
          "Lost solo Survival campaign")
    last = (status.get("lastResult") or {}) if running else {}
    count = sum(i["count"] for i in state["inventory"] if i["item"] == "minecraft:obsidian")
    levels = pool() if vein else None
    row = dict(tick=tick, pos=state["block"], hp=state["health"], ground=state["onGround"],
               wet=state["inWater"], air=state["air"], lava=safety["inLava"], fire=safety["onFire"],
               source=levels[VEIN.index(SOURCE)] if vein else source(), count=count, cursor=state["cursor"],
               strategy=last.get("strategy"), legs=status["deepLakeLegs"] if running else 0)
    if vein:
        row["pool"] = levels
    emit("sample", **row)
    return row


def verify_pool(rows, pins, mines):
    cooled, mined, gains = {}, {}, {}
    for r in rows:
        check(len(r["pool"]) == len(VEIN) and r["pool"][VEIN.index(SOURCE)] == r["source"],
              "Incomplete pool observation")
        for pos, value in zip(map(tuple,VEIN),r["pool"]):
            if pos in mined:
                check(value in ("air","water"), "Replaced mined block")
            elif pos in cooled:
                if value in ("air","water"):
                    mined[pos] = r["tick"]
                else:
                    check(value == "obsidian", "Lost cooled source")
            elif value == "obsidian":
                check(r["pos"][1] <= BANK and r["tick"] > rows[0]["tick"], "Premature cooling")
                cooled[pos] = r["tick"]
            else:
                check(value == "lava", "Unwitnessed conversion")
        if r["count"]:
            gains.setdefault(r["count"],(r["tick"],r["cursor"]))
    check(len(gains) == len(cooled) == len(mined) == len(VEIN), "Incomplete vein receipts")
    receipts = []
    last = rows[0]["cursor"]
    for n,(pin,cut) in enumerate(zip(pins,mines),1):
        pos = tuple(cut["data"]["pos"])
        tick,cursor = gains[n]
        check(pos in mined and list(pos) == pin["data"]["observedAt"]
              and last < pin["id"] < cut["id"] <= cursor
              and cooled[pos] < mined[pos] <= tick
              and pin["data"]["verify"] == [dict(kind="inventory",item="minecraft:obsidian",count=n)],
              ("Mismatched vein target or inventory transition",n,pos))
        last = cut["id"]
        receipts.append(dict(position=pos, pin=pin["id"], cut=cut["id"], cooled=cooled[pos],
                             opened=mined[pos], acquired=tick, count=n))
    check(len({r["position"] for r in receipts}) == len(VEIN), "Repeated mine target")
    return receipts


def verify(rows, epoch, page, vein=False):
    target = len(VEIN) if vein else 1
    first, end = rows[0], rows[-1]
    check(first["pos"] == START and first["ground"] and first["count"] == first["legs"] == 0
          and first["source"] == "lava", "Missing empty start or live lava")
    previous = first
    seen = set()
    probe = landed = cooled = None
    for r in rows:
        x,y,z = r["pos"]
        check(r["hp"] == 20 and r["air"] == 300 and not r["fire"] and not r["lava"]
              and 0 <= r["tick"]-previous["tick"] <= 30 and r["cursor"] >= previous["cursor"]
              and 0 <= previous["count"] <= r["count"] <= target
              and 0 <= previous["legs"] <= r["legs"] <= 1
              and X <= x <= X+11 and abs(z-Z) <= 3 and BANK-1 <= y <= TOP+1
              and previous["pos"][1]-y <= 1, "Unsafe or discontinuous descent")
        if r["strategy"] == "deep_lake_probe" and r["legs"] == 1 and probe is None:
            probe = r["tick"]
        if landed is None:
            check(not r["wet"] and r["source"] == "lava" and not r["count"]
                  and x <= X+4 and z == Z and y >= BANK, "Left dry stair before landing")
            if r["ground"] and y == TOP-(x-X):
                seen.add(y)
                if y == BANK:
                    landed = r["tick"]
        if (("obsidian" in r["pool"]) if vein else r["source"] == "obsidian") and cooled is None:
            check(landed is not None and not r["count"], "No witnessed cooling")
            cooled = r["tick"]
        check((vein or r["source"] in (("lava",) if cooled is None else ("obsidian","air")))
              and (not r["count"] or cooled is not None), "Unverified source change")
        previous = r
    check(probe is not None and landed is not None and cooled is not None
          and probe < landed < cooled < end["tick"] and seen == set(range(BANK,TOP+1)),
          ("Missing probe, treads, or cooling", sorted(seen)))
    check(end["count"] == target and end["ground"] and not end["wet"] and end["source"] == "air",
          "No dry obsidian pickup")
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= end["cursor"]
          and [e["id"] for e in events] == list(range(first["cursor"]+1,page["cursor"]+1))
          and not any(e["type"] in ("mine_failed","disconnected","world_left","player_died",
                                     "player_hurt","damage_taken") for e in events),
          "Interrupted or incomplete event history")
    mines = [e for e in events if e["type"] == "block_mined"]
    pins = [e for e in events if e["type"] == "mission_step_started"
            and e["data"].get("tool") == "baritone.mine"]
    check(len(mines) == len(pins) == target,"Missing mine steps")
    extra = {}
    if vein:
        extra["receipts"] = verify_pool(rows, pins, mines)
    else:
        check(pins[0]["data"]["observedAt"] == SOURCE
          and mines[0]["data"]["pos"] == SOURCE and pins[0]["id"] < mines[0]["id"] <= end["cursor"],
          "Missing pin or wrong mining receipt")
    return dict(probeTick=probe, landingTick=landed, cooledTick=cooled, pickupTick=end["tick"],
                obsidian=end["count"], end=end["pos"], source=SOURCE, **extra)


def trial(proc, epoch, cancelled, vein=False, lens=False):
    target = len(VEIN) if vein else 1
    goal = dict(GOAL, seconds=420) if vein else GOAL
    setup(proc, epoch, cancelled, vein, lens)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample(proc,epoch,cancelled,False,vein)]
    history = []
    after = rows[0]["cursor"]
    check(mq.call("agent.campaign_start",**goal)["active"] is True, "Campaign refused")
    deadline = time.monotonic()+goal["seconds"]-10
    while time.monotonic() < deadline:
        row = sample(proc,epoch,cancelled,True,vein)
        rows.append(row)
        if vein and row["cursor"]-after >= 64:
            part = mq.call("agent.wait",after=after,all=True,limit=128)
            check(part["epoch"] == epoch and part["truncated"] is False, "Lost vein history")
            history.extend(part["events"])
            after = part["cursor"]
        if row["count"] == target and row["ground"] and not row["wet"]:
            break
        if len(rows)%10 == 0:
            audit(cursors)
        time.sleep(.025)
    else:
        raise RuntimeError("No dry obsidian pickup before timeout")
    playing_tick(proc,epoch,cancelled)
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign remained active")
    field_lab.session(proc,epoch)
    audit(cursors)
    page = mq.call("agent.wait",after=after,all=True,limit=128)
    page["events"] = history + page["events"]
    emit("history", page=page)
    proof = verify(rows,epoch,page,vein)
    require_test("if score @s deep_hurt matches 0")
    require_test(f"if score @s deep_mined matches {target}")
    field.server_items("obsidian",target)
    field.server_items("water_bucket",1)
    field.server_items("diamond_pickaxe",1)
    for x,y,z in VEIN if vein else [SOURCE]:
        field.expect((x,y,z),"air")
        field.expect((x,y-1,z),"stone")
    for p in CUTS:
        field.expect(p,"air")
    for d in range(1,5):
        field.expect((X+d,TOP-d-1,Z),"stone")
    if lens:
        require_test(f"if score @s deep_soil matches {len(LENS)}")
        for x,y,z in LENS:
            for side in (-1, 1):
                field.expect((x,y,z+side), "dirt")
        proof["dirtMined"] = len(LENS)
    return dict(proof, serverDamageTenths=0, serverMined=target)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--vein", action="store_true", help="Require ten verified obsidian pickups")
    parser.add_argument("--lens", action="store_true", help="Require two buried dirt cuts with intact side walls")
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        args = parser.parse_args()
        def scenario(proc, epoch, cancelled):
            return trial(proc, epoch, cancelled, args.vein, args.lens)
        print(json.dumps(run(args.version, lambda: interrupted, scenario=scenario)), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
