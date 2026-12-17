"""Disposable Nether checkpoint, never credits evidence.

python3 -B tools/qa/isolated_lane.py --mib 2030 --seconds 300 -- \
  python3 -B -u tools/qa/mixed_pearl_lab.py VERSION

A prearmed dispenser releases one ordinary Enderman during the first appraisal.
No commands, steering or loot overrides during the campaign. A no-drop kill
is reported separately and never claims pickup coverage. --require-pearl
requires an actual pearl from the hunt, not the piglin.
"""
import argparse
from collections import Counter
import math
import os
import signal
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-4"

from barter_lab import Barter, REWARDS, audit, inventory
from bastion_checkpoint_lab import LAB, mq, owns_control, report, run_cases
from field import check, ticks
from nether_field import NETHER, OVER, count_result

POLICY = dict(goal="credits", freshWorld=True, explore=True, allowPlace=False,
              allowBreak=False, autoRespawn=False)
BOX = "x=-12,y=110,z=-24,dx=24,dy=7,dz=32"
DISPENSER = "0 111 -14"


class Evidence:
    """Associate inventory deltas with open offers or the single hunt window."""
    def __init__(self, row):
        self.merchant = row["merchant"]
        self.origin = row["pos"]
        self.spent = self.hunted = 0
        self.pending = self.spawn = self.hit = self.enemy = None
        self.receipts = []
        self.paid_ticks, self.receipt_ticks = [], []
        self.pickup_tick = None
        self.totals = Counter()
        self.last = row
        check(self.merchant and not row["enemy"] and row["gold"] == 3 and not row["loot"]
              and row["merchantHP"] == 16 and row["hp"] == 20, ("Invalid start", row))

    def add(self, r):
        tick = r["tick"]
        dt = tick - self.last["tick"]
        check(0 <= dt <= 30 and math.dist(r["pos"], self.last["pos"]) <= 1.5 + .6*dt,
              "Discontinuous observation")
        check(r["hp"] > 0 and r["merchant"] == self.merchant and r["merchantHP"] == 16,
              "Merchant absent, hurt or changed, or player died")
        if not self.receipts and math.dist(self.origin, r["pos"]) > 4:
            raise RuntimeError("Left the merchant before the first receipt")
        if r["enemy"]:
            if not self.enemy:
                check(self.spent == 1 and self.pending is not None and 12 < r["gap"] <= 18,
                      "Enderman did not emerge at range during the first appraisal")
                self.enemy, self.spawn = r["enemy"], tick
            check(r["enemy"] == self.enemy, "Different Enderman")
            if r["enemyHP"] is not None and r["enemyHP"] < 40 and self.hit is None:
                check(len(self.receipts) == 1 and self.spent == 1, "Attack outside hunt window")
                check(math.dist(self.origin, r["pos"]) >= 5 and r["gap"] <= 5,
                      "No verified approach to the Enderman")
                self.hit = tick
        loot = Counter(r["loot"])
        check(not self.totals - loot, "Lost rewards or unobserved consumption")
        delta = loot - self.totals
        if delta:
            if self.pending is None:
                check(self.hit is not None and self.spent == 1 and not self.hunted
                      and delta == {"ender_pearl": 1}, ("Unattributed reward", delta))
                self.hunted = 1
                self.pickup_tick = tick
            else:
                check(tick - self.pending >= 80 and len(delta) == 1
                      and ("ender_pearl" not in delta or 2 <= delta["ender_pearl"] <= 4),
                      ("Invalid appraisal", delta))
                self.receipts.append(dict(delta))
                self.receipt_ticks.append(tick)
                self.pending = None
            self.totals = loot
        used = 3 - r["gold"]
        if used != self.spent:
            check(used == self.spent + 1 <= 3 and self.pending is None and r["merchantGap"] <= 5,
                  "Unmatched payment")
            if used > 1:
                check(self.hit is not None and not r["enemy"] and self.hit < tick,
                      "Paid again before the hunt ended")
            self.spent, self.pending = used, tick
            self.paid_ticks.append(tick)
        self.last = r

    def score(self, kills, ground, require_pearl):
        check(kills == 1 and self.hit is not None and not self.last["enemy"], "Kill unverified")
        check(ground == 0, "Missed pearl pickup" if ground else "Unverified loot on ground")
        check(self.spent == 3 and len(self.receipts) == 3 and self.pending is None,
              "Missing sustained barter receipts")
        check(not require_pearl or self.hunted, "Hunt RNG miss, pickup not demonstrated")
        return dict(case="mixed", hunt="pickup" if self.hunted else "rng_miss",
                    huntedPearls=self.hunted, trades=self.receipts,
                    tradedPearls=self.totals["ender_pearl"] - self.hunted,
                    spawnTick=self.spawn, hitTick=self.hit, pickupTick=self.pickup_tick,
                    receiptToHitTicks=self.hit - self.receipt_ticks[0],
                    pickupToTradeTicks=None if self.pickup_tick is None else self.paid_ticks[1] - self.pickup_tick,
                    appraisalTicks=[b - a for a, b in zip(self.paid_ticks, self.receipt_ticks)],
                    merchant=self.merchant)


class Mixed(Barter):
    require_pearl = False

    def __init__(self, epoch, case, gold, proc, cancelled):
        check(case == "mixed" and gold == 3, "Wrong checkpoint")
        super().__init__(epoch, "trade", gold)
        self.proc, self.cancelled = proc, cancelled

    def guard(self, dimension=None):
        check(owns_control(self.proc, LAB), "Lost disposable client")
        return super().guard(dimension)

    def setup(self):
        self.command("gamerule minecraft:spawn_mobs false", OVER)
        super().setup()
        self.command("item replace entity @s hotbar.2 with blaze_powder 16", NETHER)
        self.command("execute if items entity @s hotbar.2 blaze_powder", NETHER, "Test passed. Count: 16")
        name = self.tag + "k"
        self.stats["kill"] = name
        self.command(f"scoreboard objectives add {name} minecraft.killed:minecraft.enderman", NETHER)
        self.command(f"scoreboard players set @s {name} 0", NETHER)
        # An insulated delay under the level floor. The final repeater
        # strongly powers the solid block directly below the dispenser.
        for cmd in ("fill -1 109 -15 9 110 -13 obsidian",
                    "fill 1 110 -14 8 110 -14 air",
                    f"setblock {DISPENSER} dispenser[facing=up]",
                    f"item replace block {DISPENSER} container.0 with enderman_spawn_egg",
                    "fill 1 110 -14 7 110 -14 repeater[facing=east,delay=4]"):
            self.command(cmd, NETHER)
        self.command(f"execute if items block {DISPENSER} container.0 enderman_spawn_egg",
                     NETHER, "Test passed. Count: 1")
        ticks(4)

    def snapshot(self):
        host = self.guard(NETHER)
        g = mq.call("game.get_state")
        check(host["gamemode"] == "survival" and not host["paused"] and not host["player"]["effects"]
              and not g["dead"] and not g["creative"] and g["dimension"] == NETHER, "Lost survival")
        inv = inventory(g)
        check(inv["blaze_powder"] == 16 and not inv["ender_eye"], "Unexpected eye crafting")
        pigs = [e for e in g["entities"] if e["type"] == "minecraft:piglin"]
        enemies = [e for e in g["entities"] if e["type"] == "minecraft:enderman"]
        check(len(pigs) == 1 and len(enemies) <= 1, "Unexpected participants")
        pig = pigs[0]
        e = enemies[0] if enemies else {}
        return dict(tick=host["ticks"], pos=g["position"], hp=g["health"], gold=inv["gold_ingot"],
                    merchant=pig["uuid"], merchantHP=pig["health"], merchantGap=pig["distance"],
                    enemy=e.get("uuid"), enemyHP=e.get("health"), gap=e.get("distance"),
                    loot={k: inv[k] for k in REWARDS if inv[k]})

    def fight(self, seconds):
        first = self.snapshot()
        evidence = Evidence(first)
        report("start", policy=POLICY, **first)
        self.command("setblock 8 110 -14 redstone_block", NETHER)
        cursors = {stream: mq.ctl(stream)["last"] for stream in ("events", "input-log")}
        start = time.monotonic()
        self.playing = True
        check(mq.call("agent.campaign_start", seconds=seconds, **POLICY)["active"], "Campaign refused")
        while time.monotonic() - start < seconds:
            check(not self.cancelled(), "Interrupted")
            status = mq.call("agent.campaign_status")
            row = self.snapshot()
            audit(cursors)
            check(status["active"] and not status["creativeSeen"] and not status["respawns"],
                  "Campaign lost")
            action = status.get("lastResult") or {}
            report("sample", phase=status["phase"], action=action.get("action"),
                   strategy=action.get("strategy"), **row)
            evidence.add(row)
            if len(evidence.receipts) == 3:
                break
            time.sleep(.08)
        audit(cursors)
        self.stop()
        report("handoff", spawn=evidence.spawn, hit=evidence.hit, payments=evidence.spent,
               rewards=evidence.receipts, huntedPearls=evidence.hunted)
        self.command(f"execute unless items block {DISPENSER} container.0 enderman_spawn_egg",
                     NETHER, "Test passed")
        self.command(f"execute if entity @e[type=piglin,tag={self.tag},nbt={{Health:16.0f}}]",
                     NETHER, "Test passed. Count: 1")
        self.command(f"execute if score @s {self.stats['kill']} matches 1", NETHER, "Test passed")
        self.command("execute unless items entity @s container.* gold_ingot", NETHER, "Test passed")
        for item, obj in self.objectives.items():
            self.command(f"execute if score @s {obj} matches {evidence.totals[item]}", NETHER, "Test passed")
        drops = f"@e[type=item,{BOX}]"
        count = count_result(self.command(f"execute if entity {drops}", NETHER))
        ground = count_result(self.command(
            f"execute if items entity {drops} contents ender_pearl", NETHER)) if count else count
        report("server", kills=1, merchantHP=16, pickups=evidence.totals, groundPearls=ground)
        self.metrics = evidence.score(1, ground, self.require_pearl)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--require-pearl", action="store_true")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    Mixed.require_pearl = args.require_pearl
    run_cases(args.version, ["mixed"], 3, 120, False, lambda: interrupted, Mixed)
