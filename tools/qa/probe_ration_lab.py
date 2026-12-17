"""Supplied S21 meal choice in a disposable mine, never credits evidence.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 300 -- python3 -B -u tools/qa/probe_ration_lab.py VERSION
Repeat independently with --short (bread restores only five points).
"""
import argparse
import json
import os
import signal
import sys
import time
from collections import Counter

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import deep_meal_lab as mine
from deep_meal_lab import (START, GEAR, GOAL, audit, check, emit, field,
                           field_lab, mq, require_test, run)
from reserve_lab import playing_tick
from scenarios import server_food

STEAK, CHICKEN, BREAD = "cooked_beef", "cooked_chicken", "bread"
FOODS = (STEAK, CHICKEN, BREAD)
PICKS = {0: ("diamond_pickaxe", 1561, 1540), 1: ("iron_pickaxe", 250, 84)}
SUPPLIES = dict(stone_axe=1, bucket=1, water_bucket=1, crafting_table=1, furnace=1,
                flint_and_steel=1, cobblestone=64, birch_planks=1, stick=2)
STATS = dict(dm_cut="mined:minecraft.deepslate", pr_hit="custom:minecraft.damage_taken",
             **{"pr_"+k: "used:minecraft."+k for k in FOODS})


def meals(short, eaten=False):
    return {STEAK: int(not (short and eaten)), CHICKEN: int(not short and not eaten),
            BREAD: int(short)}


def setup(proc, epoch, cancelled, short):
    field_lab.session(proc, epoch)
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    for a, b, block in mine.layout():
        check(not cancelled(), "Interrupted setup")
        field.cmd(f"fill {field.xyz(a)} {field.xyz(b)} {block}")
    field.tp(*START)
    field.ticks(10)
    bag = dict(SUPPLIES, **{k: n for k, n in meals(short).items() if n})
    kit = dict(bag, **dict.fromkeys(GEAR.values(), 1), **{v[0]: 1 for v in PICKS.values()})
    mine.supply(PICKS, bag, kit, FOODS, STATS, 36-len(bag)-len(PICKS))
    mine.stairs(False)
    field.cmd("difficulty normal")
    field.cmd("effect give @s minecraft:hunger 40 59 true")
    field.until("14 hunger", field.player, lambda p: p["food"] <= 14, 40)
    field.cmd("effect clear @s")
    field.ticks(5)
    server_food(14)
    playing_tick(proc, epoch, cancelled)
    emit("fixture", short=short, kit=kit, epoch=epoch, goal=GOAL, start=START, food=14)


def sample(proc, epoch, cancelled, active):
    tick = playing_tick(proc, epoch, cancelled)
    state = mq.call("game.get_state", entities=False)
    status = mq.call("agent.campaign_status")
    check(state["instance"] == field_lab.NAME and state["inWorld"]
          and state["dimension"] == field_lab.lab.credits.OVERWORLD
          and not state["creative"] and not state["dead"] and state["health"] == 20
          and not state["inWater"] and status["active"] is active
          and (not active or status["creativeSeen"] is False and status["respawns"] == 0),
          "Lost healthy dry survival trial")
    bag = Counter()
    for item in state["inventory"]:
        bag[item["item"].removeprefix("minecraft:")] += item["count"]
    row = dict(tick=tick, pos=state["block"], ground=state["onGround"], cursor=state["cursor"],
               food=state["food"], items={k: bag[k] for k in FOODS},
               legs=status["deepLakeLegs"] if active else 0,
               strategy=(status.get("lastResult") or {}).get("strategy") if active else None)
    emit("sample", **row)
    return row


def verify(rows, epoch, page, short):
    first, last = rows[0], rows[-1]
    initial, after = meals(short), meals(short, True)
    check(first["ground"] and first["pos"] == START and first["food"] == 14
          and not first["legs"] and first["items"] == initial, "Wrong starting meal or stance")
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= last["cursor"]
          and [e["id"] for e in events] == list(range(first["cursor"]+1, page["cursor"]+1)),
          "Incomplete history")
    evidence = [e for e in events if e["type"] in ("campaign_started", "ate")]
    check([e["type"] for e in evidence] == ["campaign_started", "ate"]
          and evidence[1]["data"]["food"] == 20 and not any(
              e["type"].endswith("_failed") or e["type"] in ("world_left", "player_died",
              "damage_taken", "player_hurt", "disconnected", "crafting_completed", "furnace_completed")
              for e in events), "Interrupted or unverified meal")
    receipt = evidence[1]["id"]
    prev = first
    fed = flight = None
    for row in rows:
        check(0 <= row["tick"]-prev["tick"] <= 35 and row["cursor"] >= prev["cursor"]
              and row["legs"] >= prev["legs"] and row["food"] in (14, 20)
              and row["items"] in (initial, after), "Trace gap or unexpected meal")
        check(row["food"] >= prev["food"], "Hunger regressed")
        if fed is not None:
            check(row["items"] == after and row["food"] == 20, "Wrong reserve after eating")
        elif row["cursor"] >= receipt and row["items"] == after and row["food"] == 20:
            fed = row["tick"]
        if row["legs"] or row["strategy"] == "deep_lake_probe":
            check(not short and fed is not None and row["legs"] > 0, "Unfunded probe")
            if flight is None:
                check(row["legs"] == 1 and row["strategy"] == "deep_lake_probe", "Missing first leg")
                flight = row["tick"]
        if not short and flight is None:
            check(row["pos"] == START, "Moved before the probe")
        check(row["pos"][1] >= START[1] - (0 if short else 4), "Unexpected descent")
        prev = row
    check(fed is not None, "Missing post-meal state")
    if short:
        check(last["tick"]-fed >= 12 and any(e["type"] == "mission_ended" and e["id"] > receipt
              and (e["data"].get("next") or {}).get("kind") == "forage" for e in events),
              "No return to foraging after the smaller reserve")
    else:
        check(flight is not None and last["tick"] > flight and last["ground"]
              and last["pos"][1] == START[1]-4, "No funded probe landing")
        mine.descent(rows)
    return dict(short=short, consumed=STEAK if short else CHICKEN, retained=after,
                mealTick=fed, probeTick=flight, landing=last["pos"])


def trial(proc, epoch, cancelled, short):
    setup(proc, epoch, cancelled, short)
    x, y, z = START
    before = {tuple(b[:3]): b[3].split("[")[0].removeprefix("minecraft:") for b in
              mq.ctl("blocks", x-7, y-5, z-7, x+7, y+3, z+7)["blocks"]}
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    rows = [sample(proc, epoch, cancelled, False)]
    check(mq.call("agent.campaign_start", **GOAL)["active"], "Campaign refused")
    fed = None
    try:
        deadline = time.monotonic()+GOAL["seconds"]-10
        while time.monotonic() < deadline:
            row = sample(proc, epoch, cancelled, True)
            rows.append(row)
            if len(rows) % 10 == 0:
                audit(cursors)
            if row["food"] == 20 and row["items"] == meals(short, True) and fed is None:
                fed = row["tick"]
            check(row["items"] in (meals(short), meals(short, True)), "Consumed wrong ration")
            if short and fed is not None and row["tick"]-fed >= 25:
                break
            if not short and row["ground"] and row["pos"][1] == y-4:
                break
            time.sleep(.035)
        else:
            raise RuntimeError("Meal or descent timed out")
    finally:
        check(not mq.call("agent.campaign_cancel")["active"], "Cancellation failed")
        audit(cursors)
    field_lab.session(proc, epoch)
    page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
    emit("history", page=page)
    proof = verify(rows, epoch, page, short)
    server_food(20)
    require_test("if score @s pr_hit matches 0")
    for k, n in proof["retained"].items():
        field.server_items(k, n)
        require_test(f"if score @s pr_{k} matches {int(k == proof['consumed'])}")
    if short:
        require_test("if score @s dm_cut matches 0")
        mine.stairs(False)
    else:
        proof.update(mine.verify_terrain(rows, before))
    return proof


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--short", action="store_true")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        print(json.dumps(run(args.version, lambda: interrupted,
              scenario=lambda *a: trial(*a, short=args.short))), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
