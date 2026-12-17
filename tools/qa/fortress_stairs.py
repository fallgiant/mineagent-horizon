"""Supplied navigation isolation. One stationary blaze above an offset fortress stair.

Run via dimension_lab.py VERSION --suite fortress-stairs. A NoAI, NoGravity
blaze cannot descend to the lower floor and bypass the approach. This measures
route selection and a real melee kill, not evasion, ordinary AI or rod RNG.
"""
import argparse
import math
import time

from blaze_waves import Waves, GOAL, PASS
from nether_field import NETHER, call, check, ctl, emit
from rest_lab import audit

ROOM = "x=-11,y=112,z=-7,dx=22,dy=7,dz=14"
SPAWN = [10.5, 116.7, .5]
STAIRS = [(x, 111 + min(x, 4), 3, "netherrack") for x in range(1, 6)]
DECK = [(x, 115, z, "nether_bricks") for x, z in ((6,3), (7,0), (10,0))]


def verify(rows):
    events = [r["event"] for r in rows]
    check(len(rows) >= 8 and events[:2] == ["start", "armed"]
          and events[-2:] == ["stair_result", "restored"]
          and all(e == "stair" for e in events[2:-2]), "Missing ascent sequence")
    start, armed, final = rows[0], rows[1], rows[-2]
    check(start["blazeOnly"] and not start["extraBlaze"] and not start["openField"]
          and not any(start["kit"].get(k) for k in ("bow", "crossbow", "blaze_rod", "blaze_powder"))
          and start["kit"].get("iron_sword") == 1 and armed["goal"] == GOAL
          and armed["stationary"] is True and armed["pos"] == [.5,112,.5],
          "Wrong stair setup")
    pos, tick = armed["pos"], armed["tick"]
    target = None
    low = routed = climbing = landed = hit = gone = False
    for r in rows[2:-2]:
        dt = r["tick"] - tick
        check(0 <= dt <= 16 and math.dist(r["pos"], pos) <= .55*dt + 1.5
              and r["active"] is True and 0 < r["hp"] <= 20, "Interrupted ascent")
        pos, tick = r["pos"], r["tick"]
        x,y,z = pos
        check(111.95 <= y < 119 and -11 < x < 12 and -7 < z < 8, "Left arena")
        mob = r["blaze"]
        if mob is None:
            check(hit, "Blaze lost before melee")
            gone = True
            continue
        check(not gone and type(mob["id"]) is int and target in (None, mob["id"])
              and 0 < mob["health"] <= 20, "Changed target")
        target = mob["id"]
        if mob["health"] == 20:
            check(math.dist(mob["pos"], SPAWN) < .1, "Blaze left perch before contact")
            low |= y < 112.2 and x < 1 and z < 2
            routed |= low and r["action"] == "baritone.goto" and y < 115.95
            climbing |= routed and 1 <= x <= 4 and 1.65 <= z <= 5.35 and 112.6 < y < 115.9
            landed |= climbing and r["ground"] and 6 <= x < 11 and -3 <= z < 6 and 115.95 <= y <= 116.1
        else:
            check(landed, "Damage before reaching deck")
            hit = True
    check(gone and final["audit"] is True and final["kills"] == PASS
          and final["survivors"] == PASS and final["jumps"] == PASS
          and final["terrain"] == [PASS] * len(STAIRS + DECK), "Missing kill or staircase receipts")
    return "stationary_blaze_stair_kill"


class Stairs(Waves):
    def spawn_mobs(self):
        # Enlarge the original room upward only. The original ceiling is
        # removed inside the new shell and every stair is offset from z=0.
        self.command("fill -12 115 -8 12 121 8 obsidian hollow", NETHER)
        self.command("fill -11 115 -7 11 115 7 air", NETHER)
        self.command("fill -11 120 -7 11 120 7 shroomlight", NETHER)
        self.command("fill 6 115 -3 11 115 5 nether_bricks", NETHER)
        for x,y,_,block in STAIRS:
            self.command(f"fill {x} 112 2 {x} {y} 4 {block}", NETHER)
        score = self.objectives["blaze"]
        self.command(f"scoreboard players set @s {score} 0", NETHER)
        self.command(f"execute if score @s {score} matches 0", NETHER, "Test passed")
        self.command(f"execute unless entity @e[type=blaze,{ROOM}]", NETHER, "Test passed")
        self.command(f'summon blaze 10.5 116.7 0.5 {{Tags:["{self.tag}"],NoAI:1b,NoGravity:1b}}', NETHER)
        self.command(f"execute if entity @e[type=blaze,tag={self.tag},{ROOM}]", NETHER,
                     "Test passed. Count: 1")

    def fight(self, seconds):
        self.playing = True
        cursors = {k: ctl(k)["last"] for k in ("input-log","events")}
        tick = self.guard(NETHER)["ticks"]
        emit("armed", goal=GOAL, stationary=True, tick=tick, pos=call("game.get_state")["position"])
        check(call("agent.campaign_start", stages=[GOAL], seconds=seconds)["active"], "Campaign refused")
        deadline = time.monotonic() + seconds
        seen = False
        while time.monotonic() < deadline:
            state = self.guard(NETHER)
            game = call("game.get_state")
            status = call("agent.campaign_status")
            check(state["gamemode"] == "survival" and not state["paused"] and not game["dead"]
                  and status["active"] and not status["creativeSeen"] and not status["respawns"],
                  "Interrupted stair campaign")
            alive = [e for e in game["entities"] if e["type"] == "minecraft:blaze" and e["health"] > 0
                     and -11 <= e["pos"][0] < 12 and 112 <= e["pos"][1] < 120 and -7 <= e["pos"][2] < 8]
            check(len(alive) <= 1, "Extra blaze")
            mob = {k:alive[0][k] for k in ("id","pos","health")} if alive else None
            emit("stair", tick=state["ticks"], pos=game["position"], hp=game["health"], blaze=mob,
                 ground=game["onGround"],
                 phase=status["phase"], action=(status.get("lastResult") or {}).get("action"),
                 active=status["active"])
            audit(cursors)
            if seen and not alive:
                break
            seen |= bool(alive)
            time.sleep(.08)
        else:
            raise RuntimeError("No stair kill")
        self.cancel_audited(cursors)
        # The client may observe zero health before the death animation
        # finishes. Wait passively for server removal before scoring.
        end = state["ticks"] + 24
        until = time.monotonic() + 8
        while self.guard(NETHER)["ticks"] < end:
            check(time.monotonic() < until, "No server death tick")
            time.sleep(.05)
        audit(cursors)
        def test(predicate):
            return self.command("execute " + predicate, NETHER)
        emit("stair_result", audit=True,
             kills=test(f"if score @s {self.objectives['blaze']} matches 1"),
             jumps=test(f"if score @s {self.stats['jump']} matches 3.."),
             survivors=test(f"unless entity @e[type=blaze,{ROOM}]"),
             terrain=[test(f"if block {x} {y} {z} {b}") for x,y,z,b in STAIRS + DECK])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--epoch", required=True)
    parser.add_argument("--seconds", type=int, required=True, choices=range(15,181))
    args = parser.parse_args()
    Stairs(args.epoch).run(args.seconds)
