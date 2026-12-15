"""Destructive supplied FleetLab milestones only. Never run against audited saves.

MQ_INSTANCE=mineagent-lab-4 python3 -B tools/qa/barter_lab.py --epoch EPOCH --case both --trials 3
Prints JSON Lines. Exit 0 requires verified trades in every trial. A verified
non-pearl roll passes the trade test only. --require-eye also requires a
completed eyes campaign at least once per selected case.
"""
import argparse
from collections import Counter
import math
import time

from field import check, ticks
from mq import call, ctl
from nether_field import NETHER, OVER, Trial, emit

# Java 26.3 gameplay/piglin_bartering, after enchant_randomly transforms book.
REWARDS = """
enchanted_book iron_boots potion splash_potion iron_nugget ender_pearl
dried_ghast string quartz obsidian crying_obsidian fire_charge leather
soul_sand nether_brick spectral_arrow gravel blackstone
""".split()
KIT = {
    "armor.head": "iron_helmet", "armor.chest": "iron_chestplate",
    "armor.legs": "iron_leggings", "armor.feet": "golden_boots",
    "weapon.offhand": "shield", "hotbar.0": "iron_sword",
    "hotbar.1": "cooked_beef 12", "hotbar.2": "blaze_powder",
}


def inventory(game):
    items = Counter()
    for stack in game["inventory"]:
        items[stack["item"].removeprefix("minecraft:")] += stack["count"]
    return items


def audit(cursors):
    for stream, cursor in cursors.items():
        batch = ctl(stream, "--since", cursor)
        for event in batch["events"]:
            cursor += 1
            check(event["seq"] == cursor, (stream, "sequence gap"))
            if stream == "input-log":
                check(event["origin"] == "game" and event["kind"] != "command",
                      ("unexpected input", event["seq"]))
            else:
                check(event["event"] not in ("user-input", "world", "dimension", "teleport"),
                      ("unexpected world event", event))
        check(cursor == batch["last"], (stream, "missing records"))
        cursors[stream] = cursor


def outcome(spent, receipts, complete, dead, routed):
    if dead:
        return "death"
    if not routed:
        return "route_failed"
    if not spent:
        return "no_interaction"
    if len(receipts) != spent:
        return "missing_receipt"
    if not any("ender_pearl" in drop for drop in receipts):
        return "rng_miss"
    return "eye" if complete else "craft_failed"


class Barter(Trial):
    allowed_instances = ("mineagent-lab-4", "mineagent-lab-5")

    def __init__(self, epoch, case, gold):
        super().__init__(epoch, blaze_only=False)
        self.bastion = case == "bastion"
        self.gold = gold
        self.x = -6 if self.bastion else 0
        self.merchant = 6 if self.bastion else 3

    def setup(self):
        self.command("gamemode spectator @s", OVER)
        self.transfer(OVER, NETHER, "0.5 112 0.5")
        commands = [
            "fill -12 111 -24 12 117 8 obsidian hollow",
            "fill -11 116 -23 11 116 7 shroomlight",
            "fill -11 111 -23 11 111 7 polished_blackstone_bricks",
        ]
        if self.bastion:
            # Direct line crosses lava. Glass contains two real brutes on the
            # negative-Z flank. The open positive-Z lane stays level and dry.
            commands += [
                "fill -9 113 7 9 114 7 smooth_quartz",
                "fill -2 110 -2 1 110 2 obsidian",
                "fill -2 111 -2 1 111 2 lava",
                "fill -4 112 -21 3 115 -19 glass hollow",
                "fill -3 112 -20 2 112 -20 polished_blackstone_bricks",
            ]
        commands += [
            "kill @e[type=item,x=-12,y=110,z=-24,dx=24,dy=7,dz=32]",
            f"tp @s {self.x + .5} 112 0.5 -90 0", "gamemode survival @s",
            "clear @s", "effect clear @s", "effect give @s instant_health 1 10 true",
            "effect give @s saturation 1 20 true",
        ]
        kit = dict(KIT, **{"hotbar.3": f"gold_ingot {self.gold}"})
        for text in commands:
            self.command(text, NETHER)
        for slot, stack in kit.items():
            self.command(f"item replace entity @s {slot} with {stack}", NETHER)
        for index, item in enumerate(REWARDS):
            name = f"{self.tag}{index}"
            chat = self.command(f"scoreboard objectives add {name} minecraft.picked_up:minecraft.{item}", NETHER)
            check(chat and "Created" in chat[-1], chat)
            self.objectives[item] = name
            self.command(f"scoreboard players set @s {name} 0", NETHER)
        ticks(22)
        state = self.guard(NETHER)
        p = state["player"]
        check(state["gamemode"] == "survival" and p["health"] == 20 and not p["effects"]
              and p["block_pos"] == [self.x, 112, 0], p)
        for item in ("ender_pearl", "ender_eye"):
            self.command(f"execute unless items entity @s container.* {item}", NETHER, "Test passed")
        for slot, stack in kit.items():
            item, *amount = stack.split()
            self.command(f"execute if items entity @s {slot} {item}", NETHER,
                         f"Test passed. Count: {amount[0] if amount else 1}")
        self.command("difficulty normal", NETHER)
        self.command("difficulty", NETHER, "The difficulty is Normal")
        if self.bastion:
            for pos, block in (("0 111 0", "lava"), ("0 111 4", "polished_blackstone_bricks"),
                               ("0 112 4", "air"), ("0 113 4", "air")):
                self.command(f"execute if block {pos} {block}", NETHER, "Test passed")
            for x in (-2, 1):
                self.spawn("piglin_brute", x, 113, -20)
        self.spawn("piglin", self.merchant, 112, 0)
        # Keep the trader on its pad without disabling admiration or loot AI.
        target = f"@e[type=piglin,tag={self.tag},limit=1]"
        self.command(f"attribute {target} movement_speed base set 0", NETHER)
        self.command(f"execute unless entity @e[type=enderman,x=-12,y=110,z=-24,dx=24,dy=7,dz=32]",
                     NETHER, "Test passed")
        self.command(f"execute unless entity @e[type=item,x=-12,y=110,z=-24,dx=24,dy=7,dz=32]",
                     NETHER, "Test passed")
        ticks()

    def spawn(self, kind, x, y, z):
        chat = self.command(f'summon {kind} {x+.5} {y} {z+.5} {{Tags:["{self.tag}"],IsBaby:0b}}', NETHER)
        check(chat and "Summoned" in chat[-1], chat)

    def fight(self, seconds):
        self.playing = True
        cursors = {key: ctl(key)["last"] for key in ("input-log", "events")}
        start = time.monotonic()
        previous = call("game.get_state")
        initial = inventory(previous)
        check(initial["gold_ingot"] == self.gold and initial["blaze_powder"] == 1
              and not initial["ender_eye"] and not any(initial[k] for k in REWARDS), initial)
        entities = Counter(e["type"] for e in previous["entities"])
        check(entities["minecraft:piglin"] >= 1 and
              (not self.bastion or entities["minecraft:piglin_brute"] >= 2), entities)
        trader = next(e["uuid"] for e in previous["entities"]
                      if e["type"] == "minecraft:piglin" and
                      math.dist(e["pos"], [self.merchant + .5, 112, .5]) < 1)
        tick = self.guard(NETHER)["ticks"]
        emit("start", kit=initial, epoch=self.epoch, cursors=cursors, pos=previous["position"])
        result = call("agent.campaign_start", stages=[dict(goal="eyes", count=1)], seconds=seconds)
        check(result.get("active"), result)
        spent = 0
        receipts = []
        routed = not self.bastion
        pending = None
        last = None
        last_time = -2
        totals = Counter()
        while True:
            state = self.guard(NETHER)
            check(state["gamemode"] == "survival", "left survival")
            campaign = call("agent.campaign_status")
            game = call("game.get_state")
            audit(cursors)
            elapsed = round(time.monotonic() - start, 3)
            dt = state["ticks"] - tick
            pos = game["position"]
            check(dt >= 0 and math.dist(pos, previous["position"]) <= 1.5 + .6 * dt,
                  ("discontinuous movement", previous["position"], pos, dt))
            tick, previous = state["ticks"], game
            x, y, z = game["block"]
            if self.bastion and -2 <= x <= 1:
                check(z >= 3 and y >= 112, ("unsafe crossing", pos))
                routed = True
            inv = inventory(game)
            mobs = [e for e in game["entities"] if e["type"] in
                    ("minecraft:item", "minecraft:piglin", "minecraft:piglin_brute")]
            action = campaign.get("lastResult") or {}
            mark = (campaign["phase"], campaign["steps"], inv, game["block"], game["health"],
                    [e["id"] for e in mobs])
            if last != mark or elapsed - last_time >= 2 or not campaign["active"]:
                emit("sample", seconds=elapsed, tick=tick, pos=pos, health=game["health"],
                     inventory=inv, entities=mobs, phase=campaign["phase"], steps=campaign["steps"],
                     last={k: action[k] for k in ("phase", "action", "strategy", "next") if k in action})
                last, last_time = mark, elapsed
            if game["dead"]:
                break
            # Only count a new inventory reward after an offer. One roll per
            # ingot. A crafted eye may replace a pearl between observations.
            received = Counter({k: inv[k] for k in REWARDS})
            received["ender_pearl"] += inv["ender_eye"]
            delta = received - totals
            if delta:
                check(pending is not None and len(delta) == 1 and tick - pending >= 80,
                      ("unmatched reward", delta, pending, elapsed))
                receipts.append(delta)
                emit("receipt", seconds=elapsed, delayTicks=tick-pending, loot=delta)
                pending = None
                totals = received
            used = self.gold - inv["gold_ingot"]
            if used != spent:
                check(used == spent + 1, ("unexpected gold delta", spent, used))
                check(any(e["uuid"] == trader and e["distance"] <= 5 for e in mobs),
                      ("gold spent away from trader", mobs))
                spent = used
                pending = tick
                emit("offer", seconds=elapsed, spent=spent)
            if not campaign["active"] or elapsed >= seconds + 2:
                break
            if spent == self.gold and pending is None and not totals["ender_pearl"]:
                break
            time.sleep(.1)
        # stop() issues a control-socket wait during teardown. Audit through the final observation.
        audit(cursors)
        self.stop()
        complete = campaign["complete"] and not campaign["active"] and inv["ender_eye"] == 1
        if not game["dead"]:
            for item, name in self.objectives.items():
                self.command(f"execute if score @s {name} matches {totals[item]}", NETHER, "Test passed")
            for item in ("gold_ingot", "ender_pearl", "ender_eye", "blaze_powder"):
                n = inv[item]
                test = "if" if n else "unless"
                self.command(f"execute {test} items entity @s container.* {item}", NETHER,
                             f"Test passed. Count: {n}" if n else "Test passed")
            check(inv["blaze_powder"] + inv["ender_eye"] == 1, inv)
        self.result = outcome(spent, receipts, complete, game["dead"], routed)
        emit("result", outcome=self.result, seconds=elapsed, spent=spent, receipts=receipts,
             total=+totals, routed=routed, completed=complete, cursors=cursors)

    def cleanup(self):
        try:
            self.stop()
            if self.guard()["dimension"] == NETHER and not call("game.get_state")["dead"]:
                self.command(f"kill @e[tag={self.tag}]", NETHER)
        finally:
            super().cleanup()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--epoch", required=True)
    parser.add_argument("--case", choices=("trade", "bastion", "both"), default="trade")
    parser.add_argument("--trials", type=int, default=1, choices=range(1, 51), metavar="1..50")
    parser.add_argument("--gold", type=int, default=4, choices=range(1, 65), metavar="1..64")
    parser.add_argument("--seconds", type=int, default=75, choices=range(15, 601), metavar="15..600")
    parser.add_argument("--require-eye", action="store_true")
    args = parser.parse_args()
    passed = True
    for case in (("trade", "bastion") if args.case == "both" else (args.case,)):
        results = Counter()
        for index in range(args.trials):
            emit("trial", case=case, trial=index+1, supplied=True, gold=args.gold)
            trial = Barter(args.epoch, case, args.gold)
            try:
                trial.run(args.seconds)
            except Exception as error:
                emit("aborted", case=case, trial=index+1, error=str(error))
                raise
            results[trial.result] += 1
        emit("summary", case=case, outcomes=results, trials=args.trials)
        passed &= results["rng_miss"] + results["eye"] == args.trials
        passed &= not args.require_eye or results["eye"] > 0
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
