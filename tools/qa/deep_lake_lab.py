"""Disposable negative-Y conventional portal supply test. Never credits evidence.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/deep_lake_lab.py VERSION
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
GOAL = dict(goal="credits", freshWorld=True, allowBreak=True, allowPlace=True,
            explore=True, autoRespawn=False, surveyLakes=True, seconds=120)
KIT = dict(diamond_pickaxe=1, water_bucket=1, flint_and_steel=1, cooked_beef=4,
           iron_sword=1, shield=1, iron_chestplate=1, iron_leggings=1,
           iron_helmet=1, iron_boots=1, cobblestone=32, crafting_table=1, furnace=1)
CUTS = [(X+d, TOP-d+h, Z) for d in range(1, 5) for h in range(3)]


def setup(proc, epoch, cancelled):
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
    field.expect(SOURCE, "lava[level=0]")
    field.expect((SOURCE[0], BANK-2, Z), "stone")
    for p in CUTS:
        field.expect(p, "stone")
    for d in range(4):
        field.expect((X-d, TOP+d-1, Z), "red_sandstone")
        for h in range(3):
            field.expect((X-d, TOP+d+h, Z), "air")
    hint = mq.call("agent.progression", **dict(GOAL, goal="dragon", pinnedGather=True))["next"]
    check(hint["kind"]=="scout" and set(hint["lookFor"])=={"obsidian","lava"},
          ("Expected conventional cooling scout", hint))
    emit("fixture", origin=START, source=SOURCE, cuts=CUTS, kit=KIT, goal=GOAL, epoch=epoch)


def source():
    blocks = mq.ctl("blocks", *SOURCE, *SOURCE)["blocks"]
    check(len(blocks) <= 1 and all(b[:3] == SOURCE for b in blocks), "Unexpected source scan")
    return blocks[0][3].split("[")[0].removeprefix("minecraft:") if blocks else "air"


def sample(proc, epoch, cancelled, running):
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
    row = dict(tick=tick, pos=state["block"], hp=state["health"], ground=state["onGround"],
               wet=state["inWater"], air=state["air"], lava=safety["inLava"], fire=safety["onFire"],
               source=source(), count=count, cursor=state["cursor"],
               strategy=last.get("strategy"), legs=status["deepLakeLegs"] if running else 0)
    emit("sample", **row)
    return row


def verify(rows, epoch, page):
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
              and 0 <= previous["count"] <= r["count"] <= 1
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
        if r["source"] == "obsidian" and cooled is None:
            check(landed is not None and not r["count"], "No witnessed cooling")
            cooled = r["tick"]
        check(r["source"] in (("lava",) if cooled is None else ("obsidian","air"))
              and (not r["count"] or cooled is not None), "Unverified source change")
        previous = r
    check(probe is not None and landed is not None and cooled is not None
          and probe < landed < cooled < end["tick"] and seen == set(range(BANK,TOP+1)),
          ("Missing probe, treads, or cooling", sorted(seen)))
    check(end["count"] == 1 and end["ground"] and not end["wet"] and end["source"] == "air",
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
    check(len(mines) == len(pins) == 1 and pins[0]["data"]["observedAt"] == SOURCE
          and mines[0]["data"]["pos"] == SOURCE and pins[0]["id"] < mines[0]["id"] <= end["cursor"],
          "Missing pin or wrong mining receipt")
    return dict(probeTick=probe, landingTick=landed, cooledTick=cooled, pickupTick=end["tick"],
                obsidian=end["count"], end=end["pos"], source=SOURCE)


def trial(proc, epoch, cancelled):
    setup(proc, epoch, cancelled)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample(proc,epoch,cancelled,False)]
    check(mq.call("agent.campaign_start",**GOAL)["active"] is True, "Campaign refused")
    deadline = time.monotonic()+110
    while time.monotonic() < deadline:
        row = sample(proc,epoch,cancelled,True)
        rows.append(row)
        if row["count"] and row["ground"] and not row["wet"]:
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
    page = mq.call("agent.wait",after=rows[0]["cursor"],all=True,limit=128)
    emit("history", page=page)
    proof = verify(rows,epoch,page)
    require_test("if score @s deep_hurt matches 0")
    require_test("if score @s deep_mined matches 1")
    field.server_items("obsidian",1)
    field.server_items("water_bucket",1)
    field.server_items("diamond_pickaxe",1)
    field.expect(SOURCE,"air")
    field.expect((SOURCE[0],BANK-2,Z),"stone")
    for p in CUTS:
        field.expect(p,"air")
    for d in range(1,5):
        field.expect((X+d,TOP-d-1,Z),"stone")
    return dict(proof, serverDamageTenths=0, serverMined=1)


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
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
