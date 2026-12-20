"""One natural ghast shot at a supplied, isolated Nether ledge. Never credits evidence.

eval "$(agentdesk env)"
python3 -B -u tools/qa/ghast_lab.py VERSION

MINEAGENT_QA_TPS is optional. Missing flight samples fail even at high rates.
Only the final verdict after clean shutdown counts. No retries or attachment.
"""
import argparse
import json
import math
import os
import re
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import field
import mq
from emergency_food_lab import emit
from field import check
from field_lab import NAME, lab, session
from nether_arrival_lab import Arrival, NETHER, OVER, Y, audit
from poultry_lab import extend
from qa_speed import accelerate
from stair_escape_lab import run

POLICY = dict(goal="credits", freshWorld=True, allowBreak=False, allowPlace=False,
              autoRespawn=False, seconds=60)
ORIGIN = [.5, Y, .5]
SLOTS = {36: "iron_boots", 37: "iron_leggings", 38: "iron_chestplate",
         39: "iron_helmet", 40: "shield"}
BLOCK = "gh_block"
DEATH = "gh_deaths"


def health(chat):
    check(chat, "No server health")
    match = re.fullmatch(r"CourseQA2 has the following entity data: (\d+(?:\.\d+)?)[fF]?", chat[-1])
    check(match and 0 < float(match[1]) <= 20, ("Server did not confirm survival", chat))
    return float(match[1])


def observe():
    s = mq.call("game.get_state")
    check(s["instance"] == NAME and s["player"] == "CourseQA2" and s["inWorld"]
          and s["dimension"] == NETHER and not s["creative"] and not s["dead"]
          and not s["inWater"] and s["screen"] in (None, "playing"), "Lost Nether survival")
    slots = {i["slot"]: i["item"].removeprefix("minecraft:") for i in s["inventory"]}
    check(all(slots.get(k) == v for k, v in SLOTS.items())
          and sorted(slots.values()) == sorted([*SLOTS.values(), "stone_axe", "iron_pickaxe"]),
          ("Equipment changed", slots))
    threats = [e for e in s["entities"] if e["player"] or e["hostile"]
               or e["type"] not in ("minecraft:item", "minecraft:experience_orb")]
    ghasts = [e for e in threats if e["type"] == "minecraft:ghast"]
    shots = [e for e in threats if e["type"] == "minecraft:fireball"]
    check(len(ghasts) <= 1 and len(shots) <= 1 and len(threats) == len(ghasts) + len(shots)
          and not any(e["player"] for e in threats), ("Uncontrolled threats", threats))
    ghast, shot = (ghasts or [{}])[0], (shots or [{}])[0]
    return dict(tick=s["tick"], cursor=s["cursor"], hp=s["health"], pos=s["position"],
                yaw=s["yaw"], using=s["usingItem"], blocking=s["blocking"],
                held=slots.get(s["selected"]), ghast=ghast.get("id"), shooter=ghast.get("pos"),
                projectile=shot.get("id"), ball=shot.get("pos"))


def verify(rows, events, *, blocked, no_death, server_hp):
    a, z = rows[0], rows[-1]
    check(a["hp"] == 20 and a["held"] == "stone_axe" and not a["using"] and not a["blocking"]
          and a["ball"] is None and math.dist(a["pos"], ORIGIN) < .12, "Invalid handoff")
    check([e["id"] for e in events] == list(range(a["cursor"]+1, z["cursor"]+1)), "Event gap")
    types = [e["type"] for e in events]
    check(types.count("campaign_started") == 1 and not any(t in types for t in
          ("danger_died", "stopped", "campaign_ended", "world_left", "disconnected")),
          ("Campaign interruption", types))
    prev = a
    flight = []
    shooter = None
    for r in rows:
        dt = r["tick"] - prev["tick"]
        check((r is a or 0 < dt <= 5) and r["cursor"] >= prev["cursor"]
              and 0 < r["hp"] <= 20 and math.dist(r["pos"], ORIGIN) < 1.5
              and math.dist(r["pos"], prev["pos"]) <= .65*dt+.2, ("Lost ledge or samples", r))
        if r["ghast"] is not None:
            if shooter is None:
                shooter = r["ghast"]
            check(type(shooter) is int and r["ghast"] == shooter, "Different shooter")
        if r["ball"] is not None:
            check(type(r["projectile"]) is int and r["ghast"] is not None and r["shooter"]
                  and r["projectile"] != shooter, "Unattributed shot")
            if flight:
                p = flight[-1]
                check(prev is p and p["projectile"] == r["projectile"]
                      and math.dist(r["ball"], p["ball"]) <= dt * 2.5 + .5,
                      "Different or discontinuous projectile")
            flight.append(r)
        else:
            check(r["projectile"] is None, "Missing shot position")
        prev = r
    check(len(flight) >= 3, "No observed flight")
    first, last = flight[0], flight[-1]
    started = events[types.index("campaign_started")]["id"]
    check(first["cursor"] >= started, "Shot preceded campaign handoff")

    def distance(r):
        return math.dist(r["ball"], r["pos"])

    check(math.dist(first["ball"], first["shooter"]) < 11 and distance(first) >= 11
          and distance(last) <= 4.5 and distance(first)-distance(last) >= 8
          and last["tick"] - first["tick"] >= 6
          and all(distance(q) <= distance(p)+.1 for p, q in zip(flight, flight[1:])),
          "Not a closing shot from the ghast")
    guards = []
    for r in flight:
        p, ball = r["pos"], r["ball"]
        angle = math.degrees(math.atan2(p[0]-ball[0], ball[2]-p[2]))
        if (r["using"] is True and r["blocking"] is True and r["held"] in (None, "iron_pickaxe")
                and abs((r["yaw"]-angle+180) % 360-180) <= 30):
            guards.append(r)
        else:
            guards.clear()
    check(len(guards) >= 2 and guards[-1]["tick"] - guards[0]["tick"] >= 2,
          "No sustained facing shield near impact")
    check(z["tick"] - last["tick"] >= 12 and z["ball"] is None and z["tick"]-a["tick"] <= 240,
          "No post-impact survival window")
    check(blocked is True and no_death is True and 0 < server_hp <= 20,
          "No independent server-confirmed block and survival")
    return dict(shooter=shooter, shot=first["projectile"], shotSamples=len(flight),
                closingBlocks=round(distance(first)-distance(last), 2),
                guardSamples=len(guards), guardLeadTicks=last["tick"]-guards[0]["tick"],
                postShotTicks=z["tick"]-last["tick"], minimumHp=min(r["hp"] for r in rows),
                serverHealth=server_hp, serverBlock=True, noDeaths=True)


class Ghast(Arrival):
    def server(self, text, expected=None):
        return self.command(text, NETHER, expected)

    def prepare(self):
        session(self.proc, self.epoch)
        field.reset()
        self.command("gamerule minecraft:spawn_mobs false", OVER)
        self.command("gamemode spectator @s", OVER)
        self.transfer(OVER, NETHER, f"0.5 {Y} 0.5")
        # A single column above a dry eight-block drop. The ghast can fly
        # freely. An unobstructed shot cannot hit an intervening barrier.
        for cmd in (f"fill -7 {Y-9} -7 30 {Y+11} 7 obsidian hollow",
                    f"fill 0 {Y-8} 0 0 {Y-1} 0 obsidian",
                    f"fill 7 {Y-8} -6 29 {Y-1} 6 obsidian",
                    "kill @e[type=minecraft:item,distance=..40]",
                    f"tp @s 0.5 {Y} 0.5 90 0", "clear @s", "effect clear @s",
                    "difficulty normal"):
            self.server(cmd)
        self.server("difficulty", "The difficulty is Normal")
        self.server("execute unless entity @e[type=!minecraft:player,distance=..35]", "Test passed")
        axe = mq.call("game.get_state")["selected"]
        for slot, item in zip(["armor.feet", "armor.legs", "armor.chest", "armor.head",
                              "weapon.offhand"], SLOTS.values()):
            self.server(f"item replace entity @s {slot} with minecraft:{item}")
        self.server(f"item replace entity @s hotbar.{axe} with minecraft:stone_axe")
        self.server(f"item replace entity @s hotbar.{(axe+1)%9} with minecraft:iron_pickaxe")
        for obj, criterion in ((BLOCK, "minecraft.custom:minecraft.damage_blocked_by_shield"),
                               (DEATH, "deathCount")):
            self.server(f"scoreboard objectives add {obj} {criterion}")
            self.server(f"scoreboard players set @s {obj} 0")
            self.server(f"execute if score @s {obj} matches 0", "Test passed")
        self.server("gamemode survival @s")
        field.ticks(6)
        state = self.guard(NETHER)
        check(state["gamemode"] == "survival" and not state["paused"] and not state["player"]["effects"]
              and not mq.call("agent.campaign_status")["active"], "Invalid staging")
        speed = accelerate(mq.call)
        # No custom damage, targeting, disabled AI or scripted projectile.
        reply = self.server(f"summon minecraft:ghast 22.5 {Y+3} 0.5")
        check(reply and "Summoned" in reply[-1], ("Ghast summon failed", reply))
        return speed

    def execute(self):
        speed = self.prepare()
        cursors = {k: mq.ctl(k)["last"] for k in ("events", "input-log")}
        start = observe()
        emit("handoff", epoch=self.epoch, policy=POLICY, speed=speed, start=start)
        rows = [start]
        self.playing = True
        check(mq.call("agent.campaign_start", **POLICY)["active"], "Campaign refused")
        deadline = time.monotonic()+25
        last_shot = None
        while time.monotonic() < deadline:
            check(not self.cancelled() and lab.owns_control(self.proc, NAME), "Lost owned client")
            r = observe()
            if r["tick"] == rows[-1]["tick"]:
                time.sleep(.001)
                continue
            rows.append(r)
            emit("sample", **r)
            if r["ball"] is not None:
                last_shot = r["tick"]
            if last_shot is not None and r["tick"]-last_shot >= 12:
                break
            check(r["tick"]-start["tick"] < 240, "No completed flight in 240 ticks")
        else:
            raise RuntimeError("No completed flight in 25 seconds")
        status = mq.call("agent.campaign_status")
        check(status["active"] and not status["creativeSeen"] and not status["respawns"],
              "Campaign lost survival")
        audit(cursors, [], itinerary=())
        # Teardown first, then only read-only server receipts. Never clear
        # threats, change difficulty or rescue the player to secure a pass.
        check(not mq.call("agent.campaign_cancel")["active"], "Campaign still active")
        audit(cursors, [], itinerary=())
        self.playing = False
        blocked = self.server(f"execute if score @s {BLOCK} matches 1..")[-1:] == ["Test passed"]
        no_death = self.server(f"execute if score @s {DEATH} matches 0")[-1:] == ["Test passed"]
        hp = health(self.server("data get entity @s Health"))
        events = []
        extend(events, self.epoch, start["cursor"], rows[-1]["cursor"])
        emit("receipts", events=events, blocked=blocked, noDeath=no_death, serverHealth=hp)
        return dict(speed=speed, **verify(rows, events, blocked=blocked, no_death=no_death, server_hp=hp))


def trial(proc, epoch, cancelled):
    return Ghast(proc, epoch, cancelled, 1).execute()


def finish(proc, epoch):
    state = Ghast(proc, epoch, lambda: False, 1).guard(NETHER)
    check(state["gamemode"] == "survival" and not mq.call("agent.campaign_status")["active"]
          and not mq.call("game.get_state")["dead"], "Unsafe shutdown")


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    interrupted = False

    def cancel(*_):
        global interrupted
        interrupted = True

    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        result = run(parser.parse_args().version, lambda: interrupted, scenario=trial, final_session=finish)
        print(json.dumps(result), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
