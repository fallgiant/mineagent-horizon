"""Disposable FleetLab. A pre-armed dispenser spawns one skeleton during a real bite.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/meal_guard_lab.py VERSION

Require a successful shutdown verdict. Even a clean miss cannot prove absorption.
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
from archer_lab import KIT, ORIGIN, read_data, server_line
from emergency_food_lab import require_test
from field import check, X, Y, Z
from rest_lab import audit, emit
from retreat_guard_lab import PEN, facing
from scenarios import server_food
from stair_escape_lab import run as disposable

FOOD = "cooked_mutton"
STACK = "minecraft:" + FOOD
POLICY = dict(goal="food", freshWorld=True, autoRespawn=False, allowBreak=False,
              allowPlace=False, seconds=45)
DISPENSER = f"{X+11} {Y} {Z}"
STATS = dict(mg_eat="minecraft.used:minecraft." + FOOD,
             mg_block="minecraft.custom:minecraft.damage_blocked_by_shield",
             mg_hurt="minecraft.custom:minecraft.damage_taken",
             mg_deal="minecraft.custom:minecraft.damage_dealt")


def setup(proc, epoch, delay):
    field_lab.session(proc, epoch)
    field.reset()
    for cmd in ("gamerule minecraft:spawn_mobs false", "time set 18000", "weather clear",
                f"fill {X-34} {Y-1} {Z-13} {X+34} {Y+9} {Z+13} glass hollow",
                f"fill {X-33} {Y-1} {Z-12} {X+33} {Y-1} {Z+12} smooth_stone",
                "difficulty normal", "effect give @s minecraft:hunger 35 59 true"):
        field.cmd(cmd)
    field.until("15 food", field.player, lambda p: p["food"] <= 15, 35)
    field.cmd("effect clear @s")
    server_food(15)
    require_test("unless data entity @s active_effects[0]")
    require_test(f"unless entity @e[type=!minecraft:player,{PEN}]")
    check(server_line("difficulty") == "The difficulty is Normal", "Unexpected difficulty")
    kit = {**KIT, "hotbar.0": "stone_pickaxe", "hotbar.1": FOOD + " 4"}
    for slot, item in kit.items():
        field.cmd(f"item replace entity @s {slot} with minecraft:{item}")
    field.server_items(FOOD, 4)
    for key, criterion in STATS.items():
        field.cmd(f"scoreboard objectives add {key} {criterion}")
        field.cmd(f"scoreboard players set @s {key} 0")
        require_test(f"if score @s {key} matches 0")
    # The repeater points its input east. The only power source is placed
    # BEFORE campaign_start. A vanilla spawn egg supplies the bow and AI.
    field.cmd(f"setblock {DISPENSER} dispenser[facing=west]")
    field.cmd(f"item replace block {DISPENSER} container.0 with minecraft:skeleton_spawn_egg")
    field.cmd(f"setblock {X+12} {Y} {Z} repeater[facing=east,delay={delay}]")
    field.server_items("skeleton_spawn_egg", 1, owner="block " + DISPENSER)
    field.expect((X+12, Y, Z), "repeater[powered=false]")
    check(math.dist(read_data("Pos"), ORIGIN) < .1 and read_data("Health") == 20, "Bad start")
    field_lab.session(proc, epoch)


def observe():
    s = mq.call("game.get_state")
    check(s["inWorld"] and s["instance"] == field_lab.NAME and s["player"] == "CourseQA2"
          and s["dimension"] == "minecraft:overworld" and not s["dead"] and not s["creative"]
          and not s["inWater"] and s["screen"] in (None, "playing"), "Lost solo survival")
    slots = {i["slot"]: i["item"] for i in s["inventory"]}
    check(slots == {0: "minecraft:stone_pickaxe", 1: STACK, 38: "minecraft:iron_chestplate",
                    40: "minecraft:shield"}, ("Kit changed", slots))
    mobs = [e for e in s["entities"] if e["hostile"] or e["player"]]
    check(not mobs or len(mobs) == 1 and mobs[0]["type"] == "minecraft:skeleton"
          and type(mobs[0]["id"]) is int and mobs[0]["health"] in (None, 20),
          ("Unexpected enemy", mobs))
    mob = mobs[0] if mobs else {}
    return dict(tick=s["tick"], pos=s["position"], hp=s["health"], yaw=s["yaw"], food=s["food"],
                using=s["usingItem"], blocking=s["blocking"], slot=s["selected"],
                meat=sum(i["count"] for i in s["inventory"] if i["item"] == STACK),
                enemy=mob.get("pos"), shooter=mob.get("id"), enemyHP=mob.get("health"),
                draw=mob.get("usingItem"),
                cursor=s["cursor"])


def eating(r):
    return r["using"] is True and r["blocking"] is False and r["slot"] == 1


def verify(rows, page, epoch, blocked):
    a, z = rows[0], rows[-1]
    check(math.dist(a["pos"], ORIGIN) < .1 and a["food"] == 15 and a["meat"] == 4
          and not a["using"] and a["shooter"] is None, "Invalid opening")
    prev = a
    shooter = spawn = confirmed = None
    for r in rows:
        dt = r["tick"] - prev["tick"]
        check((r is a or 0 < dt <= 6) and math.dist(r["pos"], prev["pos"]) <= .6*dt + .8
              and abs(r["pos"][0]-ORIGIN[0]) < 33.5 and abs(r["pos"][2]-ORIGIN[2]) < 12.5
              and Y-.1 <= r["pos"][1] <= Y+1.5 and r["hp"] == 20
              and r["meat"] in (3, 4) and r["meat"] <= prev["meat"]
              and 13 <= r["food"] <= 20, ("Discontinuous or unsafe trial", r))
        check(shooter is None or r["shooter"] == shooter, "Lost sighting history")
        if r["shooter"] is not None:
            if shooter is None:
                shooter, spawn = r["shooter"], r["tick"]
                check(math.dist(ORIGIN, r["enemy"]) <= 11.5, "Wrong spawn")
            # Spawn and living metadata arrive separately. Never infer a
            # healthy mob from its name, or replace the first network ID.
            if r["enemyHP"] == 20:
                if confirmed is None:
                    confirmed = r["tick"]
            else:
                check(r["enemyHP"] is None and confirmed is None and r["tick"]-spawn < 8,
                      "Missing or damaged skeleton after spawn")
        prev = r
    check(confirmed is not None and confirmed-spawn <= 8, "Unconfirmed skeleton health")

    def first(after, match, reason):
        for i in range(after+1, len(rows)):
            if match(rows[i]):
                return i
        raise RuntimeError(reason)

    bite = first(0, eating, "No observed bite")
    draw = first(0, lambda r: r["draw"] is True, "No actual draw")
    check(bite < draw and any(eating(r) and r["tick"] >= rows[draw]["tick"]-6
                              for r in rows[bite:draw]), "Draw did not interrupt a bite")
    release = first(draw-1, lambda r: r["slot"] != 1 and not r["blocking"], "No free hand")
    guard = first(release, lambda r: r["blocking"] is True and r["using"] is True
                  and r["slot"] != 1 and r["enemy"] is not None and facing(r) <= 60,
                  "No actual facing block")
    resume = first(guard, eating, "Did not resume eating")
    check(rows[release]["tick"]-rows[draw]["tick"] <= 8
          and rows[guard]["tick"]-rows[draw]["tick"] <= 20, "Slow handoff")
    check(all(r["meat"] == 4 and r["food"] <= 15 for r in rows[:resume+1])
          and not any(eating(r) for r in rows[release:guard])
          and not any(eating(r) and r["draw"] and math.dist(r["pos"], r["enemy"]) < 16
                      for r in rows[resume:]), "Meal consumed early or resumed in firing range")
    check(rows[resume]["pos"][0] <= ORIGIN[0]-6
          and math.dist(rows[resume]["pos"], rows[resume]["enemy"]) >= 16
          and z["food"] >= 18 and z["meat"] == 3
          and z["tick"]-rows[resume]["tick"] >= 24, "Missing separation or complete second bite")

    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= z["cursor"]
          and [e["id"] for e in events] == list(range(a["cursor"]+1, page["cursor"]+1)),
          "Incomplete event history")
    order = ["campaign_started", "mission_started", "job_started", "mission_step_started",
             "job_completed", "ate", "mission_step_verified", "mission_ended", "campaign_ended"]
    types = [e["type"] for e in events]
    check([t for t in types if t in order] == order and not any(
        t.endswith("_failed") or t in ("job_cancelled", "danger_died", "disconnected", "world_left")
        for t in types), ("Interrupted job", types))
    d = {e["type"]: e["data"] for e in events if e["type"] in order}
    check(d["job_started"]["tool"] == "player.eat" and d["job_started"]["id"]
          and d["job_started"]["id"] == d["job_completed"]["id"]
          and d["job_completed"]["result"] == {"ate": True, "food": z["food"]}
          and d["ate"]["food"] == z["food"] and d["mission_step_started"]["kind"] == "eat"
          and d["mission_step_verified"] == d["mission_step_started"]
          and d["campaign_ended"]["complete"] is True, "Meal receipt mismatch")
    check(blocked is True, "No server-confirmed shield absorption (misses do not qualify)")
    return dict(job=d["job_started"]["id"], food=z["food"], serverBlock=True,
                shooter=shooter, healthDelayTicks=confirmed-spawn,
                **{k+"Tick": rows[i]["tick"]-a["tick"] for k, i in
                   zip(("bite", "draw", "release", "guard", "resume"), (bite, draw, release, guard, resume))})


def trial(proc, epoch, cancelled, delay):
    setup(proc, epoch, delay)
    field.cmd(f"setblock {X+13} {Y} {Z} redstone_block")
    cursors = {k: mq.ctl(k)["last"] for k in ("events", "input-log")}
    rows = [observe()]
    emit("fixture", epoch=epoch, policy=POLICY, delay=delay, start=rows[0])
    check(mq.call("agent.campaign_start", **POLICY)["active"], "Campaign refused")
    deadline = time.monotonic()+45
    last = rows[0]["tick"]
    while time.monotonic() < deadline:
        check(not cancelled() and field_lab.lab.owns_control(proc, field_lab.NAME), "Lost client")
        r = observe()
        if r["tick"] == rows[-1]["tick"]:
            time.sleep(.008)
            continue
        rows.append(r)
        emit("sample", **r)
        if r["tick"]-last >= 16:
            last = r["tick"]
            audit(cursors)
        if r["food"] >= 18 and r["meat"] == 3:
            status = mq.call("agent.campaign_status")
            if not status["active"]:
                check(status["complete"] and not status["creativeSeen"] and not status["respawns"], status)
                break
        check(r["tick"]-rows[0]["tick"] < 440 and r["hp"] == 20, ("Injury or timeout", r))
    else:
        raise RuntimeError("Meal trial timeout")
    field_lab.session(proc, epoch)
    audit(cursors)
    page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
    emit("history", events=[e["type"] for e in page["events"]])
    check(server_line(f"execute if entity @e[type=minecraft:skeleton,{PEN}]") == "Test passed. Count: 1",
          "Expected one surviving skeleton")
    check(server_line(f"execute if entity @e[type=minecraft:skeleton,{PEN},nbt={{Health:20.0f}}]")
          == "Test passed. Count: 1", "Server did not confirm full skeleton health")
    field.server_items("skeleton_spawn_egg", 0, owner="block " + DISPENSER)
    field.server_items(FOOD, 3)
    field.server_items("shield", 1, slots="weapon.offhand")
    require_test("unless data entity @s active_effects[0]")
    require_test("if score @s mg_eat matches 1")
    for key in ("mg_hurt", "mg_deal"):
        require_test(f"if score @s {key} matches 0")
    server_food(rows[-1]["food"])
    check(read_data("Health") == 20, "Server health")
    blocked = server_line("execute if score @s mg_block matches 1..", allow_empty=True) == "Test passed"
    return verify(rows, page, epoch, blocked)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--delay", type=int, choices=range(1, 5), default=4)
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        print(json.dumps(disposable(args.version, lambda: interrupted,
              scenario=lambda *a: trial(*a, args.delay))), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
