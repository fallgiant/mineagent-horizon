"""Defend a survival journey against a free-moving zombie in disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/walker_lab.py VERSION --case chest

Repeat with --case full. Both require natural route completion, a server kill
and no damage over the entire journey. Supplied fixtures never count as wins.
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
from archer_lab import read_data, server_line
from emergency_food_lab import require_test
from end_arena import damage_baseline, stopped_hurts
from field import X, Y, Z, check
from pillager_meal_lab import kit
from rest_lab import audit, emit
from retreat_meal_lab import ORIGIN, PEN, run

END = [X+26, Y, Z]
# The walker must intercept the route within the seven-block defense radius.
SPAWN = [X+9.5, Y, Z+6.5]
WEAPON = {"chest": "stone_axe", "full": "iron_sword"}
POLICY = dict(stages=[dict(goal="route", waypoints=[dict(zip("xyz", END))],
                           allowBreak=False, allowPlace=False, explore=False)],
              autoRespawn=False, seconds=45)
STATS = dict(walk_dealt="minecraft.custom:minecraft.damage_dealt",
             walk_kills="minecraft.killed:minecraft.zombie")


def gear(case):
    return {i: v for i, v in kit("zombie").items() if case == "full" or i in (38, 40)}


def setup(case):
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd("time set 18000")
    field.cmd(f"fill {X-34} {Y-1} {Z-16} {X+34} {Y+9} {Z+16} glass hollow")
    field.cmd(f"fill {X-33} {Y-1} {Z-15} {X+33} {Y-1} {Z+15} smooth_stone")
    field.cmd("difficulty normal")
    check(server_line("difficulty") == "The difficulty is Normal"
          and server_line("gamerule minecraft:spawn_mobs").endswith(" false"), "Invalid arena rules")
    field.supply(**{WEAPON[case]: 1})
    for slot, item in gear(case).values():
        field.cmd(f"item replace entity @s {slot} with minecraft:{item}")
        field.server_items(item, 1, slots=slot)
    for key, stat in STATS.items():
        field.cmd(f"scoreboard objectives add {key} {stat}")
        require_test(f"unless score @s {key} matches 1..")
    require_test(f"unless entity @e[type=!minecraft:player,{PEN}]")
    field.ticks(5)


def observe(proc, epoch, cancelled, case):
    check(not cancelled(), "Interrupted")
    field_lab.session(proc, epoch)
    host = mq.ctl("state")
    state = mq.call("game.get_state")
    status = mq.call("agent.campaign_status")
    check(host["gamemode"] == "survival" and not host["paused"] and not host["player"]["effects"]
          and state["inWorld"] and not state["creative"] and not state["dead"]
          and not state["inWater"] and state["air"] == 300, "Lost dry Survival session")
    inv = {i["slot"]: i["item"] for i in state["inventory"]}
    expected = {i: "minecraft:"+v[1] for i, v in gear(case).items()}
    check({i: v for i, v in inv.items() if 36 <= i <= 40} == expected
          and "minecraft:"+WEAPON[case] in inv.values(), "Equipment changed")
    mobs = [e for e in state["entities"] if e["hostile"] or e["player"]]
    check(len(mobs) <= 1 and all(e["type"] == "minecraft:zombie" and not e["player"] for e in mobs),
          "Unexpected opponent")
    mob = mobs[0] if mobs else {}
    return dict(tick=host["ticks"], cursor=state["cursor"], pos=state["position"], hp=state["health"],
                held=inv.get(state["selected"]), navigation=state["navigation"], combat=state["combat"],
                mob=mob.get("id"), mobPos=mob.get("pos"), mobHP=mob.get("health"),
                active=status["active"], phase=status.get("phase"), complete=status.get("complete"),
                respawns=status.get("respawns"), creativeSeen=status.get("creativeSeen"))


def verify(case, rows, damage, page, epoch):
    start, end = rows[0], rows[-1]
    check(start["active"] is False and start["mob"] is not None and start["mobHP"] == 20
          and math.dist(start["pos"], ORIGIN) < .1 and math.dist(start["mobPos"], SPAWN) < 2,
          "Invalid route handoff")
    check(damage["available"] is True and damage["method"] == "paired_drains"
          and damage["scope"] == "setup_to_stop" and damage["possiblyTruncated"] is False
          and all(h["taken"] == 0 for h in damage["records"]), "Missing server history or took damage")
    check(all(0 < b["tick"]-a["tick"] <= 18 and b["cursor"] >= a["cursor"]
              for a, b in zip(rows, rows[1:])) and all(r["hp"] == 20 for r in rows)
          and all(r["active"] is True for r in rows[1:-1])
          and all(r["respawns"] == 0 and r["creativeSeen"] is False for r in rows[1:]),
          "Lost journey continuity")
    check(end["active"] is False and end["complete"] is True and end["phase"] == "completed"
          and list(map(math.floor, end["pos"])) == END, "Route never completed")
    # Demand actual observed death. Disappearance or losing tracking cannot substitute.
    death = next((i for i, r in enumerate(rows) if r["mobHP"] == 0), None)
    check(death and all(r["mob"] == start["mob"] and 0 <= r["mobHP"] <= 20 for r in rows[:death+1])
          and all((r["mob"],r["mobHP"]) in ((None,None),(start["mob"],0)) for r in rows[death:]),
          "Lost zombie identity or no death observation")
    hit = next(i for i in range(death+1) if rows[i]["mobHP"] < 20)
    strike, kill = rows[hit], rows[death]
    check(hit < death and any(r["pos"][0]-ORIGIN[0] >= .5 and r["navigation"] == "moving"
                              and r["combat"] == "idle" for r in rows[1:hit]),
          "No travel before combat")
    # Z is perpendicular to the entire route. Closing cannot be explained
    # by the ordinary waypoints or by the mob walking into a stationary bot.
    check(any(r["pos"][2]-ORIGIN[2] >= .5 and r["combat"] != "idle" for r in rows[1:hit+1])
          and math.dist(start["mobPos"], strike["mobPos"]) >= 1.
          and math.dist(strike["pos"], strike["mobPos"]) <= 6.
          and strike["held"] == "minecraft:"+WEAPON[case], "No deliberate close and first strike")
    check(strike["tick"]-start["tick"] <= 100 and kill["tick"]-strike["tick"] <= 150
          and all(r["phase"] not in ("evading_mobs", "escaping", "retreating_mine")
                  and r["pos"][2] >= ORIGIN[2]-.75 for r in rows[1:death+1]),
          "Fled or stalled during interception")
    check(any(r["combat"] == "idle" and r["navigation"] == "moving"
              and r["pos"][0] > kill["pos"][0]+3 and r["tick"]-kill["tick"] <= 70
              for r in rows[death+1:-1]) and end["tick"]-kill["tick"] <= 230,
          "No prompt return to work")
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= end["cursor"]
          and [e["id"] for e in events] == list(range(start["cursor"]+1, page["cursor"]+1))
          and not any(e["type"] in ("player_died","player_damaged","world_left","disconnected",
                                     "combat_started","campaign_recovery") for e in events),
          "Lost history, external combat or restarted journey")
    attacks = [e for e in events if e["type"] == "combat_technique" and e["data"]["attack"]]
    check(len(attacks) >= 2 and all(e["data"]["targetId"] == start["mob"]
          and e["data"]["held"] == "minecraft:"+WEAPON[case] for e in attacks)
          and rows[hit-1]["cursor"] <= attacks[0]["id"] <= strike["cursor"]
          and attacks[-1]["id"] <= kill["cursor"]
          and any(e["type"] == "navigation_arrived" and e["data"]["position"] == END
                  and e["id"] > kill["cursor"] for e in events),
          "Missing weapon, target or resumed arrival receipt")
    return dict(case=case, firstHitTicks=strike["tick"]-start["tick"], strikes=len(attacks),
                fightTicks=kill["tick"]-strike["tick"], finalHealth=end["hp"],
                onwardTicks=end["tick"]-kill["tick"], destination=END)


def trial(proc, epoch, cancelled, case):
    field_lab.session(proc, epoch)
    setup(case)
    field_lab.session(proc, epoch)
    baseline = damage_baseline(epoch)
    check(baseline["setup"]["available"] and not baseline["setup"]["possiblyTruncated"],
          "Missing server damage baseline")
    check("Summoned" in server_line(f"summon minecraft:zombie {field.xyz(SPAWN)} {{IsBaby:0b}}"),
          "Zombie did not spawn")
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    start = observe(proc, epoch, cancelled, case)
    rows = [start]
    emit("start", epoch=epoch, case=case, policy=POLICY, **start)
    check(mq.call("agent.campaign_start", **POLICY)["active"] is True, "Campaign refused")
    deadline = time.monotonic()+48
    while time.monotonic() < deadline:
        row = observe(proc, epoch, cancelled, case)
        rows.append(row)
        emit("sample", **row)
        if not row["active"]:
            break
        if len(rows) % 8 == 0:
            audit(cursors)
        time.sleep(.05)
    else:
        raise RuntimeError("Walk timed out")
    audit(cursors)
    damage = stopped_hurts(baseline, epoch)
    page = mq.call("agent.wait", after=start["cursor"], all=True, limit=128)
    emit("history", damage=damage, events=[(e["id"], e["type"], e.get("data")
         if e["type"] == "combat_technique" else None) for e in page["events"]])
    proof = verify(case, rows, damage, page, epoch)
    field_lab.session(proc, epoch)
    require_test("if score @s walk_kills matches 1")
    require_test("if score @s walk_dealt matches 190..")
    require_test(f"unless entity @e[type=minecraft:zombie,{PEN}]")
    check(list(map(math.floor, read_data("Pos"))) == END, "Server disagrees with destination")
    return dict(**proof, serverKills=1)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=tuple(WEAPON), required=True)
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        print(json.dumps(run(args.version, lambda: interrupted,
                             trial_fn=lambda *a: trial(*a, args.case))), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, case=args.case, reason=str(exc))
        sys.exit(1)
