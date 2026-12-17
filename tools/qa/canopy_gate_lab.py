"""Supplied active Nether portal in a translated floating crimson canopy crop.

Modes fresh and charged begin in survival on an uncooled gate. Charged
consumes 40 contact ticks before handoff. Linked begins at the Overworld gate.
Outside the crop is cleared to isolate the drop. Remote lava and hanging vines
outside the route are omitted. No steering after handoff. The charged mode
requires a complete rebound through the Overworld and back. Fresh requires
a direct exit, so any unwanted transit is a regression.
"""
import argparse
import math
import os
from pathlib import Path
import signal
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-4"

from barter_lab import KIT
from bastion_checkpoint_lab import Arrival, LAB, owns_control, report, run_cases
from field import check, ticks
import mq
from nether_arrival_lab import POLICY, audit
from nether_field import NETHER, OVER
from portal_spring import scan

PORTAL = "fill -1 112 0 0 114 0 nether_portal[axis=x]"
CUTS = {(-1, 114, 1), (-1, 113, 1), (-1, 113, 4)}
GEAR = {**KIT, "armor.feet": "iron_boots", "hotbar.2": "iron_pickaxe"}
BOUND = (-3, 110, 0, 1, 115, 5)


def terrain():
    return Path(__file__).with_name("canopy_gate_terrain.txt").read_text().splitlines()


def inspect(before, cells):
    removed = set(before) - set(cells)
    check(removed <= CUTS and all(before.get(k) == v for k, v in cells.items()),
          ("Unexpected edit", removed))
    return sorted(removed)


def verify(rows, charged=False):
    stair = landing = left = None
    for row in rows:
        if row["dim"]==OVER and charged and abs(row["pos"][2]-.5)>=.81:
            left = row["tick"] if left is None else left
        if row["dim"]==NETHER and charged and left is not None:
            check(row["tick"]-left>=12, "Missing cooldown interval")
            break
    check(not charged or left is not None, "Never stepped out of the arrival portal")
    for row in rows:
        if row["dim"] == OVER:
            check(stair is None, "Portal reentry")
            continue
        x, y, z = map(math.floor, row["pos"])
        check(row["hp"] == 20 and 109 <= y <= 114, "Damage or fall")
        if (x, y, z) == (-1, 113, 1) and set(map(tuple,row["cuts"])) == CUTS-{(-1,113,4)}:
            stair = row["tick"]
        if x == -2 and y == 112 and 1 <= z <= 4 and row["ground"]:
            check(stair is not None and stair < row["tick"], "Missing stair crossing")
            landing = row["tick"]
    check(landing and landing < rows[-1]["tick"] and rows[-1]["ground"]
          and rows[-1]["pos"][2] >= 5 and rows[-1]["pos"][1] <= 111 and len(rows[-1]["cuts"]) == 3,
          "No controlled exit beyond the bough")
    return dict(stair=stair, landing=landing, elapsed=rows[-1]["seconds"])


class Canopy(Arrival):
    def setup(self):
        self.command("gamerule minecraft:spawn_mobs false", OVER)
        self.command("gamemode spectator @s", OVER)
        self.command("tp @s 0.5 112 4.5", OVER)
        for line in ["fill -6 110 -6 6 119 7 stone hollow", "fill -5 111 -5 5 111 6 stone",
                     "fill -2 111 0 1 115 0 obsidian", "fill -1 112 0 0 114 0 air", PORTAL]:
            self.command(line, OVER)
        self.transfer(OVER, NETHER, "0.5 112 0.5")
        self.command("fill -15 99 -10 10 121 16 air", NETHER)
        for line in terrain():
            self.command("fill "+line, NETHER)
        self.command("kill @e[type=item,distance=..32]", NETHER)
        self.command("difficulty normal", NETHER)
        dim = NETHER
        if self.case == "linked":
            self.command(PORTAL, NETHER)
            self.transfer(NETHER, OVER, "0.5 112 4.5")
            dim = OVER
        for cmd in ("gamemode survival @s", "clear @s", "effect clear @s",
                    "effect give @s instant_health 1 10 true", "effect give @s saturation 1 20 true"):
            self.command(cmd, dim)
        for slot, stack in GEAR.items():
            self.command(f"item replace entity @s {slot} with {stack}", dim)
        for name, stat in [("hurt", "custom:minecraft.damage_taken"), ("wart", "mined:minecraft.nether_wart_block")]:
            key = self.tag + name
            self.command(f"scoreboard objectives add {key} minecraft.{stat}", dim)
            self.command(f"scoreboard players set @s {key} 0", dim)
            self.stats[name] = key
        ticks(25)
        cooldown=self.command("data get entity @s PortalCooldown", dim)[-1:]
        check(cooldown and cooldown[0].endswith(": 0"), "Unexpected residual cooldown")
        report("prepared", cooldown=cooldown)
        if dim == NETHER:
            self.command(PORTAL, dim)
            if self.case == "charged":
                ticks(40)
        self.command("execute if block 0 112 0 nether_portal[axis=x]", dim, "Test passed")

    def fight(self, seconds):
        rows, transitions = [], []
        self.playing = True
        cursors = {key: mq.ctl(key)["last"] for key in ("events", "input-log")}
        itinerary = {"linked": ((OVER,NETHER),), "charged": ((NETHER,OVER),(OVER,NETHER)), "fresh": ()}[self.case]
        traced=False
        before = None
        start = time.monotonic()
        while time.monotonic()-start < seconds:
            check(not self.cancelled(), "Interrupted")
            host = mq.ctl("state")
            dim = host["dimension"]
            server = mq.ctl("status")["server"]
            bridge = mq.call("mineagent.bridge_status")
            check(owns_control(self.proc, LAB) and host["world"]=="FleetLab" and dim in (OVER,NETHER)
                  and host["gamemode"] == "survival" and server["address"] == "local"
                  and server["players"] == [server["name"]] == ["CourseQA2"]
                  and bridge["instance"] == LAB and bridge["epoch"] == self.epoch, "Lost trial identity")
            audit(cursors, transitions, itinerary=itinerary)
            if not bridge["inWorld"] or not host.get("player") or server["dimension"]!=dim:
                check(itinerary and rows and any(rows[-1]["dim"]==src for src,_ in itinerary), "Unexpected unload")
                continue
            check(bridge["player"]=="CourseQA2", "Unexpected player")
            game = mq.call("game.get_state")
            if game.get("dimension") != dim:
                check(any(dim==src for src,_ in itinerary), "Unexpected crossing")
                continue
            status = mq.call("agent.campaign_status")
            check(game["dimension"] == dim and game["health"] == 20 and not game["dead"]
                  and not status.get("creativeSeen") and not status.get("respawns"), "Unsafe play")
            cuts = []
            if dim == NETHER:
                cells = scan(*BOUND)
                if self.case=="charged" and not transitions and mq.ctl("state")["dimension"]!=dim:
                    continue  # The crop read straddled the expected rebound. Audit the event next.
                check(cells.get((0,112,0))=="nether_portal", "Lost aperture or unexpected portal reentry")
                if before is None:
                    before = cells
                    check(all(before[p] == "nether_wart_block" for p in CUTS)
                          and before[0,112,0] == "nether_portal", "Invalid initial canopy")
                cuts = inspect(before, cells)
            aim = mq.call("world.get_crosshair_target") if status.get("phase")=="nether_clearance" else None
            row = dict(aim=aim, dim=dim, tick=host["ticks"], pos=game["position"], cuts=cuts,
                       yaw=game.get("yaw"), pitch=game.get("pitch"), hp=game["health"], ground=game.get("onGround", host["player"].get("on_ground")),
                       phase=status.get("phase"), seconds=round(time.monotonic()-start, 3))
            report("sample", **row)
            rows.append(row)
            if len(rows) == 1:
                check(dim == (OVER if self.case=="linked" else NETHER), "Incorrect start dimension")
                policy = dict(POLICY, allowPlace=True)
                if self.case=="linked":
                    policy = dict(stages=[dict(goal="portal"), {k:v for k,v in policy.items() if k!="seconds"}], seconds=90)
                check(mq.call("agent.campaign_start", **policy)["active"], "Campaign refused")
            else:
                check(status["active"], "Premature end")
            if not traced and len(cuts)==2 and dim==NETHER:
                # Full guards and crop scans span several ticks. Record the
                # short jump at game tick rate, auditing the entire interval.
                traced=True
                for _ in range(45):
                    check(not self.cancelled() and time.monotonic()-start < seconds,"Timeout")
                    g=mq.call("game.get_state")
                    check(g["dimension"]==NETHER and g["health"]==20 and not g["dead"], "Unsafe landing")
                    at=mq.ctl("state")
                    check(at["dimension"]==NETHER and at["gamemode"]=="survival" and at["world"]=="FleetLab","Unexpected transition")
                    sample=dict(dim=NETHER,tick=at["ticks"],pos=g["position"],cuts=cuts,hp=g["health"],
                                ground=g["onGround"],seconds=round(time.monotonic()-start,3))
                    report("jump",**sample)
                    rows.append(sample)
                    if g["onGround"] and g["position"][0]<-1 and g["position"][2]>1: break
                audit(cursors, transitions, itinerary=itinerary)
            if dim == NETHER and row["ground"] and len(cuts) == 3 and row["pos"][2] >= 5 and row["pos"][1] <= 111:
                break
            time.sleep(.025)
        check(not mq.call("agent.campaign_cancel")["active"], "Cancellation failed")
        audit(cursors, transitions, itinerary=itinerary)
        self.playing = False
        check(len(transitions) == len(itinerary), "Missing transition")
        proof = verify(rows, self.case=="charged")
        for key, n in [("hurt", 0), ("wart", 3)]:
            self.command(f"execute if score @s {self.stats[key]} matches {n}", NETHER, "Test passed")
        for x,y,z in CUTS:
            self.command(f"execute if block {x} {y} {z} air", NETHER, "Test passed")
        self.command("execute if block -1 112 1 nether_wart_block", NETHER, "Test passed")
        self.metrics = dict(case=self.case, **proof)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=["fresh","charged","linked"], default="fresh")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    run_cases(args.version, [args.case], 0, 45, False, lambda: interrupted, Canopy)
