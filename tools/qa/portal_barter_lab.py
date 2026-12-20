"""Real portal entry, Nether gold mining and an unassisted distant trader search.

python3 -B tools/qa/isolated_lane.py --mib 2030 --seconds 580 -- \
  python3 -B -u tools/qa/portal_barter_lab.py VERSION --case all

Opt-in two earned batches (separate from the original --case all):
python3 -B tools/qa/isolated_lane.py --mib 2030 --seconds 390 -- \
  python3 -B -u tools/qa/portal_barter_lab.py VERSION --case resupply --seconds 240

Opt-in fortress to bastion handoff, with neither powder nor pearls supplied:
python3 -B tools/qa/isolated_lane.py --mib 2030 --seconds 510 -- \
  python3 -B -u tools/qa/portal_barter_lab.py VERSION --case chain --seconds 360

Use --case withdrawal for an active cage followed by a shielded mining
alcove outside the spawner radius and a mobile merchant farther down the hall.
Add --ranged to withdrawal to supply one ordinary bow and 16 arrows.
A pass additionally requires a server bow use and observed arrow spend
during the pre-rod hunt. Neither a bow use nor a blaze kill proves a bow kill.
Supplied linked gates, tools, boots and (except chain/withdrawal) powder. No gold currency, destination
hint, generated loot or commands while playing. The empty control has no
merchant. A real non-pearl reward is a trade, never an eye completion.
MINEAGENT_QA_TPS opts into local fast-forward before handoff. Seconds
in telemetry remain wall time. --seconds caps both campaign game time and
wall time. Accelerated receipts use native inventory snapshot ticks;
a sampling gap invalidates the run even when a server statistic matches.
"""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import nullcontext
import math
import os
import re
import signal
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-4"

from barter_lab import KIT, REWARDS, inventory
from bastion_checkpoint_lab import LAB, Arrival, owns_control, report, run_cases
from field import check, ticks
import mq
from nether_arrival_lab import audit
from nether_field import NETHER, OVER, count_result
from portal_spring import scan

# Mining next to any piglin is unsafe even through walls. Offset the initially
# occluded trader far enough from the *whole* exposed vein on both layouts.
CASES = {"west": (-1, 46), "east": (1, 51), "empty": (1, None)}
SINGLE_CASES = tuple(CASES)
CASES["resupply"] = (1, 46)
CASES["chain"] = (1, 51)
CASES["withdrawal"] = (1, 74)
HUNTS = ("chain", "withdrawal")
CAGE = (-2, 113, 18)
CHAIN_STATS = dict(kills="killed:minecraft.blaze", rods="picked_up:minecraft.blaze_rod",
                   powder="crafted:minecraft.blaze_powder")
STAGES = [dict(goal="portal"), dict(goal="eyes", count=1, freshWorld=True, allowBreak=True, allowPlace=True)]
GEAR = {**KIT, "hotbar.3": "iron_pickaxe", "hotbar.4": "crafting_table"}
STAT = dict(hurt="custom:minecraft.damage_taken", dealt="custom:minecraft.damage_dealt",
            ore="mined:minecraft.nether_gold_ore", nuggets="picked_up:minecraft.gold_nugget",
            ingot="crafted:minecraft.gold_ingot", eye="crafted:minecraft.ender_eye")
GATE = ["fill -1 111 0 2 115 0 obsidian", "fill 0 112 0 1 114 0 air",
        "fill 0 112 0 1 114 0 nether_portal[axis=x]"]


def chain_observations(game, bridge, client):
    """Passive snapshots taken on adjacent ticks, never verification inputs."""
    adapter = bridge.get("adapter") or {}
    player = client["player"] if isinstance(client.get("player"), dict) else {}
    slots = {i["slot"]: i["item"].removeprefix("minecraft:")
             for i in game["inventory"] if "slot" in i}
    motion = adapter["motion"].split() if isinstance(adapter.get("motion"), str) else []
    fire = next((flag == "fire=true" for flag in motion if flag in ("fire=true", "fire=false")), None)
    details = dict(food=game.get("food"), saturation=game.get("saturation"),
                   selected=game.get("selected"), held=slots.get(game.get("selected")),
                   offhand=slots.get(40), blocking=game.get("blocking"), usingItem=game.get("usingItem"),
                   shieldCooldown=player.get("shield_cooldown"), combat=game.get("combat"),
                   survival=game.get("survival"), yaw=game.get("yaw"), pitch=game.get("pitch"),
                   hurtTime=adapter.get("hurtTime", player.get("hurt_time")),
                   damageTaken=adapter.get("damageTaken"), onFire=game.get("onFire", fire),
                   gameTick=game.get("tick"), clientTick=client.get("ticks"))
    # Native status exposes projectile velocity. Older clients may only
    # show a subset of nearby projectiles among the 24 closest entities.
    shots = client.get("projectiles")
    native = isinstance(shots, list)
    if not native:
        shots = [e for e in game.get("entities", []) if e.get("type") in (
            "minecraft:small_fireball", "minecraft:fireball", "minecraft:arrow",
            "minecraft:spectral_arrow", "minecraft:trident", "minecraft:wither_skull")]
    observed = []
    for shot in shots:
        if not isinstance(shot, dict):
            continue
        pos = shot.get("position" if native else "pos")
        if not isinstance(pos, (tuple, list)) or len(pos) != 3 or not all(
                isinstance(v, (int, float)) and math.isfinite(v) for v in pos):
            continue
        motion = shot.get("velocity")
        if not isinstance(motion, (tuple, list)) or len(motion) != 3 or not all(
                isinstance(v, (int, float)) and math.isfinite(v) for v in motion):
            motion = None
        observed.append(dict(kind=shot.get("kind" if native else "type"), id=shot.get("id"),
                             pos=[round(v, 2) for v in pos], distance=round(math.dist(pos, game["position"]), 2),
                             velocity=[round(v, 3) for v in motion] if motion else None))
    details.update(projectileSource="status" if native else "entities", projectileCount=len(observed),
                   projectiles=sorted(observed, key=lambda v: v["distance"])[:4])
    return details


ARROWS = 16


def gear(case, ranged=False):
    if ranged:
        check(case == "withdrawal", "Ranged kit only for withdrawal")
        return {**gear(case), "hotbar.2": "bow", "hotbar.5": f"arrow {ARROWS}"}
    if case in HUNTS:
        return {k: v for k, v in GEAR.items() if v != "blaze_powder"}
    return {**GEAR, "hotbar.2": "blaze_powder 12"} if case == "resupply" else GEAR


def stages(case):
    # Two real rolls can yield at most eight pearls. Even a lucky first roll
    # must leave the ordinary eyes goal active for the supply trip.
    return [STAGES[0], dict(STAGES[1], count=12)] if case == "resupply" else STAGES


class Resupply:
    """Inventory ledger for two separately earned, paid and received rolls."""

    def __init__(self):
        self.crafts, self.offers, self.receipts = [], [], []
        self.loot = Counter()
        self.picked = 0
        self.first_batch = None

    def observe(self, row):
        if row["dim"] != NETHER or row["screen"] != "playing":
            return False
        inv = Counter(row["inv"])
        z = math.floor(row["pos"][2])
        check(not row["completed"] and not inv["ender_eye"] and inv["blaze_powder"] == 12,
              "Unexpected eye credit or missing powder")
        held = len(self.crafts) - len(self.offers)
        wallet = inv["gold_ingot"]
        check(wallet in (0, 1), "Multiple ingots in one batch")
        if wallet > held:
            batch = len(self.crafts)
            check(batch == len(self.receipts) < 2 and self.picked >= 9 * (batch+1)
                  and (z < 21 if batch == 0 else z >= 70), "Missing independent funded craft")
            self.crafts.append(row["tick"])
        elif wallet < held:
            check(row["merchant"] is not None and row["merchant"] <= 5 and 32 <= z < 65,
                  "Payment away from merchant")
            self.offers.append(row["tick"])
        picked = inv["gold_nugget"] + 9 * len(self.crafts)
        check(picked >= self.picked, "Lost currency")
        if picked > self.picked:
            check((not self.offers and z < 21) or (len(self.receipts) == 1 and z >= 70),
                  "Gold pickup outside independent supply trips")
            self.picked = picked
        loot = Counter({k: inv[k] for k in REWARDS if inv[k]})
        if loot != self.loot:
            delta = loot - self.loot
            check(not self.loot - loot and len(delta) == 1
                  and len(self.offers) == len(self.receipts)+1
                  and row["tick"] - self.offers[-1] >= 80
                  and (not delta["ender_pearl"] or 2 <= delta["ender_pearl"] <= 4),
                  "Unmatched trade receipt")
            self.loot = loot
            self.receipts.append(dict(tick=row["tick"], loot=dict(delta)))
            if len(self.receipts) == 1:
                check(9 <= picked < 18, "Pre-funded second payment")
                self.first_batch = picked
        return len(self.receipts) == 2

    def result(self):
        check(len(self.receipts) == 2 and self.picked >= 18, "Missing resupply or return trade")
        return dict(spent=2, pickups=dict(self.loot), eye=False, outcome="two_trades",
                    nuggets=self.picked, batches=[self.first_batch, self.picked-self.first_batch],
                    crafts=self.crafts, offers=self.offers, receipts=self.receipts,
                    resupplyTicks=self.crafts[1]-self.receipts[0]["tick"],
                    returnTicks=self.offers[1]-self.crafts[1])


def vein_cells(case):
    if case == "withdrawal":
        return scan(-4,112,36,4,113,43)
    cells = scan(-4,112,5,4,113,16)
    if case == "resupply":
        cells.update(scan(-4,112,77,4,113,87))
    return cells


def verify_yield(metrics, vein):
    batches = metrics.get("batches", [metrics["nuggets"]])
    for i, nuggets in enumerate(batches):
        count = sum(int(z >= 77) == i for _, _, z in vein)
        check((2 if not i else 1) <= count <= 6 and 2*count <= nuggets <= 6*count,
              "Invalid cut count or nugget yield")


def veins(case):
    d, _ = CASES[case]
    if case == "withdrawal":
        # Keep both faces outside the cage activation radius. The closest
        # ore is still 31 blocks from the piglin at the time of setup.
        return [(-4, 36, 43), (4, 37, 42)]
    return [(-4*d, 5, 16), (4*d, 6, 15)]


def terrain(case):
    d, _ = CASES[case]
    # The normal west-side buttress at z39–40 would replace four
    # withdrawal ore cells. Keep it beyond the entire mining alcove.
    buttress = 50 if case == "withdrawal" else 39
    commands = [
            "fill -7 110 -4 7 119 58 netherrack hollow",
            "fill -6 111 -3 6 111 57 netherrack",
            "fill -6 118 -3 6 118 57 shroomlight",
            "fill -6 112 -3 6 117 -2 basalt",
            *GATE,
            *(f"fill {x} 112 {start} {x} 113 {end} nether_gold_ore" for x,start,end in veins(case)),
            f"fill {-6*d} 111 21 0 111 24 lava",
            f"fill {-6*d} 112 25 {2*d} 117 26 basalt",
            "fill -6 111 32 6 111 57 polished_blackstone_bricks",
            "fill -6 112 32 -6 117 57 blackstone",
            "fill 6 112 32 6 117 57 blackstone",
            f"fill {-5*d} 112 {buttress} {-4*d} 115 {buttress+1} chiseled_polished_blackstone"]
    if case in HUNTS:
        # The approach is outside activation range at the aperture. A normal
        # spawner can reroll a zero-drop kill. There is no summoned blaze.
        from fortress_hunt_lab import SPAWNER
        commands.extend(["fill -6 111 9 6 111 20 nether_bricks",
                         "fill -6 118 9 6 118 20 nether_bricks",
                         "setblock -2 112 18 nether_bricks",
                         f"setblock {' '.join(map(str, CAGE))} {SPAWNER}"])
    if case == "withdrawal":
        # The second buttress breaks sight from the fortress but remains
        # walkable around its west edge. Neither mob is locked in a cell.
        commands.extend(["fill 1 112 31 6 117 32 basalt",
                         "fill -7 110 57 7 119 81 netherrack hollow",
                         "fill -5 112 57 5 117 58 air",
                         "fill -5 111 57 5 111 80 polished_blackstone_bricks",
                         "fill -5 118 57 5 118 80 shroomlight",
                         "fill -6 112 57 -6 117 80 blackstone",
                         "fill 6 112 57 6 117 80 blackstone"])
    if case == "resupply":
        # Open the far wall onto a second deposit outside the 24-block
        # piglin exclusion radius. Keep the merchant mobile throughout.
        commands.extend(["fill -7 110 57 7 119 92 netherrack hollow",
                         "fill -6 112 57 6 117 58 air",
                         "fill -6 111 57 6 111 91 netherrack",
                         "fill -6 118 57 6 118 91 shroomlight",
                         "fill 4 112 77 4 113 87 nether_gold_ore"])
    return commands


def audit_vein(case, cells):
    expected = {(x, y, z) for x, first, end in veins(case)
                for z in range(first, end+1) for y in (112, 113)}
    if case == "resupply":
        expected.update((4, y, z) for z in range(77, 88) for y in (112, 113))
    exposed = {p for p, block in cells.items() if block == "nether_gold_ore"}
    check(exposed <= expected and all(cells.get(p, "air") == "air" for p in expected-exposed),
          "Unexpected vein edits")
    return sorted(expected-exposed)


def chain_evidence(rows):
    spawned = rod = None
    ids = set()
    approach = False
    for row in rows:
        inv = Counter(row["inv"])
        if row["dim"] == OVER:
            check(not any(inv[k] for k in ("blaze_rod", "blaze_powder", "ender_eye", "ender_pearl")),
                  "Supplied ingredient")
            continue
        if rod is None and row.get("kind") == "fortress" and row["action"] == "baritone.goto":
            approach = True
        if row["blazes"] and spawned is None:
            check(math.dist(row["pos"], CAGE) < 17
                  and min(math.dist(pos, CAGE) for _, pos in row["blazes"]) < 8,
                  "Unexpected blaze origin")
            spawned = row["seconds"]
        ids.update(identity for identity, _ in row["blazes"])
        if rod is None:
            check(not any(inv[k] for k in ("blaze_powder", "ender_eye", "gold_ingot", "gold_nugget")),
                  "Skipped fortress handoff")
            if inv["blaze_rod"]:
                check(spawned is not None and spawned < row["seconds"] and row["pos"][2] < 21,
                      "Rod before hunting")
                rod = row["seconds"]
    check(approach and rod is not None, "No autonomous fortress approach or rod before trading")
    final = Counter(rows[-1]["inv"])
    powder = final["blaze_powder"] + final["ender_eye"]
    rods = final["blaze_rod"] + powder // 2
    check(powder % 2 == 0 and 1 <= rods <= len(ids), "Unreconciled rod balance")
    return dict(spawned=spawned, rodPickup=rod, rods=rods, powder=powder, observedBlazes=len(ids),
                minimumHealth=min(r["hp"] for r in rows))


def accelerated_timing(rows):
    speed = rows[0].get("speed")
    if speed is None:
        check(all("speed" not in row for row in rows), "Unexpected speed change")
        return {}
    check(isinstance(speed, dict) and type(speed.get("rate")) is int
          and speed["rate"] > 20 and type(speed.get("multiplier")) is int
          and speed["multiplier"]*20 == speed["rate"], "Invalid speed")
    maximum = 0
    previous = None
    for row in rows:
        check(row.get("speed") == speed and type(row.get("gameTick")) is int
              and type(row.get("hostTick")) is int and row["tick"] == row["gameTick"]
              and row["gameTick"] >= 0 and row["hostTick"] >= 0, "Missing speed receipt")
        if previous is not None:
            check(row["seconds"] >= previous["seconds"], "Wall clock moved backwards")
            gap = row["gameTick"] - previous["gameTick"]
            check(gap >= 0, "Game clock moved backwards")
            if row["dim"] == previous["dim"]:
                maximum = max(maximum, gap)
        previous = row
    elapsed = rows[-1]["seconds"] - rows[0]["seconds"]
    ticks = rows[-1]["gameTick"] - rows[0]["gameTick"]
    check(ticks > 0 and math.isfinite(elapsed) and elapsed > 0, "No measured interval")
    return dict(speed=speed, gameTicks=ticks, gameSeconds=ticks/20,
                effectiveTPS=round(ticks/elapsed, 2), maxSampleGapTicks=maximum)


def check_deadline(case, rows, budget):
    # The native bot clock advances in game time when accelerated. Reaching
    # its deadline can precede the independent wall timeout by several minutes.
    if rows[-1]["phase"] == "timeout":
        report("campaign_timeout", case=case, budgetSeconds=budget,
               wallSeconds=rows[-1]["seconds"], **accelerated_timing(rows))
        raise RuntimeError("Native campaign timeout")


def verify(case, rows, transitions):
    timing = accelerated_timing(rows)
    if timing:
        # Preserve all host-based checks, including the minimum appraisal
        # wait. Either clock can invalidate an accelerated receipt.
        verify_passage(case, [dict(r, tick=r["hostTick"]) for r in rows], transitions)
    return {**verify_passage(case, rows, transitions), **timing}


def verify_passage(case, rows, transitions):
    d, target = CASES[case]
    check(len(transitions) == 1 and rows[0]["dim"] == OVER and rows[-1]["dim"] == NETHER,
          "Portal crossing missing")
    hunt = chain_evidence(rows) if case in HUNTS else {}
    contact, arrived, flank, found, offer, receipt = (None,)*6
    last = withdrawn = first_gold = None
    peak = 0
    ledger = Resupply() if case == "resupply" else None
    for row in rows:
        x, y, z = map(math.floor, row["pos"])
        inv = Counter(row["inv"])
        check((8 <= row["hp"] <= 20 if hunt and row["dim"] == NETHER else row["hp"] == 20)
              and not row["dead"], "Unsafe passage")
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
        end = 91 if ledger else 80 if case == "withdrawal" else 57
        check((y == 112 or (hunt and z < 21 and 112 < y <= 114)) and abs(x) <= 6 and -1 <= z <= end,
              "Escaped the supplied course")
        if 21 <= z <= 26:
            check(d*x >= 1 and (z < 25 or d*x >= 3), "Wrong flank or lava crossing")
            flank = row["seconds"]
        if case == "withdrawal":
            if 31 <= z <= 32:
                check(x <= 0, "Crossed basalt buttress")
                if row["seconds"] > hunt["rodPickup"] and flank and flank > hunt["rodPickup"]:
                    withdrawn = withdrawn or row["seconds"]
            if first_gold is None and (inv["gold_nugget"] or inv["gold_ingot"]):
                check(withdrawn and row["seconds"] > withdrawn and inv["gold_nugget"]
                      and 34 <= z <= 45 and math.dist(row["pos"], CAGE) > 16,
                      "Gold before observed withdrawal or outside alcove")
                first_gold = row["seconds"]
                hunt.update(withdrawal=withdrawn, firstNugget=first_gold)
        if ledger:
            ledger.observe(row)
            continue
        peak = max(peak, inv["gold_nugget"])
        if row.get("screen", "playing") != "playing":
            continue  # cursor contents are absent from the inventory snapshot
        if inv["gold_ingot"] and found is None:
            site = 33 <= z <= 47 if case == "withdrawal" else z < 21
            check(peak >= 9 and site and inv["gold_ingot"] == 1, "Unverified ingot")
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
    if ledger:
        check(flank is not None, "No observed flank")
        return dict(case=case, seconds=rows[-1]["seconds"], entered=arrived, flank=flank, **ledger.result())
    # A second drop may arrive between opening the table and the recipe
    # consuming nine nuggets. Reconcile the full count against the server's
    # picked_up counter and the independently verified single craft below.
    picked = inv["gold_nugget"] + 9
    check(found and flank and rows[-1]["pos"][2] >= 32 and peak <= picked,
          "Missing mined currency, crossing or pickup")
    eye = bool(receipt and receipt["ender_pearl"])
    check(bool(receipt) == bool(target) and inv["gold_ingot"] == int(not target)
          and inv["ender_eye"] == int(eye) and (hunt or inv["blaze_powder"] == int(not eye))
          and rows[-1]["completed"] == eye, "Unverified outcome")
    return dict(case=case, seconds=rows[-1]["seconds"], entered=arrived, crafted=found, flank=flank,
                nuggets=picked, peakCarried=peak, spent=int(bool(target)), pickups=dict(receipt or {}), eye=eye,
                outcome="eye" if eye else "non_pearl" if receipt else "no_trader", **hunt)


class BowEvidence:
    """Read only sampled inventory and entities. Arrows can be picked back up."""

    def __init__(self):
        self.previous = None
        self.draws = self.spent = self.gains = self.hunting = 0
        self.draw = False
        self.first = None
        self.samples = 0
        self.recent = {}
        self.health_losses = 0

    def observe(self, row):
        inv = Counter(row["inv"])
        if row["screen"] != "playing":
            self.previous = None  # cursor contents are absent in the inventory feed
            self.draw = False
            return
        arrows = inv["arrow"]
        check(inv["bow"] == 1 and 0 <= arrows <= ARROWS, "Unexpected bow or arrow supply")
        if self.samples == 0:
            check(row["dim"] == OVER and arrows == ARROWS, "Missing ranged kit receipt")
        self.samples += 1
        drawing = row["held"] == "bow" and row["usingItem"] is True
        self.draws += int(drawing and not self.draw)
        self.draw = drawing
        if self.previous is not None and self.previous["dim"] == row["dim"]:
            prev = self.previous
            delta = Counter(prev["inv"])["arrow"] - arrows
            self.spent += max(0, delta)
            self.gains += max(0, -delta)
            if (delta > 0 and row["dim"] == NETHER and prev["held"] == "bow"
                    and 0 < row["tick"] - prev["tick"] <= 28 and prev["blazes"]
                    and not any(inv[k] for k in ("blaze_rod","blaze_powder","ender_eye"))):
                self.hunting += delta
                self.first = self.first or row["seconds"]
                # Preserve correlation only. Sword hits, fire and other
                # damage sources cannot be distinguished by the health feed.
                self.recent.update({identity:(hp,row["tick"]) for identity,hp in prev["blazeHP"]
                                    if isinstance(hp,(int,float))})
        for identity,hp in row["blazeHP"]:
            if identity in self.recent and isinstance(hp,(int,float)):
                before,tick = self.recent[identity]
                if hp < before and 0 <= row["tick"]-tick <= 25:
                    self.health_losses += 1
                    del self.recent[identity]
        self.previous = row
        row["bowEvidence"] = dict(draws=self.draws, spent=self.spent, recovered=self.gains,
                                   huntSpend=self.hunting, correlatedHealthLosses=self.health_losses)

    def verify(self, chat, arrows, rod_time):
        match = re.search(r"\bhas (\d+)\b", chat[-1] if chat else "")
        check(match, "Missing bow score")
        uses = int(match[1])
        check(self.hunting > 0 and self.first is not None and self.first < rod_time,
              "No bow-held arrow expenditure before rod")
        check(self.previous and arrows is not None and arrows == Counter(self.previous["inv"])["arrow"]
              and ARROWS - self.spent + self.gains == arrows and self.spent == uses,
              "Bow uses, arrow receipts and server inventory disagree")
        return dict(bowUses=uses, suppliedArrows=ARROWS, remainingArrows=arrows,
                    recoveredArrows=self.gains, huntSpend=self.hunting, firstHuntShot=self.first,
                    observedDraws=self.draws, correlatedHealthLosses=self.health_losses)


class Passage(Arrival):
    ranged = False

    def setup(self):
        d, target = CASES[self.case]
        self.command("gamerule minecraft:spawn_mobs false", OVER)
        self.command("gamemode spectator @s", OVER)
        self.command("tp @s 0.5 112 4.5", OVER)
        for line in ["fill -6 110 -6 6 119 7 stone hollow", "fill -5 111 -5 5 111 6 stone", *GATE]:
            self.command(line, OVER)
        # Center the spectator while preparing the longer course so both
        # veins and the portal fit inside the normal five-chunk view.
        center = {"resupply": 46, "withdrawal": 40}.get(self.case, 3)
        self.transfer(OVER, NETHER, f"0.5 112 {center}.5")
        for line in terrain(self.case):
            self.command(line, NETHER)
        length = {"resupply": 96, "withdrawal": 85}.get(self.case, 62)
        self.command(f"kill @e[type=item,x=-7,y=110,z=-4,dx=14,dy=9,dz={length}]", NETHER)
        self.command("difficulty normal", NETHER)
        self.command("difficulty", NETHER, "The difficulty is Normal")
        self.command("execute unless entity @e[type=piglin,distance=..64]", NETHER, "Test passed")
        self.command("execute if block 0 112 0 nether_portal[axis=x]", NETHER, "Test passed")
        self.command("execute if block 0 113 25 basalt", NETHER, "Test passed")
        if self.case == "withdrawal":
            self.command("execute if block 1 113 31 basalt", NETHER, "Test passed")
            self.command("execute if block 0 113 31 air", NETHER, "Test passed")
        if self.case in HUNTS:
            self.command("execute if block -2 113 18 spawner", NETHER, "Test passed")
            self.command("execute unless entity @e[type=blaze,distance=..60]", NETHER, "Test passed")
        check(not audit_vein(self.case, vein_cells(self.case)), "Missing ore before handoff")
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
        for slot, stack in gear(self.case, self.ranged).items():
            self.command(f"item replace entity @s {slot} with {stack}", OVER)
        extra = CHAIN_STATS if self.case in HUNTS else {}
        if self.ranged:
            extra = {**extra, "bowUses":"used:minecraft.bow"}
        for i, (stat, criterion) in enumerate({**STAT, **extra, **{k: f"picked_up:minecraft.{k}" for k in REWARDS}}.items()):
            name = self.tag + str(i)
            chat = self.command(f"scoreboard objectives add {name} minecraft.{criterion}", OVER)
            check(chat and "Created" in chat[-1], chat)
            self.stats[stat] = name
            self.command(f"scoreboard players set @s {name} 0", OVER)
        ticks(22)
        self.command("execute if block 0 112 0 nether_portal[axis=x]", OVER, "Test passed")
        expected = Counter({item.split()[0]: int((item.split()+["1"])[1]) for item in gear(self.case, self.ranged).values()})
        check(inventory(mq.call("game.get_state")) == expected, "Wrong kit or supplied currency")

    def fight(self, seconds):
        from qa_speed import accelerate
        check(not self.cancelled() and owns_control(self.proc, LAB), "Lost disposable client")
        self.guard(OVER)
        speed = accelerate(mq.call)
        if speed:
            self.guard(OVER)
            report("speed", case=self.case, speed=speed)
        # At high rates the four independent control-socket reads can
        # consume a full sampling period. Overlap only passive reads;
        # native calls remain serial and the audit joins before acting.
        with (ThreadPoolExecutor(max_workers=3) if speed else nullcontext()) as pool:
            self.measure(seconds, speed, pool)

    def measure(self, seconds, speed, pool):
        self.playing = True
        rows, transitions = [], []
        bow = BowEvidence() if self.ranged else None
        ledger = Resupply() if self.case == "resupply" else None
        cursors = {key: mq.ctl(key)["last"] for key in ("events", "input-log")}
        began = time.monotonic()
        while True:
            check(not self.cancelled(), "Interrupted")
            check(owns_control(self.proc, LAB), "Lost disposable client")
            if pool:
                state = pool.submit(mq.ctl, "state")
                info = pool.submit(mq.ctl, "status")
                history = pool.submit(audit, cursors, transitions, itinerary=((OVER, NETHER),))
                bridge = mq.call("mineagent.bridge_status")
                host, client = state.result(), info.result()
                history.result()
            else:
                host = mq.ctl("state")
                client = mq.ctl("status")
                bridge = mq.call("mineagent.bridge_status")
                audit(cursors, transitions, itinerary=((OVER, NETHER),))
            server = client["server"]
            check(host["world"] == "FleetLab" and host["dimension"] in (OVER, NETHER)
                  and host["gamemode"] == "survival" and server["address"] == "local"
                  and server["players"] == [server["name"]] == ["CourseQA2"]
                  and bridge["instance"] == LAB and bridge["epoch"] == self.epoch,
                  "Changed world, player or bridge")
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
            if speed:
                check(type(game.get("tick")) is int and not host["paused"], "Missing running game clock")
                row.update(speed=speed, hostTick=host["ticks"], gameTick=game["tick"], tick=game["tick"])
            if self.case in HUNTS:
                check(not game.get("inLava") and not game.get("creative") and not host["paused"],
                      "Unsafe fortress trial")
                row.update(chain_observations(game, bridge, client))
                row["blazes"] = [(e["id"], e["pos"]) for e in game["entities"] if e["type"] == "minecraft:blaze"]
                row["kind"] = ((status.get("lastResult") or {}).get("next") or {}).get("kind")
            if bow:
                row["ranged"] = True
                row["blazeHP"] = [(e["id"],e.get("health")) for e in game["entities"]
                                  if e["type"] == "minecraft:blaze"]
                bow.observe(row)
            rows.append(row)
            report("step", case=self.case, **row)
            check_deadline(self.case, rows, seconds)
            if len(rows) == 1:
                check(row["dim"] == OVER and mq.call("agent.campaign_start", stages=stages(self.case), seconds=seconds)["active"],
                      "Campaign refused")
                continue
            if ledger:
                if ledger.observe(row):
                    break
            elif host["screen"] == "playing" and (row["completed"] or (self.trader and any(inv[k] for k in REWARDS if k != "ender_pearl"))
                    or (not self.trader and row["dim"] == NETHER and row["pos"][2] >= 32 and inv["gold_ingot"])):
                break
            check(status["active"], "Premature campaign exit")
            if not speed:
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
        vein = audit_vein(self.case, vein_cells(self.case))
        count = len(vein)
        verify_yield(self.metrics, vein)
        self.metrics["vein"] = vein
        scores = dict(hurt=0, dealt=0, ore=count, ingot=2 if ledger else 1, nuggets=self.metrics["nuggets"],
                      eye=int(self.metrics["eye"]))
        if self.case in HUNTS:
            # Reconcile the carried supply against actual server pickup and
            # crafting stats. Zero-drop kills count only as combat evidence.
            for n in range(self.metrics["rods"], self.metrics["observedBlazes"] + 1):
                if self.command(f"execute if score @s {self.stats['kills']} matches {n}", NETHER)[-1:] == ["Test passed"]:
                    self.metrics["kills"] = n
                    break
            check("kills" in self.metrics, "Missing server blaze kills")
            scores.update({k: self.metrics[k] for k in CHAIN_STATS}, dealt="1..", hurt="0..200")
            self.command("execute if block -2 113 18 spawner", NETHER, "Test passed")
        if bow:
            uses = self.command(f"scoreboard players get @s {self.stats['bowUses']}", NETHER)
            arrows = count_result(self.command("execute if items entity @s container.* arrow", NETHER))
            self.metrics.update(ranged=True, **bow.verify(uses, arrows, self.metrics["rodPickup"]))
            scores["bowUses"] = self.metrics["bowUses"]
        for k, name in self.stats.items():
            n = scores.get(k, self.metrics["pickups"].get(k, 0))
            self.command(f"execute if score @s {name} matches {n}", NETHER, "Test passed")
        self.command("execute if block 0 112 0 nether_portal[axis=x]", NETHER, "Test passed")
        if self.trader:
            self.command(f"execute if entity @e[type=piglin,tag={self.tag}]", NETHER, "Test passed. Count: 1")


class RangedPassage(Passage):
    ranged = True


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=(*CASES, "all"), default="all")
    parser.add_argument("--seconds", type=int, default=120)
    parser.add_argument("--require-eye", action="store_true")
    parser.add_argument("--ranged", action="store_true", help="On withdrawal, verify real bow use during the hunt")
    args = parser.parse_args()
    if args.ranged and args.case != "withdrawal":
        parser.error("--ranged requires --case withdrawal")
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    if args.case == "resupply" and args.require_eye:
        parser.error("resupply measures two receipts and cannot complete twelve eyes")
    run_cases(args.version, SINGLE_CASES if args.case == "all" else [args.case], 0, args.seconds,
              args.require_eye, lambda: interrupted, RangedPassage if args.ranged else Passage)
