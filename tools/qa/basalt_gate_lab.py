"""Supplied replay of an active Nether gate on a basalt raft in a lava sea.

python3 -B tools/qa/isolated_lane.py --mib 2030 --seconds 450 -- \
  python3 -B -u tools/qa/basalt_gate_lab.py VERSION

The 15-cube is translated horizontally. Surrounding lava is extended to
isolate it. Starts centered in the aperture with no portal cooldown and
reconstructed inventory (pick wear retained, other wear and yaw unknown).
Only the native campaign moves. The checkpoint proves local egress, not a
mainland crossing. Require the verdict after clean shutdown.
"""
import argparse
import math
import os
import signal
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-4"

from bastion_checkpoint_lab import Arrival, report, run_cases
from field import check, ticks
import mq
from nether_arrival_lab import POLICY, audit
from nether_field import NETHER, OVER

# All X intervals at Y31, including isolated lava holes between the toes.
SHELF = {
    -5: [(-3, -1)], -4: [(-5, -4), (-2, 0)], -3: [(-5, -2), (1, 1)],
    -2: [(-5, 1)], -1: [(-5, 1)], 0: [(-4, -4)], 1: [(-3, -2), (0, 1)],
}
BOUND = (-7, 25, -7, 7, 39, 7)
PORTAL = "nether_portal[axis=x]"
BASALT = "basalt[axis=y]"
LAVA = "lava[level=0]"
KIT = (
    "stone_axe", "cooked_mutton", "stone_pickaxe[minecraft:damage=50]", "bucket",
    "cooked_chicken", "cobblestone 34", "flint_and_steel", "diamond_pickaxe[minecraft:damage=88]",
    "dirt 11", "cobblestone 64", "iron_pickaxe[minecraft:damage=49]", "cobblestone 64",
    "wooden_pickaxe[minecraft:damage=3]", "cobblestone 64", "dirt 64", "crafting_table",
    "chicken 3", "cobbled_deepslate 26", "water_bucket", "granite 50", "stick", "bow",
    "furnace 2", "feather 3", "diorite 22", "andesite 27", "string", "white_wool",
)
WORN = {"armor.head": "iron_helmet", "armor.chest": "iron_chestplate",
        "armor.legs": "iron_leggings", "armor.feet": "iron_boots", "weapon.offhand": "shield"}


def fills():
    yield (-15, 25, -15, 15, 31, 15, LAVA)
    for z, spans in SHELF.items():
        for x, end in spans:
            yield (x, 31, z, end, 31, z, BASALT)
    yield (-2, 32, -3, -2, 32, -1, BASALT)
    yield (-2, 33, -2, -2, 39, -2, BASALT)
    for y in (31, 35):
        yield (-2, y, 0, 1, y, 0, "obsidian")
    for x in (-2, 1):
        yield (x, 32, 0, x, 34, 0, "obsidian")
    yield (-1, 32, 0, 0, 34, 0, PORTAL)


def crop():
    cells = {}
    for a, b, c, d, e, f, name in fills():
        for x in range(max(-7, a), min(7, d)+1):
            for y in range(b, e+1):
                for z in range(max(-7, c), min(7, f)+1):
                    cells[x, y, z] = name
    return cells


EXPECTED = crop()


def inspect(bounds=BOUND, *, awaiting_portal=False):
    a, b, c, d, e, f = bounds
    expected = {p: v for p, v in EXPECTED.items()
                if a <= p[0] <= d and b <= p[1] <= e and c <= p[2] <= f}
    # Initial block updates can trail the integrated server's fill reply.
    # Only missing aperture cells may be retried, never a changed gate.
    for attempt in range(4):
        raw = mq.ctl("blocks", *bounds)["blocks"]
        observed = {tuple(v[:3]): v[3].removeprefix("minecraft:") for v in raw}
        check(len(raw) == len(observed), "Duplicate gate cells")
        if (not awaiting_portal or observed == expected or attempt == 3
                or not observed.items() <= expected.items()
                or any(expected[p] != PORTAL for p in expected.keys() - observed.keys())):
            break
        ticks(1)
    check(observed == expected, ("Changed gate or bank", len(observed),
                                 sorted(observed.items() ^ expected.items())[:4]))


def landed(row):
    x, y, z = map(math.floor, row["pos"])
    return (row["ground"] and y == 32 and x <= -1 and row["pos"][2] <= -.30
            and EXPECTED.get((x, y-1, z)) == BASALT
            and (x, y, z) not in EXPECTED
            and all(EXPECTED.get((x+dx, y-1, z+dz)) in (BASALT, "obsidian")
                    for dx in (-1, 0, 1) for dz in (-1, 0, 1)))


def verify(rows):
    check(rows and rows[0]["ground"]
          and tuple(map(math.floor, rows[0]["pos"])) == (0, 32, 0), "Not inside the gate")
    since = None
    previous = None
    for row in rows:
        tick = row["tick"]
        check(previous is None or 0 <= tick - previous <= 10, "Lost movement trace")
        x, y, z = map(math.floor, row["pos"])
        check(row["dim"] == NETHER and row["hp"] == 20 and not row["unsafe"]
              and y == 32 and EXPECTED.get((x, 31, z)) in (BASALT, "obsidian"),
              "Damage, transit or departed dry footing")
        since = (tick if since is None else since) if landed(row) else None
        previous = tick
    check(since is not None and previous - since >= 8, "No sustained bank landing")
    return dict(exitTicks=since-rows[0]["tick"], settledTicks=previous-since,
                landing=rows[-1]["pos"], seconds=rows[-1]["seconds"])


class BasaltGate(Arrival):
    def prepare_shore(self):
        pass

    def setup(self):
        self.command("gamerule minecraft:spawn_mobs false", OVER)
        self.command("gamemode spectator @s", OVER)
        self.transfer(OVER, NETHER, "0.5 32 0.5")
        self.command("fill -16 24 -16 16 49 16 blackstone hollow", NETHER)
        terrain = list(fills())
        for box in terrain[:-1]:
            self.command("fill " + " ".join(map(str, box)), NETHER)
        self.prepare_shore()
        for cmd in ("kill @e[type=item,distance=..32]", "difficulty normal",
                    "tp @s 0.5 32 0.5 0 0", "gamemode survival @s", "clear @s", "effect clear @s",
                    "effect give @s instant_health 1 10 true", "effect give @s saturation 1 20 true"):
            self.command(cmd, NETHER)
        gear = dict(WORN)
        for i, item in enumerate(KIT):
            gear[f"hotbar.{i}" if i < 9 else f"inventory.{i-9}"] = item
        for slot, stack in gear.items():
            self.command(f"item replace entity @s {slot} with {stack}", NETHER)
        key = self.tag + "hurt"
        self.command(f"scoreboard objectives add {key} minecraft.custom:minecraft.damage_taken", NETHER)
        self.command(f"scoreboard players set @s {key} 0", NETHER)
        self.stats["hurt"] = key
        ticks(25)
        check(self.command("data get entity @s PortalCooldown", NETHER)[-1].endswith(": 0"),
              "Residual portal cooldown")
        self.command("fill " + " ".join(map(str, terrain[-1])), NETHER)
        inspect(awaiting_portal=True)

    def fight(self, seconds):
        self.playing = True
        cursors = {key: mq.ctl(key)["last"] for key in ("events", "input-log")}
        rows = []
        since = None
        start = time.monotonic()
        while time.monotonic()-start < seconds:
            check(not self.cancelled(), "Interrupted")
            host = self.guard(NETHER)
            game = mq.call("game.get_state")
            status = mq.call("agent.campaign_status")
            check(host["gamemode"] == "survival" and game["dimension"] == NETHER
                  and not game["dead"] and game["health"] == 20 and not status.get("creativeSeen")
                  and not status.get("respawns"), "Unsafe play")
            audit(cursors, [], itinerary=())
            inspect((-2, 31, 0, 1, 35, 0))
            row = dict(tick=host["ticks"], dim=game["dimension"], hp=game["health"],
                       ground=game["onGround"], pos=game["position"], phase=status.get("phase"),
                       unsafe=bool(game.get("inLava") or game.get("onFire")),
                       seconds=round(time.monotonic()-start, 3))
            rows.append(row)
            report("sample", **row)
            if len(rows) == 1:
                check(not status["active"], "Busy checkpoint")
                check(mq.call("agent.campaign_start", **dict(POLICY, allowPlace=True))["active"],
                      "Campaign refused")
            else:
                check(status["active"], "Premature end")
            since = (row["tick"] if since is None else since) if landed(row) else None
            if since is not None and row["tick"] - since >= 8:
                break
            time.sleep(.03)
        check(not mq.call("agent.campaign_cancel")["active"], "Cancellation failed")
        audit(cursors, [], itinerary=())
        self.playing = False
        inspect()
        self.command(f"execute if score @s {self.stats['hurt']} matches 0", NETHER, "Test passed")
        self.command("execute if block ~ ~-1 ~ basalt if block ~ ~ ~ air if block ~ ~1 ~ air", NETHER, "Test passed")
        for y in range(31, 36):
            line = " ".join(f"if block {x} {y} 0 {EXPECTED[x, y, 0]}" for x in range(-2, 2))
            self.command("execute " + line, NETHER, "Test passed")
        self.metrics = dict(case=self.case, **verify(rows))


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    run_cases(args.version, ["basalt"], 0, 35, False, lambda: interrupted, BasaltGate)
