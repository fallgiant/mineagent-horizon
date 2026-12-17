"""Supplied solo Nether emergency cooking checkpoint. Never credits evidence.

python3 -B tools/qa/isolated_lane.py --mib 2030 --seconds 300 -- \
  python3 -B -u tools/qa/nether_meal_lab.py VERSION
"""
import argparse
import json
from collections import Counter
import math
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import field
import mq
from emergency_food_lab import emit
from field import check
from field_lab import session
from nether_arrival_lab import Arrival, audit, NETHER, OVER, Y
from poultry_lab import extend
from scenarios import server_food
from stair_escape_lab import run

POLICY = dict(goal="credits", freshWorld=True, fastStart=True, allowBreak=True,
              allowPlace=True, explore=True, autoRespawn=False, seconds=90)
START = dict(diamond_pickaxe=1, furnace=2, chicken=3, stick=1, white_wool=1,
             wooden_pickaxe=1, stone_axe=1, water_bucket=1, bucket=1)
END = {**START, "chicken": 1}
for fuel in ("wooden_pickaxe", "stick", "white_wool"):
    del END[fuel]
SCORES = dict(nm_place=("used:minecraft.furnace", 1), nm_break=("mined:minecraft.furnace", 1),
              nm_recover=("picked_up:minecraft.furnace", 1), nm_raw=("used:minecraft.chicken", 0),
              nm_eat=("used:minecraft.cooked_chicken", 2), nm_damage=("custom:minecraft.damage_taken", 0))
RAW, COOKED = "minecraft:chicken", "minecraft:cooked_chicken"
ORIGIN = [.5, Y, .5]


def verify(rows, events):
    a, z = rows[0], rows[-1]
    check(a["bag"] == START and a["food"] == 10 and abs(a["hp"]-1.78) < .01 and not a["station"]
          and math.dist(a["pos"], ORIGIN) < .1, "Invalid handoff")
    check(z["bag"] == END and not z["station"] and z["food"] >= 18 and z["hp"] > a["hp"],
          "Did not eat, heal and recover the furnace")
    check([e["id"] for e in events] == list(range(a["cursor"]+1, z["cursor"]+1)), "Event gap")
    types = [e["type"] for e in events]
    check(types.count("campaign_started") == types.count("furnace_started") == 1
          and not any(t.endswith("_failed") or t in ("campaign_ended", "job_cancelled",
                      "world_left", "player_died", "disconnected", "crafting_started") for t in types),
          ("Interrupted emergency meal", types))
    steps = [e for e in events if e["type"] == "mission_step_started"
             and e["data"].get("tool") == "furnace.smelt"]
    done = [e for e in events if e["type"] == "furnace_completed"]
    ate = [e for e in events if e["type"] == "ate"]
    check(len(steps) == len(done) == 1 and len(ate) == 2
          and steps[0]["id"] < done[0]["id"] < ate[0]["id"]
          and 14 < ate[0]["data"]["food"] < 18 <= ate[1]["data"]["food"],
          "Expected a cleaned batch followed by two actual meals")
    job = steps[0]["data"]["arguments"]
    d = done[0]["data"]
    check(job["netherChicken"] and job["privateFurnace"] and job["cleanupAfter"]
          and job["input"] == d["input"] == RAW and job["output"] == d["output"] == COOKED
          and job["count"] == d["requestedOutput"] == d["collectedOutput"] == 2
          and d["phase"] == "cleaned" and d["placedByHelper"] and d["ownedStations"] == []
          and d["station"] == "minecraft:furnace" and not d.get("failure"), ("Wrong batch", job, d))
    site = list(map(int, d["position"].split(",")))
    lit = []
    prev = a
    for r in rows:
        dt = r["tick"] - prev["tick"]
        check(r["dim"] == NETHER and 0 <= dt <= 30 and r["cursor"] >= prev["cursor"]
              and r["hp"] >= prev["hp"] and math.dist(r["pos"], prev["pos"]) <= 1+.5*dt
              and math.dist(ORIGIN, r["pos"]) <= 6 and r["bag"].keys() <= START.keys() | {"cooked_chicken"},
              ("Unsafe or discontinuous sample", r))
        if r["station"]:
            check(r["station"]["at"] == site, "Changed cooking site")
            if r["station"]["lit"] and steps[0]["id"] <= r["cursor"] < done[0]["id"]:
                lit.append(r["tick"])
        prev = r
    check(lit and lit[-1]-lit[0] >= 360, "Missing two-item burn")
    return dict(station=site, litTicks=lit[-1]-lit[0], cooked=2, eaten=2, recovered=1,
                food=z["food"], initialHealth=a["hp"], health=z["hp"], elapsedTicks=z["tick"]-a["tick"])


class Meal(Arrival):
    def server(self, command, expected=None):
        return self.command(command, NETHER, expected)

    def receipts(self, final):
        expected = END if final else START
        for key, (_, n) in SCORES.items():
            self.server(f"execute if score @s {key} matches {n if final else 0}", "Test passed")
        for item in sorted(START.keys() | {"cooked_chicken"}):
            n = expected.get(item, 0)
            self.server(f"execute {'if' if n else 'unless'} items entity @s container.* minecraft:{item}",
                        f"Test passed. Count: {n}" if n else "Test passed")
        self.server("execute unless entity @e[type=!minecraft:player,distance=..8]", "Test passed")

    def prepare(self):
        session(self.proc, self.epoch)
        field.reset()
        self.command("gamerule minecraft:spawn_mobs false", OVER)
        field.hungry({})
        if field.player()["food"] > 10:
            self.command("effect give @s minecraft:hunger 12 39 true", OVER)
            field.until("ten hunger", field.player, lambda p: p["food"] <= 10, 13)
        self.command("effect clear @s", OVER)
        field.ticks(8)
        server_food(10)
        self.command("gamemode spectator @s", OVER)
        self.transfer(OVER, NETHER, f"0.5 {Y} 0.5")
        self.server(f"fill -10 {Y-1} -10 10 {Y+6} 10 blackstone hollow")
        self.server(f"fill -9 {Y+5} -9 9 {Y+5} 9 shroomlight")
        self.server("kill @e[type=minecraft:item,distance=..12]")
        self.server(f"tp @s 0.5 {Y} 0.5 0 0")
        self.server("gamemode survival @s")
        self.server("clear @s")
        self.server("difficulty", "The difficulty is Normal")
        self.server("damage @s 18.22 minecraft:generic")
        field.ticks(24)
        for i, (item, n) in enumerate(START.items()):
            self.server(f"item replace entity @s hotbar.{i} with minecraft:{item} {n}")
        for name, (stat, _) in SCORES.items():
            self.server(f"scoreboard objectives add {name} minecraft.{stat}")
            self.server(f"scoreboard players set @s {name} 0")
        field.ticks(5)
        self.receipts(False)
        self.server("execute if entity @s[nbt={foodLevel:10}]", "Test passed. Count: 1")

    def snapshot(self, active):
        host = self.guard(NETHER)
        s = mq.call("game.get_state")
        status = mq.call("agent.campaign_status")
        check(s["dimension"] == NETHER and s["inWorld"] and not s["dead"] and not s["creative"]
              and not s["inWater"] and not host["paused"] and host["gamemode"] == "survival"
              and not host["player"]["effects"] and status["active"] is active
              and (not active or not status["creativeSeen"] and not status["respawns"])
              and not any(e["player"] or e["hostile"] for e in s["entities"]), "Lost quiet Nether survival")
        blocks = mq.ctl("blocks", -8, Y, -8, 8, Y+4, 8)["blocks"]
        check(len(blocks) <= 1 and all(b[3].split("[")[0] == "minecraft:furnace" for b in blocks),
              "Unexpected construction")
        station = dict(at=blocks[0][:3], lit="lit=true" in blocks[0][3]) if blocks else None
        bag = Counter()
        for it in s["inventory"]:
            bag[it["item"].removeprefix("minecraft:")] += it["count"]
        return dict(tick=host["ticks"], cursor=s["cursor"], dim=s["dimension"], pos=s["position"],
                    hp=s["health"], food=s["food"], bag=dict(bag), station=station, phase=status.get("phase"))

    def execute(self):
        self.prepare()
        start = self.snapshot(False)
        check(start["bag"] == START and abs(start["hp"]-1.78) < .01 and start["food"] == 10
              and not start["station"], ("Invalid fixture", start))
        emit("handoff", epoch=self.epoch, goal=POLICY, **start)
        cursors = {key: mq.ctl(key)["last"] for key in ("input-log", "events")}
        cursor, rows, events = start["cursor"], [start], []
        self.playing = True
        check(mq.call("agent.campaign_start", **POLICY)["active"], "Campaign refused")
        deadline = time.monotonic()+80
        while time.monotonic() < deadline:
            r = self.snapshot(True)
            cursor = extend(events, self.epoch, cursor, r["cursor"])
            audit(cursors, [], itinerary=())
            if any(r[k] != rows[-1][k] for k in ("food","hp","bag","station","phase")):
                emit("sample", **r)
            rows.append(r)
            if r["food"] >= 18 and r["hp"] > start["hp"] and sum(e["type"] == "ate" for e in events) >= 2:
                break
            time.sleep(.12)
        else:
            raise RuntimeError(("No completed recovery within 80 seconds", rows[-1]))
        check(not mq.call("agent.campaign_cancel")["active"], "Still active")
        audit(cursors, [], itinerary=())
        proof = verify(rows, events)
        self.playing = False
        self.receipts(True)
        return proof


def trial(proc, epoch, cancelled):
    return Meal(proc, epoch, cancelled, 1).execute()


def final_session(proc, epoch):
    host = Meal(proc, epoch, lambda: False, 1).guard(NETHER)
    check(host["gamemode"] == "survival" and not mq.call("agent.campaign_status")["active"], "Unsafe finish")


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    interrupted = False

    def cancel(*_):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        result = run(parser.parse_args().version, lambda: interrupted, scenario=trial, final_session=final_session)
        print(json.dumps(result), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
