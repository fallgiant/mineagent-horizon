"""Real portal entry, Nether gold mining and an unassisted distant trader search.

python3 -B tools/qa/isolated_lane.py --mib 2030 --seconds 580 -- \
  python3 -B -u tools/qa/portal_barter_lab.py VERSION --case all

Supplied linked gates, tools, boots and powder. No gold currency, destination
hint, generated loot or commands while playing. The empty control has no
merchant. A real non-pearl reward is a trade, never an eye completion.
"""
import argparse
from collections import Counter
import math
import os
import signal
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-4"

from barter_lab import KIT, REWARDS, inventory
from bastion_checkpoint_lab import LAB, Arrival, owns_control, report, run_cases
from field import check, ticks
import mq
from nether_arrival_lab import audit
from nether_field import NETHER, OVER
from portal_spring import scan

# Mining next to any piglin is unsafe even through walls. Offset the initially
# occluded trader far enough from the *whole* exposed vein on both layouts.
CASES = {"west": (-1, 46), "east": (1, 51), "empty": (1, None)}
STAGES = [dict(goal="portal"), dict(goal="eyes", count=1, freshWorld=True, allowBreak=True, allowPlace=True)]
GEAR = {**KIT, "hotbar.3": "iron_pickaxe", "hotbar.4": "crafting_table"}
STAT = dict(hurt="custom:minecraft.damage_taken", dealt="custom:minecraft.damage_dealt",
            ore="mined:minecraft.nether_gold_ore", nuggets="picked_up:minecraft.gold_nugget",
            ingot="crafted:minecraft.gold_ingot", eye="crafted:minecraft.ender_eye")
GATE = ["fill -1 111 0 2 115 0 obsidian", "fill 0 112 0 1 114 0 air",
        "fill 0 112 0 1 114 0 nether_portal[axis=x]"]


def terrain(case):
    d, _ = CASES[case]
    return ["fill -7 110 -4 7 119 58 netherrack hollow",
            "fill -6 111 -3 6 111 57 netherrack",
            "fill -6 118 -3 6 118 57 shroomlight",
            "fill -6 112 -3 6 117 -2 basalt",
            *GATE,
            f"fill {-4*d} 112 5 {-4*d} 113 16 nether_gold_ore",
            f"fill {4*d} 112 6 {4*d} 113 15 nether_gold_ore",
            f"fill {-6*d} 111 21 0 111 24 lava",
            f"fill {-6*d} 112 25 {2*d} 117 26 basalt",
            "fill -6 111 32 6 111 57 polished_blackstone_bricks",
            "fill -6 112 32 -6 117 57 blackstone",
            "fill 6 112 32 6 117 57 blackstone",
            f"fill {-5*d} 112 39 {-4*d} 115 40 chiseled_polished_blackstone"]


def audit_vein(case, cells):
    d, _ = CASES[case]
    expected = {(x, y, z) for x, first, end in [(-4*d, 5, 17), (4*d, 6, 16)]
                for z in range(first, end) for y in (112, 113)}
    exposed = {p for p, block in cells.items() if block == "nether_gold_ore"}
    check(exposed <= expected and all(cells.get(p, "air") == "air" for p in expected-exposed),
          "Unexpected vein edits")
    return sorted(expected-exposed)


def verify(case, rows, transitions):
    d, target = CASES[case]
    check(len(transitions) == 1 and rows[0]["dim"] == OVER and rows[-1]["dim"] == NETHER,
          "Portal crossing missing")
    contact, arrived, flank, found, offer, receipt = (None,)*6
    last = None
    peak = 0
    for row in rows:
        x, y, z = map(math.floor, row["pos"])
        inv = Counter(row["inv"])
        check(row["hp"] == 20 and not row["dead"], "Unsafe passage")
        if last and last["dim"] == row["dim"]:
            dt = row["tick"] - last["tick"]
            check(0 <= dt <= 28 and math.dist(row["pos"], last["pos"]) <= 1.5+.6*dt, "Telemetry gap")
        last = row
        if row["dim"] == OVER:
            check(arrived is None and y == 112 and not inv["gold_ingot"] and not inv["gold_nugget"],
                  "Invalid starting kit")
            if z == 0 and x in (0, 1):
                contact = contact if contact is not None else row["tick"]
            continue
        if arrived is None:
            check(contact is not None and x in (0, 1) and y == 112 and abs(z) <= 1,
                  "Wrong arrival gate")
            arrived = row["seconds"]
        check(y == 112 and abs(x) <= 6 and -1 <= z <= 57, "Escaped the supplied course")
        if 21 <= z <= 26:
            check(d*x >= 1 and (z < 25 or d*x >= 3), "Wrong flank or lava crossing")
            flank = row["seconds"]
        peak = max(peak, inv["gold_nugget"])
        if row.get("screen", "playing") != "playing":
            continue  # cursor contents are absent from the inventory snapshot
        if inv["gold_ingot"] and found is None:
            check(peak >= 9 and z < 21 and inv["gold_ingot"] == 1, "Unverified ingot")
            found = row["seconds"]
        if found is not None and not inv["gold_ingot"] and offer is None:
            check(target and flank and row["merchant"] is not None and row["merchant"] <= 5 and z > 26,
                  "Not near verified trader")
            offer = row["tick"]
        loot = Counter({k: inv[k] for k in REWARDS if inv[k]})
        if inv["ender_eye"]:
            loot["ender_pearl"] += inv["ender_eye"]
        if loot:
            check(offer is not None and row["tick"]-offer >= 80 and len(loot) == 1
                  and (receipt is None or receipt == loot), "Unmatched item gain")
            receipt = loot
    # A second drop may arrive between opening the table and the recipe
    # consuming nine nuggets. Reconcile the full count against the server's
    # picked_up counter and the independently verified single craft below.
    picked = inv["gold_nugget"] + 9
    check(found and flank and rows[-1]["pos"][2] >= 32 and peak <= picked,
          "Missing mined currency, crossing or pickup")
    eye = bool(receipt and receipt["ender_pearl"])
    check(bool(receipt) == bool(target) and inv["gold_ingot"] == int(not target)
          and inv["ender_eye"] == int(eye) and inv["blaze_powder"] == int(not eye)
          and rows[-1]["completed"] == eye, "Unverified outcome")
    return dict(case=case, seconds=rows[-1]["seconds"], entered=arrived, crafted=found, flank=flank,
                nuggets=picked, peakCarried=peak, spent=int(bool(target)), pickups=dict(receipt or {}), eye=eye,
                outcome="eye" if eye else "non_pearl" if receipt else "no_trader")


class Passage(Arrival):
    def setup(self):
        d, target = CASES[self.case]
        self.command("gamerule minecraft:spawn_mobs false", OVER)
        self.command("gamemode spectator @s", OVER)
        self.command("tp @s 0.5 112 4.5", OVER)
        for line in ["fill -6 110 -6 6 119 7 stone hollow", "fill -5 111 -5 5 111 6 stone", *GATE]:
            self.command(line, OVER)
        self.transfer(OVER, NETHER, "0.5 112 3.5")
        for line in terrain(self.case):
            self.command(line, NETHER)
        self.command("kill @e[type=item,x=-7,y=110,z=-4,dx=14,dy=9,dz=62]", NETHER)
        self.command("difficulty normal", NETHER)
        self.command("difficulty", NETHER, "The difficulty is Normal")
        self.command("execute unless entity @e[type=piglin,distance=..64]", NETHER, "Test passed")
        self.command("execute if block 0 112 0 nether_portal[axis=x]", NETHER, "Test passed")
        self.command("execute if block 0 113 25 basalt", NETHER, "Test passed")
        check(not audit_vein(self.case, scan(-4,112,5,4,113,16)), "Missing ore before handoff")
        self.trader = None
        if target:
            # Inspect the live merchant before returning for the actual handoff.
            self.command(f"tp @s 0.5 112 {target-4}.5", NETHER)
            self.command(f'summon piglin {d*3+.5} 112 {target+.5} {{Tags:["{self.tag}"],IsBaby:0b}}', NETHER)
            ticks(6)
            actors = [e for e in mq.call("game.get_state")["entities"] if e["type"] == "minecraft:piglin"]
            check(len(actors) == 1 and math.dist(actors[0]["pos"], [d*3+.5,112,target+.5]) < 2,
                  "Missing live trader")
            self.trader = actors[0]["uuid"]
        self.transfer(NETHER, OVER, "0.5 112 4.5")
        for cmd in ("tp @s 0.5 112 4.5 180 0", "gamemode survival @s", "clear @s", "effect clear @s",
                    "effect give @s instant_health 1 10 true", "effect give @s saturation 1 20 true"):
            self.command(cmd, OVER)
        for slot, stack in GEAR.items():
            self.command(f"item replace entity @s {slot} with {stack}", OVER)
        for i, (stat, criterion) in enumerate({**STAT, **{k: f"picked_up:minecraft.{k}" for k in REWARDS}}.items()):
            name = self.tag + str(i)
            chat = self.command(f"scoreboard objectives add {name} minecraft.{criterion}", OVER)
            check(chat and "Created" in chat[-1], chat)
            self.stats[stat] = name
            self.command(f"scoreboard players set @s {name} 0", OVER)
        ticks(22)
        self.command("execute if block 0 112 0 nether_portal[axis=x]", OVER, "Test passed")
        expected = Counter({item.split()[0]: int((item.split()+["1"])[1]) for item in GEAR.values()})
        check(inventory(mq.call("game.get_state")) == expected, "Wrong kit or supplied currency")

    def fight(self, seconds):
        self.playing = True
        rows, transitions = [], []
        cursors = {key: mq.ctl(key)["last"] for key in ("events", "input-log")}
        began = time.monotonic()
        while True:
            check(not self.cancelled(), "Interrupted")
            check(owns_control(self.proc, LAB), "Lost disposable client")
            host = mq.ctl("state")
            server = mq.ctl("status")["server"]
            bridge = mq.call("mineagent.bridge_status")
            check(host["world"] == "FleetLab" and host["dimension"] in (OVER, NETHER)
                  and host["gamemode"] == "survival" and server["address"] == "local"
                  and server["players"] == [server["name"]] == ["CourseQA2"]
                  and bridge["instance"] == LAB and bridge["epoch"] == self.epoch,
                  "Changed world, player or bridge")
            audit(cursors, transitions, itinerary=((OVER, NETHER),))
            check(time.monotonic()-began < seconds, "Trial timeout")
            if not bridge["inWorld"] or not host.get("player") or server["dimension"] != host["dimension"]:
                check(rows and rows[-1]["dim"] == OVER and bridge.get("player") in (None, "", "CourseQA2"),
                      "Unexpected level unload")
                continue
            check(bridge["player"] == "CourseQA2", "Wrong player")
            game = mq.call("game.get_state")
            status = mq.call("agent.campaign_status")
            elapsed = round(time.monotonic()-began, 3)
            check(not status.get("creativeSeen") and not status.get("respawns")
                  and not game.get("dead") and elapsed < seconds, "Failed or timed out")
            if host["dimension"] != game.get("dimension"):
                continue
            inv = inventory(game)
            merchant = next((e["distance"] for e in game["entities"] if e["uuid"] == self.trader), None)
            row = dict(dim=game["dimension"], pos=game["position"], hp=game["health"], dead=game["dead"],
                       tick=host["ticks"], seconds=elapsed, inv=inv, merchant=merchant, phase=status.get("phase"),
                       action=(status.get("lastResult") or {}).get("action"), screen=host["screen"],
                       drops=[(e["name"],e["pos"]) for e in game["entities"] if e["type"] == "minecraft:item"],
                       completed=bool(status.get("complete") and not status["active"]))
            rows.append(row)
            report("step", case=self.case, **row)
            if len(rows) == 1:
                check(row["dim"] == OVER and mq.call("agent.campaign_start", stages=STAGES, seconds=seconds)["active"],
                      "Campaign refused")
                continue
            if host["screen"] == "playing" and (row["completed"] or (self.trader and any(inv[k] for k in REWARDS if k != "ender_pearl"))
                    or (not self.trader and row["dim"] == NETHER and row["pos"][2] >= 32 and inv["gold_ingot"])):
                break
            check(status["active"], "Premature campaign exit")
            time.sleep(.05)
        # Trial.stop issues an agent-origin control socket wait. Avoid
        # recording that command during the audited cancellation window.
        audit(cursors, transitions, itinerary=((OVER, NETHER),))
        if mq.call("agent.campaign_status")["active"]:
            check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still active")
        audit(cursors, transitions, itinerary=((OVER, NETHER),))
        self.playing = False
        self.metrics = verify(self.case, rows, transitions)
        end = inventory(mq.call("game.get_state"))
        check(end == rows[-1]["inv"], "Inventory changed during cancellation")
        vein = audit_vein(self.case, scan(-4,112,5,4,113,16))
        count = len(vein)
        check(2 <= count <= 6 and 2*count <= self.metrics["nuggets"] <= 6*count,
              "Invalid cut count or nugget yield")
        self.metrics["vein"] = vein
        scores = dict(hurt=0, dealt=0, ore=count, ingot=1, nuggets=self.metrics["nuggets"],
                      eye=int(self.metrics["eye"]))
        for k, name in self.stats.items():
            n = scores.get(k, self.metrics["pickups"].get(k, 0))
            self.command(f"execute if score @s {name} matches {n}", NETHER, "Test passed")
        self.command("execute if block 0 112 0 nether_portal[axis=x]", NETHER, "Test passed")
        if self.trader:
            self.command(f"execute if entity @e[type=piglin,tag={self.tag}]", NETHER, "Test passed. Count: 1")


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=(*CASES, "all"), default="all")
    parser.add_argument("--seconds", type=int, default=120)
    parser.add_argument("--require-eye", action="store_true")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    run_cases(args.version, CASES if args.case == "all" else [args.case], 0, args.seconds,
              args.require_eye, lambda: interrupted, Passage)
