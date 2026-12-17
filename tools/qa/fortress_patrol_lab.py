"""Supplied fortress scouting under piglin pressure on a disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 300 -- python3 -B -u tools/qa/fortress_patrol_lab.py VERSION

Mirror with --mirror. This tests undamaged passage to visible fortress
masonry with no worn gold. It does not supply or score any blaze loot.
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

from nether_arrival_lab import Arrival, NETHER, OVER, Y, audit, check, emit, field, mq, run, session

# Relevant kit from the first resumed Nether search. Leave out the rubble.
KIT = {"armor.head": "iron_helmet", "armor.chest": "iron_chestplate",
       "armor.legs": "iron_leggings", "armor.feet": "iron_boots", "weapon.offhand": "shield",
       "hotbar.0": "stone_axe", "hotbar.1": "diamond_pickaxe", "hotbar.2": "cooked_porkchop 2",
       "hotbar.3": "cobblestone 64", "hotbar.4": "flint_and_steel", "hotbar.5": "crafting_table"}
POLICY = dict(goal="credits", freshWorld=True, fastStart=True, surveyLakes=True, explore=True,
              allowBreak=True, allowPlace=True, autoRespawn=False, seconds=90)
# At five blocks the piglins immediately fled the zombified mob in both
# live trials. Start it on the flank and keep all three free to move.
LAYOUT = "zombified_positive_z_flank"
PATROL = (("piglin", -1, 0), ("piglin", 2, 2), ("zombified_piglin", -5, 11))
STATS = {"qa_taken": "damage_taken", "qa_dealt": "damage_dealt"}


def deck(sign):
    x0, x1 = sorted((sign*15, sign*25))
    return f"{x0} {Y-1} -20 {x1} {Y-1} 20"


def reached(row, sign):
    x, y, z = map(math.floor, row["pos"])
    return row["ground"] and y == Y and 15 <= x*sign <= 25 and abs(z) <= 20


def verify(rows, sign):
    first = rows[0]
    check(math.dist(first["pos"], [-22*sign+.5, Y, .5]) < .1 and first["ground"], "Bad start")
    check(len(first["mobs"]) == len(PATROL), "Incomplete patrol")
    for kind, x, z in PATROL:
        check(any(e["type"] == "minecraft:"+kind and math.dist(e["pos"], [sign*x+.5, Y, z+.5]) < 2
                  for e in first["mobs"]), "Wrong patrol or spawn drift")
    ids = {e["id"] for e in first["mobs"]}
    check(len(ids) == 3, "Duplicate patrol")
    previous = first
    closest = math.inf
    crossed = False
    routed = False
    for r in rows:
        dt = r["tick"]-previous["tick"]
        x, y, z = r["pos"]
        check(0 <= dt <= 20 and math.dist(r["pos"], previous["pos"]) <= .8 + .5*dt
              and -28 <= x < 29 and -25 <= z < 26 and Y <= y < Y+2, "Broken movement history")
        check(r["health"] == 20 and not r["combat"], "Damage or engagement")
        patrol = [e for e in r["mobs"] if e["id"] in ids]
        for e in patrol:
            if e["type"] == "minecraft:piglin":
                closest = min(closest, math.dist(e["pos"], r["pos"]))
        if r["kind"] == "fortress" and r["action"] == "baritone.goto":
            routed = True
        if abs(x-.5) < 3:
            check(routed and abs(z-.5) >= 9 and len(patrol) == 3 and any(
                e["type"] == "minecraft:piglin" and math.hypot(e["pos"][0]-.5, e["pos"][2]-.5) <= 8
                for e in patrol), "No verified detour around the active patrol")
            crossed = True
        previous = r
    ticks = rows[-1]["tick"]-first["tick"]
    check(crossed and 5 < closest < math.inf and reached(rows[-1], sign) and 0 < ticks <= 1500,
          "Missing safe fortress approach")
    return dict(patrolLayout=LAYOUT, ticks=ticks, closestPiglin=round(closest, 2), mirror=sign < 0, reached=rows[-1]["pos"])


class Patrol(Arrival):
    def prepare(self):
        session(self.proc, self.epoch)
        field.reset()
        self.command("gamerule minecraft:spawn_mobs false", OVER)
        self.command("gamemode spectator @s", OVER)
        self.transfer(OVER, NETHER, f"0.5 {Y} 0.5")
        for cmd in (
            f"fill -29 {Y-1} -26 29 {Y+6} 26 blackstone hollow",
            f"fill -28 {Y-1} -25 28 {Y-1} 25 netherrack",
            f"fill -28 {Y+5} -25 28 {Y+5} 25 shroomlight",
            f"fill {deck(self.sign)} nether_bricks",
            f"kill @e[type=item,x=-29,y={Y-1},z=-26,dx=58,dy=7,dz=52]",
            f"tp @s {-22*self.sign+.5} {Y} 0.5", "gamemode survival @s", "clear @s",
        ):
            self.command(cmd, NETHER)
        for slot, stack in KIT.items():
            self.command(f"item replace entity @s {slot} with {stack}", NETHER)
            name, *count = stack.split()
            self.command(f"execute if items entity @s {slot} {name}", NETHER,
                         f"Test passed. Count: {count[0] if count else 1}")
        for key, stat in STATS.items():
            self.command(f"scoreboard objectives add {key} minecraft.custom:minecraft.{stat}", NETHER)
            self.stats[stat] = key
            self.command(f"scoreboard players set @s {key} 0", NETHER)
            self.command(f"execute if score @s {key} matches 0", NETHER, "Test passed")
        self.command("difficulty normal", NETHER)
        self.command("difficulty", NETHER, "The difficulty is Normal")
        hint = mq.call("agent.progression", **dict(POLICY, goal="dragon", pinnedGather=True, creditsRun=True))
        check(hint["next"]["kind"] == "fortress", ("Wrong initial production stage", hint))
        for kind, x, z in PATROL:
            reply = self.command(f'summon {kind} {self.sign*x+.5} {Y} {z+.5} '
                                 f'{{IsBaby:0b,PersistenceRequired:1b,Tags:["{self.tag}"]}}', NETHER)
            check(reply and "Summoned" in reply[-1], reply)
        field.ticks(3)

    def snapshot(self, active):
        host = self.guard(NETHER)
        state = mq.call("game.get_state")
        status = mq.call("agent.campaign_status")
        check(state["dimension"] == NETHER and state["inWorld"] and not state["dead"]
              and host["gamemode"] == "survival" and not state["creative"] and not host["paused"]
              and not host["player"]["effects"] and status["active"] is active
              and (not active or not status["creativeSeen"] and status["respawns"] == 0),
              "Lost survival session")
        last = status.get("lastResult") or {}
        mobs = [{k: e[k] for k in ("type", "id", "pos")} for e in state["entities"]
                if e["type"] in ("minecraft:piglin", "minecraft:zombified_piglin")]
        return dict(tick=host["ticks"], pos=state["position"], ground=state["onGround"],
                    health=state["health"], combat=state["combat"] != "idle", mobs=mobs,
                    kind=(last.get("next") or {}).get("kind"), phase=status.get("phase"),
                    action=last.get("action"), interrupted=last.get("interrupted"))

    def execute(self):
        self.prepare()
        rows = [self.snapshot(False)]
        emit("fixture", patrolLayout=LAYOUT, policy=POLICY, mirror=self.sign < 0, kit=KIT, **rows[0])
        cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
        transitions = []
        self.playing = True
        check(mq.call("agent.campaign_start", **POLICY)["active"], "Campaign refused")
        deadline = time.monotonic()+80
        while time.monotonic() < deadline:
            row = self.snapshot(True)
            rows.append(row)
            emit("sample", **row)
            audit(cursors, transitions)
            check(not transitions, "Unexpected dimension change")
            if reached(row, self.sign):
                break
            time.sleep(.07)
        # Trial.stop sends a control wait. Cancel natively before the final
        # input audit and leave every lab command until after verification.
        check(not mq.call("agent.campaign_cancel")["active"], "Campaign still active")
        self.snapshot(False)
        self.playing = False
        audit(cursors, transitions)
        check(not transitions, "Unexpected dimension change")
        proof = verify(rows, self.sign)
        self.command("execute if block ~ ~-1 ~ nether_bricks", NETHER, "Test passed")
        self.command(f"execute if entity @e[tag={self.tag}]", NETHER, "Test passed. Count: 3")
        for key in STATS:
            self.command(f"execute if score @s {key} matches 0", NETHER, "Test passed")
        self.cleanup()
        return proof


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--mirror", action="store_true")
    args = parser.parse_args()
    interrupted = False

    def cancel(*_):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        def trial(*params):
            return Patrol(*params, -1 if args.mirror else 1).execute()

        print(json.dumps(run(args.version, lambda: interrupted, trial_fn=trial)), flush=True)
    except Exception as exc:
        emit("verdict", patrolLayout=LAYOUT, mirror=args.mirror, passed=False, reason=str(exc))
        sys.exit(1)
