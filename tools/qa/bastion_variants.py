"""Destructive supplied fixtures for the disposable solo FleetLab on lab 4.

MQ_INSTANCE=mineagent-lab-4 python3 -B tools/qa/bastion_variants.py --epoch EPOCH --gold 4
All selected trials must cross safely and verify every offer with a vanilla
pickup. --require-eye also requires a completed eye in at least one trial.
No world-generation claims. Kit includes one blaze powder and golden boots.

Live lab 4, four offers each, separate trials across builds (not a streak):
- stable f0cf92fcab89: 4 pickups, 2 pearls, one eye in 34.078 s
- reverse housing 90ec942a42b8: 4 pickups in 39.748 s, no pearls
- raised bridge 0a60697dbdcb: crossed first, 4 pickups in 34.104 s, no pearls
Earlier misses included a moving merchant, an early trade before crossing,
and a blocked throw near the bridge buttress. RNG misses are not eye wins.
"""
import argparse
import math
import time
from collections import Counter

from barter_lab import Barter, KIT, REWARDS, audit, inventory, outcome
from field import check, ticks
from mq import INSTANCE, call, ctl
from nether_field import NETHER, OVER, emit

CASES = ("housing", "bridge", "stable")
BRICKS = "polished_blackstone_bricks"


class BastionVariant(Barter):
    allowed_instances = ("mineagent-lab-4",)
    eye_target = 1
    observe_pack = None

    def kit(self):
        kit = dict(KIT, **{"hotbar.3": f"gold_ingot {min(self.gold, 64)}"})
        if self.gold > 64:
            kit["hotbar.4"] = f"gold_ingot {self.gold - 64}"
        if self.eye_target != 1:
            kit["hotbar.2"] = f"blaze_powder {self.eye_target}"
        return kit

    def __init__(self, epoch, case, gold):
        super().__init__(epoch, "bastion", gold)
        self.case = case
        self.sign = -1 if case == "housing" else 1
        self.height = int(case == "bridge")
        self.pad = (6, 112 + self.height, 4 * self.sign)
        self.result = "incomplete"

    def terrain(self):
        # Positive signed Z is always the safe side. Lava extends all the
        # way to the far outer wall. Never let a shortcut through the back
        # of the room satisfy the crossing check.
        d = self.sign
        commands = [
            f"fill -12 110 {-24*d} 12 119 {9*d} obsidian hollow",
            f"fill -11 118 {-23*d} 11 118 {8*d} shroomlight",
            f"fill -11 111 {-23*d} 11 111 {8*d} {BRICKS}",
            f"fill -2 111 {-23*d} 0 111 {d} lava",
            f"fill -5 112 {-21*d} 4 116 {-18*d} blackstone hollow",
            f"fill -4 113 {-18*d} 3 114 {-18*d} glass",
            f"fill -10 112 {-9*d} -10 116 {6*d} chiseled_polished_blackstone",
            f"fill 9 112 {-6*d} 9 116 {8*d} cracked_polished_blackstone_bricks",
            f"fill 3 112 {-d} 8 116 {-d} blackstone",
            f"fill 2 112 {8*d} 8 115 {8*d} {BRICKS}",
            f"fill -7 112 {8*d} -4 114 {8*d} gilded_blackstone",
        ]
        if self.case == "housing":
            commands += [
                "fill -9 111 2 -4 111 5 soul_sand",
                "fill -9 112 2 -4 112 5 nether_wart[age=3]",
                "fill 3 112 -7 3 115 -6 basalt",
                "fill 2 116 -7 8 116 -5 polished_basalt",
            ]
        elif self.case == "bridge":
            commands += [
                f"fill -4 112 2 8 112 7 {BRICKS}",
                "fill -4 112 7 8 112 7 cracked_polished_blackstone_bricks",
                "fill -8 113 7 -5 115 7 smooth_quartz",
                "fill -6 114 7 -5 114 7 blackstone",
                "fill 4 113 7 7 114 7 smooth_quartz",
            ]
        else:
            commands += [
                "fill -10 112 -23 -5 116 -17 blackstone hollow",
                "fill -9 112 -22 -6 112 -18 soul_sand",
                "fill -8 112 -7 -4 112 -4 blackstone_wall hollow",
                "fill 2 112 6 3 115 7 basalt",
                "fill -4 112 7 1 113 7 polished_blackstone",
            ]
        return commands

    def setup(self):
        self.command("gamemode spectator @s", OVER)
        self.transfer(OVER, NETHER, "0.5 112 0.5")
        d = self.sign
        # Both orientations share these coordinates. Remove old drops even
        # from the sealed pen behind the opposite flank of the current room.
        region = "x=-12,y=110,z=-24,dx=24,dy=9,dz=48"
        for command in self.terrain() + [
            f"kill @e[type=item,{region}]",
            "tp @s -5.5 112 0.5 -90 0", "gamemode survival @s", "clear @s",
            "effect clear @s", "effect give @s instant_health 1 10 true",
            "effect give @s saturation 1 20 true",
        ]:
            self.command(command, NETHER)
        kit = self.kit()
        for slot, stack in kit.items():
            self.command(f"item replace entity @s {slot} with {stack}", NETHER)
        for index, item in enumerate(REWARDS):
            name = f"{self.tag}{index}"
            chat = self.command(f"scoreboard objectives add {name} minecraft.picked_up:minecraft.{item}", NETHER)
            check(chat and "Created" in chat[-1], chat)
            self.objectives[item] = name
        ticks(22)
        state = self.guard(NETHER)
        p = state["player"]
        check(state["gamemode"] == "survival" and p["health"] == 20 and not p["effects"]
              and p["block_pos"] == [-6, 112, 0], p)
        for slot, stack in kit.items():
            item, *amount = stack.split()
            self.command(f"execute if items entity @s {slot} {item}", NETHER,
                         f"Test passed. Count: {amount[0] if amount else 1}")
        for item in ("ender_pearl", "ender_eye"):
            self.command(f"execute unless items entity @s container.* {item}", NETHER, "Test passed")
        for xyz, block in [("-1 111 0", "lava"), (f"-1 {111+self.height} {4*d}", BRICKS),
                           (f"6 {112+self.height} {4*d}", "air")]:
            self.command(f"execute if block {xyz} {block}", NETHER, "Test passed")
        self.command("difficulty normal", NETHER)
        self.command("difficulty", NETHER, "The difficulty is Normal")
        for kind in ("item", "enderman", "piglin"):
            self.command(f"execute unless entity @e[type={kind},{region}]", NETHER, "Test passed")
        for x in (-3, 2):
            self.spawn("piglin_brute", x, 113, -19*d)
        if self.case == "stable":
            self.spawn("hoglin", -8, 113, -19)
        # No NoAI, speed changes, summoned drops or loot table overrides.
        self.spawn("piglin", *self.pad)
        ticks(3)

    record = staticmethod(emit)

    def fight(self, seconds):
        self.playing = True
        cursors = {key: ctl(key)["last"] for key in ("input-log", "events")}
        previous = call("game.get_state")
        if self.observe_pack:
            self.observe_pack(previous)
        initial = inventory(previous)
        check(initial["gold_ingot"] == self.gold and initial["blaze_powder"] == self.eye_target
              and not initial["ender_eye"] and not any(initial[k] for k in REWARDS), initial)
        mobs = previous["entities"]
        check(sum(e["type"] == "minecraft:piglin_brute" for e in mobs) >= 2, "brutes missing")
        if self.case == "stable":
            check(any(e["type"] == "minecraft:hoglin" for e in mobs), "hoglin missing")
        at = [self.pad[0]+.5, self.pad[1], self.pad[2]+.5]
        traders = [e for e in mobs if e["type"] == "minecraft:piglin" and math.dist(e["pos"], at) < 2]
        check(len(traders) == 1, traders)
        trader = traders[0]["uuid"]
        tick = self.guard(NETHER)["ticks"]
        self.record("start", case=self.case, epoch=self.epoch, kit=initial, pos=previous["position"], merchant=traders[0])
        start = time.monotonic()
        result = call("agent.campaign_start", stages=[dict(goal="eyes", count=self.eye_target)], seconds=seconds)
        check(result.get("active"), result)
        spent = 0
        last_offer = 0
        receipts = []
        pending = last = None
        last_time = -2
        totals = Counter()
        crossing = []
        arrived = False
        crossed_first = True
        while True:
            state = self.guard(NETHER)
            check(state["gamemode"] == "survival", "left survival")
            campaign = call("agent.campaign_status")
            game = call("game.get_state")
            if self.observe_pack:
                self.observe_pack(game)
            audit(cursors)
            elapsed = round(time.monotonic() - start, 3)
            dt = state["ticks"] - tick
            pos = game["position"]
            check(dt >= 0 and math.dist(pos, previous["position"]) <= 1.5 + .6 * dt,
                  ("discontinuous movement", previous["position"], pos, dt))
            tick, previous = state["ticks"], game
            x, y, z = game["block"]
            if -2 <= x <= 0:
                check(z*self.sign >= 2 and y >= 112+self.height, ("unsafe crossing", pos))
                if not crossing or crossing[-1] != game["block"]:
                    crossing.append(game["block"])
            if crossing and x >= 1 and y == 112+self.height:
                arrived = True
            inv = inventory(game)
            actor = next((e for e in game["entities"] if e["uuid"] == trader), None)
            action = campaign.get("lastResult") or {}
            drops = [(e["name"], e["pos"]) for e in game["entities"] if e["type"] == "minecraft:item"]
            mark = (campaign["phase"], inv, game["block"], game["health"], drops)
            if last != mark or elapsed - last_time >= 2 or not campaign["active"]:
                self.record("sample", seconds=elapsed, tick=tick, pos=pos, health=game["health"], drops=drops,
                     freeSlots=36-len({i["slot"] for i in game["inventory"] if 0 <= i["slot"] < 36}),
                     inventory=inv, merchant=actor and actor["pos"], phase=campaign["phase"],
                     last={k: action[k] for k in ("phase", "action", "strategy") if k in action})
                last, last_time = mark, elapsed
            if game["dead"]:
                break
            # The crafting grid and cursor can temporarily hide ingredients.
            # Score only stable inventory snapshots through the final craft.
            if self.eye_target > 1 and elapsed - last_offer > 120:
                self.record("stalled", spent=spent, pearls=totals["ender_pearl"], seconds=elapsed)
                break
            if self.eye_target > 1 and (state["screen"] != "playing" or game.get("screen") not in (None, "playing")):
                if elapsed >= seconds:
                    break
                time.sleep(.1)
                continue
            received = Counter({k: inv[k] for k in REWARDS})
            received["ender_pearl"] += inv["ender_eye"]
            delta = received - totals
            if delta:
                check(pending is not None and len(delta) == 1 and tick-pending >= 80,
                      ("unmatched reward", delta, pending, elapsed))
                receipts.append(delta)
                self.record("receipt", seconds=elapsed, delayTicks=tick-pending, loot=delta)
                pending = None
                totals = received
            used = self.gold - inv["gold_ingot"]
            if used != spent:
                check(used == spent + 1 and pending is None, ("invalid offer", spent, used, pos))
                # An unrestrained merchant can cross to meet us. Audit the
                # trade, but never count it as the bot's route completion.
                crossed_first &= arrived
                check(actor and actor["distance"] <= 5, ("away from merchant", actor))
                spent, pending = used, tick
                last_offer = elapsed
                self.record("offer", seconds=elapsed, spent=spent)
            if pending is not None and tick - pending > 215:
                break
            if not campaign["active"] or elapsed >= seconds + 2:
                break
            if spent == self.gold and pending is None and totals["ender_pearl"] < self.eye_target:
                break
            # The selection may be held for just two ticks before payment.
            time.sleep(.01 if self.observe_pack and not spent else .1)
        audit(cursors)
        self.stop()
        complete = campaign["complete"] and not campaign["active"] and inv["ender_eye"] == self.eye_target
        if not game["dead"]:
            for item, name in self.objectives.items():
                test, n = ("if", totals[item]) if totals[item] else ("unless", "1..")
                self.command(f"execute {test} score @s {name} matches {n}", NETHER, "Test passed")
            for item in ("gold_ingot", "ender_pearl", "ender_eye", "blaze_powder"):
                test = "if" if inv[item] else "unless"
                self.command(f"execute {test} items entity @s container.* {item}", NETHER,
                             f"Test passed. Count: {inv[item]}" if inv[item] else "Test passed")
            check(inv["blaze_powder"] + inv["ender_eye"] == self.eye_target, inv)
        self.result = outcome(spent, receipts, complete, game["dead"], arrived and crossed_first)
        if self.result == "craft_failed" and totals["ender_pearl"] < self.eye_target:
            self.result = "rng_miss"
        if self.result == "rng_miss" and spent != self.gold:
            self.result = "unfinished"
        self.record("result", case=self.case, outcome=self.result, seconds=elapsed, spent=spent,
             receipts=receipts, crossing=crossing, crossedFirst=crossed_first, completed=complete, cursors=cursors)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--epoch", required=True)
    parser.add_argument("--case", choices=(*CASES, "all"), default="all")
    parser.add_argument("--gold", type=int, default=4, choices=range(1, 33), metavar="1..32")
    parser.add_argument("--seconds", type=int, default=90, choices=range(15, 601), metavar="15..600")
    parser.add_argument("--require-eye", action="store_true")
    args = parser.parse_args()
    check(INSTANCE == "mineagent-lab-4", INSTANCE)
    results = Counter()
    for case in CASES if args.case == "all" else [args.case]:
        trial = BastionVariant(args.epoch, case, args.gold)
        trial.run(args.seconds)
        results[trial.result] += 1
    emit("summary", outcomes=results)
    return int(results["eye"] + results["rng_miss"] != sum(results.values())
               or args.require_eye and not results["eye"])


if __name__ == "__main__":
    raise SystemExit(main())
