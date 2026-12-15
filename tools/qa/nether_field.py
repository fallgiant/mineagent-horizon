"""Destructive, isolated FleetLab Nether milestone. Never a full-run result.

MQ_INSTANCE=mineagent-lab-4 python3 -B tools/qa/nether_field.py --epoch CURRENT_EPOCH
The setup replaces a Nether room, inventory, and effects. Only the native
campaign acts between the opening summon and the end of the trial. Ordinary
zero-drop rolls count as unsuccessful trials. No gameplay commands or retries
during a fight. Teardown restores the peaceful Overworld lab.
"""
import argparse
import json
import re
import time
from uuid import uuid4

from field import check, counts, ticks, until
from mq import INSTANCE, call, ctl

OVER = "minecraft:overworld"
NETHER = "minecraft:the_nether"
DROPS = ("blaze_rod", "ender_pearl", "blaze_powder", "ender_eye")


def emit(event, **data):
    print(json.dumps(dict(event=event, **data)), flush=True)


def count_result(chat):
    """A failed condition means zero. A command error is unknown."""
    if chat[-1:] == ["Test failed"]:
        return 0
    match = chat and re.fullmatch(r"Test passed\. Count: ([1-9][0-9]*)", chat[-1])
    return int(match[1]) if match else None


def rod_failure(inventory_chat, inventory, item_ids, ground_chat, rod_chat):
    if count_result(inventory_chat) != 0 or inventory.get("blaze_rod", 0):
        return "inventory_unverified"
    ground = count_result(ground_chat)
    if ground and count_result(rod_chat):
        return "missed_pickup"
    if ground is None:
        return "ground_unverified"
    if ground or item_ids:
        return "unidentified_item_observed"
    return "no_drop_observed"


class Trial:
    allowed_instances = ("mineagent-lab-4",)

    def __init__(self, epoch, blaze_only, extra_blaze=False, open_field=False, cover=False):
        check(INSTANCE in self.allowed_instances, f"refusing {INSTANCE}")
        self.epoch = epoch
        self.blaze_only = blaze_only
        self.extra_blaze = extra_blaze
        self.open_field = open_field
        self.cover = cover
        check(not cover or not blaze_only, "cover requires an Enderman trial")
        self.objectives = {}
        self.stats = {}
        self.tag = "nqa" + uuid4().hex[:8]
        self.playing = False

    def guard(self, dimension=None):
        b = call("mineagent.bridge_status")
        check(b.get("instance") == INSTANCE and b.get("epoch") == self.epoch and b.get("inWorld"),
              "wrong bridge, stale epoch or offline")
        s = ctl("state")
        server = ctl("status")["server"]
        check(s["world"] == "FleetLab" and server["address"] == "local"
              and server["players"] == [server["name"]] == [b["player"]]
              and s["dimension"] == server["dimension"] and s["dimension"] in (OVER, NETHER)
              and (dimension is None or dimension == s["dimension"]), "wrong world, player or dimension")
        return s

    def command(self, text, dimension=None, expected=None):
        check(not self.playing, "no server commands during play")
        self.guard(dimension)
        reply = ctl("command", text)
        check(isinstance(reply, dict) and reply.get("ok"), (text, reply))
        if expected:
            check(reply.get("chat", [])[-1:] == [expected], (text, reply))
        return reply.get("chat", [])

    def transfer(self, start, end, pos):
        self.command(f"execute in {end} run tp @s {pos}", start)
        until("dimension transfer", lambda: ctl("state"), lambda s: s.get("dimension") == end, 20)
        ticks(8)
        self.guard(end)

    def setup(self):
        self.command("gamemode spectator @s", OVER)
        self.transfer(OVER, NETHER, "0.5 112 0.5")
        x, z = (23, 23) if self.open_field else (12, 8)
        for text in (
            f"fill {-x} 111 {-z} {x} 117 {z} obsidian hollow",
            f"fill {1-x} 116 {1-z} {x-1} 116 {z-1} shroomlight",
            f"kill @e[type=minecraft:item,x={-x},y=111,z={-z},dx={2*x},dy=6,dz={2*z}]",
            "tp @s 0.5 112 0.5 -90 0",
            "gamemode survival @s", "clear @s", "effect clear @s",
            "effect give @s instant_health 1 10 true", "effect give @s saturation 1 20 true",
            "item replace entity @s armor.head with iron_helmet",
            "item replace entity @s armor.chest with iron_chestplate",
            "item replace entity @s armor.legs with iron_leggings",
            "item replace entity @s armor.feet with iron_boots",
            "item replace entity @s weapon.offhand with shield",
            "item replace entity @s hotbar.0 with iron_sword",
            "item replace entity @s hotbar.1 with iron_axe",
            "item replace entity @s hotbar.2 with cooked_beef 12",
        ):
            self.command(text, NETHER)
        if self.cover:
            # Existing low overhangs, with a clear attack lane below each.
            roofs = [(-5, -7, -2, 7)]
            if self.open_field:
                roofs += [(-1, -12, 10, -9), (-1, 9, 10, 12)]
            for a, b, c, d in roofs:
                self.command(f"fill {a} 114 {b} {c} 114 {d} stone", NETHER)
                self.command(f"execute if block {a} 114 {b} stone", NETHER, "Test passed")
        ticks(22)
        s = self.guard(NETHER)
        check(s["gamemode"] == "survival" and s["player"]["block_pos"] == [0, 112, 0]
              and not s["player"]["effects"] and s["player"]["health"] == 20, s["player"])
        for item in DROPS:
            self.command(f"execute unless items entity @s container.* {item}", NETHER, "Test passed")
        for slot, item in (("armor.chest", "iron_chestplate"), ("hotbar.0", "iron_sword")):
            self.command(f"execute if items entity @s {slot} {item}", NETHER, "Test passed. Count: 1")
        for mob in (["blaze"] if self.blaze_only else ["blaze", "enderman"]):
            name = self.tag + mob[0]
            chat = self.command(f"scoreboard objectives add {name} minecraft.killed:minecraft.{mob}", NETHER)
            check(chat and "Created" in chat[-1], chat)
            self.objectives[mob] = name
        for stat in ("damage_taken", "jump"):
            name = self.tag + stat[0]
            chat = self.command(f"scoreboard objectives add {name} minecraft.custom:minecraft.{stat}", NETHER)
            check(chat and "Created" in chat[-1], chat)
            self.stats[stat] = name
            self.command(f"scoreboard players set @s {name} 0", NETHER)
        self.command("difficulty normal", NETHER)
        self.command("difficulty", NETHER, "The difficulty is Normal")
        emit("start", epoch=self.epoch, kit=counts(), blazeOnly=self.blaze_only, extraBlaze=self.extra_blaze,
             openField=self.open_field, cover=self.cover)
        self.spawn_mobs()

    def spawn_mobs(self):
        if not self.blaze_only:
            self.summon("enderman", -8, -5)
            self.summon("enderman", -8, 5)
            if self.open_field:
                self.summon("enderman", 4, -15)
                self.summon("enderman", 4, 15)
        if self.extra_blaze:
            self.summon("blaze", 10, -6)
        self.summon("blaze", 6)

    def summon(self, mob, x, z=0):
        chat = self.command(f'summon {mob} {x}.5 112 {z}.5 {{Tags:["{self.tag}"]}}', NETHER)
        check(chat and "Summoned" in chat[-1], chat)

    def audit_missing_rod(self, chat, item_ids):
        # Inspect the same volume cleared at setup, only after cancellation.
        # Client item entities do not identify their stacks.
        x, z = (23, 23) if self.open_field else (12, 8)
        items = f"@e[type=minecraft:item,x={-x},y=111,z={-z},dx={2*x},dy=6,dz={2*z}]"
        ground = self.command(f"execute if entity {items}", NETHER)
        rods = (self.command(f"execute if items entity {items} contents minecraft:blaze_rod", NETHER)
                if count_result(ground) else [])
        inventory = counts()
        reason = rod_failure(chat, inventory, item_ids, ground, rods)
        emit("rod_failure", reason=reason, inventoryChat=chat, inventory=inventory,
             observedItemIds=sorted(item_ids), groundChat=ground, groundRodChat=rods)
        raise RuntimeError(f"blaze rod not verified: {reason}")

    def fight(self, seconds):
        self.playing = True
        before = call("combat.get_entity_status").get("blazeDefense", {})
        low = 20
        under_cover = False
        start = time.monotonic()
        self.guard(NETHER)
        result = call("agent.campaign_start", stages=[dict(goal="eyes", count=1)], seconds=seconds)
        check(result.get("active"), result)
        previous = None
        last_log = -3
        missing_since = None
        item_ids = set()
        while time.monotonic() - start <= seconds + 2:
            self.guard(NETHER)
            s = call("game.get_state")
            low = min(low, s["health"])
            if self.cover and not under_cover:
                combat = call("combat.get_entity_status")
                if combat.get("movementState") == "low_cover":
                    x, y, z = s["position"]
                    under_cover = (112 <= y < 112.1 and (
                        (-5 <= x < -1 and -7 <= z < 8) or
                        (self.open_field and -1 <= x < 11 and (-12 <= z < -8 or 9 <= z < 13))))
                    emit("low_cover", pos=s["position"], inside=under_cover, target=combat["targetId"])
            state = call("agent.campaign_status")
            loot = {i["item"].split(":")[-1]: i["count"] for i in s["inventory"]
                    if i["item"].split(":")[-1] in DROPS}
            mobs = [e for e in s["entities"] if e["type"] in ("minecraft:blaze", "minecraft:enderman", "minecraft:item")]
            item_ids.update(e["id"] for e in mobs if e["type"] == "minecraft:item")
            mark = [state["phase"], s["health"], s["combat"], loot, len(mobs)]
            elapsed = round(time.monotonic() - start, 2)
            if previous != mark or elapsed >= last_log + 3:
                emit("tick", seconds=elapsed, mark=mark, pos=s["position"], mobs=mobs[:3],
                     last={k: v for k, v in (state.get("lastResult") or {}).items()
                           if k in ("phase", "next", "action", "strategy")})
                previous = mark
                last_log = elapsed
            if s["dead"]:
                break
            if self.blaze_only and loot.get("blaze_rod"):
                break
            if not state["active"]:
                break
            # No more mobs can spawn inside the lit room. A zero-drop roll
            # is still a failed trial, but no search can recover this run.
            needed = None
            if not loot and not any(e["type"] == "minecraft:blaze" for e in mobs):
                needed = "blaze_rod"
            elif (not self.blaze_only and not loot.get("ender_eye") and not loot.get("ender_pearl")
                  and not any(e["type"] == "minecraft:enderman" for e in mobs)):
                needed = "ender_pearl"
            if needed and not any(e["type"] == "minecraft:item" for e in mobs):
                if missing_since is None:
                    missing_since = elapsed
                elif elapsed - missing_since > 4:
                    emit("no_source_visible", missing=needed)
                    break
            else:
                missing_since = None
            time.sleep(.18)
        self.stop()
        after = call("combat.get_entity_status").get("blazeDefense", {})
        if not s["dead"]:
            for stat, name in self.stats.items():
                server = self.command(f"scoreboard players get @s {name}", NETHER)
                check(server and " has " in server[-1], server)
                emit(stat, server=server)
        emit("exposure", minimumHealth=low, finalHealth=s["health"], seconds=elapsed,
             combat={k: after[k] - before[k] for k in before}, loot=loot)
        check(not s["dead"], "death")
        for mob, objective in self.objectives.items():
            chat = self.command(f"execute if score @s {objective} matches 1..", NETHER)
            emit("kill_check", mob=mob, chat=chat)
            check(chat[-1:] == ["Test passed"], ("kill not confirmed", mob, chat))
        check(self.blaze_only or (state["complete"] and not state["active"]), state["phase"])
        expected = "blaze_rod" if self.blaze_only else "ender_eye"
        chat = self.command(f"execute if items entity @s container.* {expected}", NETHER)
        if self.blaze_only and count_result(chat) != 1:
            self.audit_missing_rod(chat, item_ids)
        check(count_result(chat) == 1, ("server inventory", expected, chat))
        check(not self.cover or under_cover, "no confirmed sheltered combat")
        emit("verified", item=expected, inventory=counts(), seconds=elapsed, inventoryChat=chat)

    def stop(self):
        self.guard()
        if call("agent.campaign_status")["active"]:
            call("agent.campaign_cancel")
        ticks()
        check(not call("agent.campaign_status")["active"], "campaign still active")
        self.playing = False

    def cleanup(self):
        self.stop()
        if call("game.get_state")["dead"]:
            self.guard()
            ctl("respawn")
            until("respawn", lambda: ctl("state"), lambda s: s["screen"] == "playing")
        if self.guard()["screen"] != "playing":
            ctl("close")
        self.command("difficulty peaceful")
        for name in (*self.stats.values(), *self.objectives.values()):
            self.command(f"scoreboard objectives remove {name}")
        self.command("gamemode spectator @s")
        if self.guard()["dimension"] == NETHER:
            self.transfer(NETHER, OVER, "-30.5 124 0.5")
        else:
            self.command("tp @s -30.5 124 0.5", OVER)
        self.command("clear @s", OVER)
        self.command("effect clear @s", OVER)
        self.command("gamemode survival @s", OVER)
        self.command("effect give @s instant_health 1 10 true", OVER)
        self.command("effect give @s saturation 1 20 true", OVER)
        ticks(22)
        s = self.guard(OVER)
        check(s["gamemode"] == "survival" and s["player"]["block_pos"] == [-31, 124, 0], s["player"])
        emit("restored", dimension=OVER)

    def run(self, seconds):
        s = self.guard(OVER)
        game = call("game.get_state")
        check(s["screen"] == "playing" and s["gamemode"] == "survival" and not s["busy"]
              and not game["job"] and game["combat"] == "idle" and not call("agent.campaign_status")["active"],
              "expected idle solo Overworld lab")
        self.command("difficulty", OVER, "The difficulty is Peaceful")
        self.command("execute if block -31 123 0 smooth_stone", OVER, "Test passed")
        try:
            self.setup()
            self.fight(seconds)
        finally:
            self.cleanup()


class CoverDuel(Trial):
    """Direct combat regression independent of rod and pearl rolls. No eye credit."""
    def __init__(self, epoch):
        super().__init__(epoch, False, cover=True)
        self.ordered = False

    def spawn_mobs(self):
        # Start outside the overhang, facing an unmodified Enderman in
        # melee range. It is free to walk, teleport or attack.
        self.command("tp @s -5.5 112 0.5 90 0", NETHER)
        self.summon("enderman", -7)

    def stop(self):
        if self.ordered:
            self.guard()
            call("combat.stop")
            self.ordered = False
        super().stop()

    def fight(self, seconds):
        self.playing = True
        self.guard(NETHER)
        state = call("game.get_state")
        check(state["position"][0] < -5, "must start outside the overhang")
        targets = [e for e in state["entities"] if e["type"] == "minecraft:enderman"
                   and not e["player"] and e["distance"] <= 9]
        check(len(targets) == 1, targets)
        target = targets[0]
        prior = call("combat.get_entity_status")["attacks"]
        self.guard(NETHER)
        self.ordered = True
        start = call("combat.start_entity", uuid=target["uuid"], mode="legit", seconds=seconds)
        check(start.get("active"), start)
        deadline = time.monotonic() + seconds
        inside = False
        last = None
        while time.monotonic() < deadline:
            self.guard(NETHER)
            s = call("game.get_state")
            combat = call("combat.get_entity_status")
            x, y, z = s["position"]
            active = combat.get("active")
            mark = (combat.get("movementState"), s["health"], combat["attacks"] - prior)
            if mark != last:
                emit("duel", pos=s["position"], movement=mark[0], hp=mark[1], attacks=mark[2])
                last = mark
            if (active and combat.get("targetId") == target["id"] and mark[0] == "low_cover"
                    and 112 <= y < 112.1 and -4.7 <= x < -1.3 and -6.7 <= z < 7.7):
                inside = True
            check(not s["dead"], "death")
            if not active:
                break
            time.sleep(.05)
        self.stop()
        self.command(f"execute if score @s {self.objectives['enderman']} matches 1", NETHER, "Test passed")
        check(inside, "no confirmed sheltered combat")
        emit("cover_duel_verified", health=s["health"], target=target["id"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--epoch", required=True)
    parser.add_argument("--blaze-only", action="store_true")
    parser.add_argument("--extra-blaze", action="store_true", help="start under pressure from a second blaze")
    parser.add_argument("--open-field", action="store_true", help="47×47 room with two additional Endermen")
    parser.add_argument("--cover", action="store_true", help="also require fighting under a two-block overhang")
    parser.add_argument("--cover-duel", action="store_true", help="separate single-Enderman shelter test without an eye goal")
    parser.add_argument("--seconds", type=int, default=50, choices=range(10, 181), metavar="10..180")
    args = parser.parse_args()
    if args.cover_duel:
        if args.blaze_only or args.extra_blaze or args.open_field or args.cover:
            parser.error("--cover-duel is a standalone scenario")
        CoverDuel(args.epoch).run(args.seconds)
    else:
        Trial(args.epoch, args.blaze_only, args.extra_blaze, args.open_field, args.cover).run(args.seconds)
