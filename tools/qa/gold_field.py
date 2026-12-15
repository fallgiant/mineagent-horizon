"""Isolated Nether gold preparation, never a completed pearl or eyes trial.

MQ_INSTANCE=mineagent-lab-5 python3 -B tools/qa/gold_field.py --epoch EPOCH
"""
import argparse
import math
import time

from barter_lab import audit, inventory
from field import check, ticks
from mq import call, ctl
from nether_field import NETHER, OVER, Trial, emit

CASES = {"adjacent": 1, "approach": 9, "boots": 0, "swap": 0}


class Gold(Trial):
    allowed_instances = ("mineagent-lab-5",)

    def __init__(self, epoch, case):
        super().__init__(epoch, blaze_only=False)
        self.case = case
        self.ore = CASES[case]
        self.output = "gold_ingot" if self.ore else "golden_boots"

    def items(self, slot, item, count=1):
        verb = "if" if count else "unless"
        self.command(f"execute {verb} items entity @s {slot} {item}", NETHER,
                     f"Test passed. Count: {count}" if count else "Test passed")

    def setup(self):
        self.command("gamemode spectator @s", OVER)
        self.transfer(OVER, NETHER, "0.5 112 0.5")
        x = max(0, self.ore - 1)
        for text in (
            "fill -12 111 -8 12 117 8 obsidian hollow",
            "fill -11 116 -7 11 116 7 shroomlight",
            "fill -11 111 -7 11 111 7 netherrack",
            "kill @e[type=item,x=-12,y=110,z=-8,dx=24,dy=7,dz=16]",
            f"setblock {x} 112 -2 crafting_table",
            "tp @s 0.5 112 0.5 -90 0", "gamemode survival @s", "clear @s",
            "effect clear @s", "effect give @s instant_health 1 10 true",
            "effect give @s saturation 1 20 true",
        ):
            self.command(text, NETHER)
        kit = {"hotbar.0": "blaze_powder", "hotbar.1": "cooked_beef 5",
               "hotbar.2": "iron_pickaxe", "armor.feet": "iron_boots"}
        if self.ore:
            kit.update({"hotbar.3": "gold_nugget 8", "armor.feet": "golden_boots"})
            self.command(f"setblock {self.ore} 112 0 nether_gold_ore", NETHER)
        else:
            kit["hotbar.3"] = "golden_boots" if self.case == "swap" else "gold_ingot 4"
        for slot, stack in kit.items():
            self.command(f"item replace entity @s {slot} with {stack}", NETHER)
        for i, (stat, item) in enumerate((("mined", "nether_gold_ore"),
                                          ("picked_up", "gold_nugget"),
                                          ("crafted", self.output))):
            name = self.tag + str(i)
            chat = self.command(f"scoreboard objectives add {name} minecraft.{stat}:minecraft.{item}", NETHER)
            check(chat and "Created" in chat[-1], chat)
            self.objectives[stat] = name
            self.command(f"scoreboard players set @s {name} 0", NETHER)
        ticks(22)
        state = self.guard(NETHER)
        p = state["player"]
        check(state["gamemode"] == "survival" and p["health"] == 20 and not p["effects"]
              and p["block_pos"] == [0, 112, 0], p)
        for slot, stack in kit.items():
            item, *amount = stack.split()
            self.items(slot, item, int(amount[0]) if amount else 1)
        for item in ("ender_pearl", "ender_eye"):
            self.items("container.*", item, 0)
        if self.ore:
            self.command(f"execute if block {self.ore} 112 0 nether_gold_ore", NETHER, "Test passed")
            self.items("container.*", self.output, 0)
        self.command(f"execute if block {x} 112 -2 crafting_table", NETHER, "Test passed")
        self.command("execute unless entity @e[type=item,x=-12,y=110,z=-8,dx=24,dy=7,dz=16]",
                     NETHER, "Test passed")
        emit("start", case=self.case, epoch=self.epoch, supplied=True, kit=kit, ore=self.ore)

    def fight(self, seconds):
        self.playing = True
        cursors = {key: ctl(key)["last"] for key in ("input-log", "events")}
        stage = dict(goal="eyes", count=1, freshWorld=True, allowBreak=True, allowPlace=True)
        previous = call("game.get_state")
        tick = self.guard(NETHER)["ticks"]
        began = time.monotonic()
        started = call("agent.campaign_start", stages=[stage], seconds=seconds)
        check(started.get("active"), started)
        last = None
        actions = set()
        pin = None
        peak = 0
        while True:
            state = self.guard(NETHER)
            game = call("game.get_state")
            campaign = call("agent.campaign_status")
            audit(cursors)
            elapsed = round(time.monotonic() - began, 3)
            inv = inventory(game)
            boots = next((i["item"] for i in game["inventory"] if i["slot"] == 36), None)
            dt = state["ticks"] - tick
            check(dt >= 0 and math.dist(previous["position"], game["position"]) <= 1.5 + .6*dt,
                  ("discontinuous movement", game["position"]))
            tick, previous = state["ticks"], game
            check(state["gamemode"] == "survival" and game["health"] == 20 and not game["dead"], game)
            x, y, z = game["block"]
            check(y == 112 and -11 <= x <= 11 and abs(z) <= 7, game["block"])
            r = campaign.get("lastResult") or {}
            action = r.get("action")
            actions.add(action)
            peak = max(peak, inv["gold_nugget"])
            if campaign["phase"] == "mining_gold":
                pin = game["block"]
                check(self.ore and pin == [self.ore-1, 112, 0], ("wrong mining stance", pin))
            mark = [campaign["phase"], action, game["block"], boots, inv["gold_ingot"], inv["gold_nugget"]]
            if mark != last:
                emit("step", seconds=elapsed, mark=mark, next=(r.get("next") or {}).get("kind"),
                     strategy=r.get("strategy"), reply=str(r.get("reply"))[:180])
                last = mark
            ready = inv["gold_ingot"] == 1 if self.ore else boots == "minecraft:golden_boots"
            if ready and not game["job"] and state["screen"] == "playing":
                break
            check(campaign["active"] and elapsed < seconds, ("no verified output", mark))
            time.sleep(.07)
        audit(cursors)
        self.stop()
        self.items("container.*", "blaze_powder")
        self.items("container.*", "ender_pearl", 0)
        self.items("armor.feet", "golden_boots")
        self.items("container.*", "gold_ingot", int(bool(self.ore)))
        if self.ore:
            check(pin and "baritone.mine" in actions and peak >= 10, (pin, peak, actions))
            check(self.ore == 1 or "baritone.goto" in actions, actions)
            self.command(f"execute if block {self.ore} 112 0 air", NETHER, "Test passed")
            self.items("container.*", "gold_nugget", peak - 9)
        else:
            self.items("container.*", "iron_boots")
        for stat, count in (("mined", int(bool(self.ore))), ("picked_up", peak-8 if self.ore else 0),
                            ("crafted", int(self.case != "swap"))):
            self.command(f"execute if score @s {self.objectives[stat]} matches {count}", NETHER, "Test passed")
        emit("verified", case=self.case, seconds=elapsed, peakNuggets=peak, pin=pin, cursors=cursors)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--epoch", required=True)
    parser.add_argument("--case", choices=(*CASES, "all"), default="all")
    parser.add_argument("--seconds", type=int, default=30, choices=range(10, 121), metavar="10..120")
    args = parser.parse_args()
    failed = []
    for case in CASES if args.case == "all" else [args.case]:
        trial = Gold(args.epoch, case)
        try:
            trial.run(args.seconds)
        except Exception as error:
            emit("failed", case=case, error=str(error)[:600])
            failed.append(case)
            trial.guard(OVER)
    emit("summary", failed=failed)
    return int(bool(failed))


if __name__ == "__main__":
    raise SystemExit(main())
