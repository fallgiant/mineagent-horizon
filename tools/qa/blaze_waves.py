"""Three ordinary blazes in a supplied disposable Nether arena.

Use dimension_lab.py VERSION --suite blaze-waves --seconds 120. One eyes
campaign, no control or server commands during play. The second and third
adults arrive via redstone-delayed spawn eggs with default AI and loot.
A zero-rod result is reported separately and never passes the rod benchmark.
"""
import argparse
import time

from nether_field import NETHER, Trial, call, check, count_result, counts, ctl, emit
from rest_lab import audit

LINES = ((-4, 24), (4, 48))
ROOM = "x=-11,y=112,z=-7,dx=22,dy=3,dz=14"
GOAL = dict(goal="eyes", count=10)
PASS = ["Test passed"]


def verify(rows):
    events = [r["event"] for r in rows]
    check(events[:2] == ["start", "armed"] and events[-2:] == ["wave_result", "restored"]
          and len(rows) >= 8 and all(t == "wave" for t in events[2:-2]), "Incomplete wave sequence")
    start, armed, final = rows[0], rows[1], rows[-2]
    check(start["blazeOnly"] and not start["extraBlaze"] and not start["openField"]
          and not start["kit"].get("blaze_rod") and not start["kit"].get("blaze_powder")
          and armed["delays"] == [192, 384] and armed["goal"] == GOAL, "Wrong wave setup")
    arrivals = {}
    rods = 0
    previous = armed["tick"]
    for row in rows[2:-2]:
        tick = row["tick"]
        check(0 <= tick - previous <= 60 and row["active"] is True and 0 < row["hp"] <= 20
              and rods <= row["rods"] <= 3 and type(row["rods"]) is int, "Interrupted wave hunt")
        previous, rods = tick, row["rods"]
        for entity in row["alive"]:
            check(type(entity) is int, "Unidentified blaze")
            arrivals.setdefault(entity, tick)
    first_seen = list(arrivals.values())
    check(len(arrivals) == 3 and first_seen[0] - armed["tick"] < 60
          and all(b-a >= 100 for a,b in zip(first_seen, first_seen[1:]))
          and not rows[-3]["alive"] and not rows[-3]["items"], "Missing distinct delayed spawns or cleanup")
    verify_server(final, rods)
    check(rods > 0, "No verified rod pickup")
    return "three_blazes_and_rods"


def verify_server(final, rods):
    check(final["kills"] == PASS and final["survivors"] == PASS and final["floor"] == PASS
          and final["spent"] == [PASS, PASS] and final["audit"] is True
          and final["picked"] == PASS and count_result(final["inventoryChat"]) == rods
          and final["inventory"].get("blaze_rod", 0) == rods == final["pickupCount"],
          "Missing player kills, spent eggs, pickups, or server inventory")


class Waves(Trial):
    def __init__(self, epoch):
        super().__init__(epoch, True)

    def spawn_mobs(self):
        # Each repeater propagates west after four redstone ticks. Enclose
        # the lines outside the arena to keep terrain and lava off the wires.
        self.command(f"execute unless entity @e[type=blaze,{ROOM}]", NETHER, "Test passed")
        pickup = self.tag + "p"
        self.command(f"scoreboard objectives add {pickup} minecraft.picked_up:minecraft.blaze_rod", NETHER)
        self.stats["pickup"] = pickup
        for name in (pickup, self.objectives["blaze"]):
            self.command(f"scoreboard players set @s {name} 0", NETHER)
            self.command(f"execute if score @s {name} matches 0", NETHER, "Test passed")
        for z,n in LINES:
            self.command(f"fill 13 111 {z-1} {14+n} 113 {z+1} obsidian hollow", NETHER)
            self.command(f"setblock 12 112 {z} dispenser[facing=west]", NETHER)
            self.command(f"item replace block 12 112 {z} container.0 with blaze_spawn_egg", NETHER)
            self.command(f"execute if items block 12 112 {z} container.* blaze_spawn_egg", NETHER,
                         "Test passed. Count: 1")
            self.command(f"fill 13 112 {z} {12+n} 112 {z} repeater[facing=east,delay=4]", NETHER)
            self.command(f"execute if block 13 112 {z} repeater[powered=false]", NETHER, "Test passed")
        for z,n in reversed(LINES):
            self.command(f"setblock {13+n} 112 {z} redstone_block", NETHER)
        self.summon("blaze", 6)

    def cancel_audited(self, cursors):
        # Trial.stop() starts a control-socket "wait" task. Horizon records
        # that task as agent input. Observe the clock instead and keep the
        # original input audit active through confirmed cancellation.
        self.guard(NETHER)
        check(call("agent.campaign_cancel")["active"] is False, "Campaign did not cancel")
        end = self.guard(NETHER)["ticks"] + 5
        deadline = time.monotonic() + 10
        while self.guard(NETHER)["ticks"] < end:
            check(time.monotonic() < deadline, "Client stalled during cancellation")
            time.sleep(.05)
        check(call("agent.campaign_status")["active"] is False, "Campaign still active")
        audit(cursors)
        self.playing = False

    def fight(self, seconds):
        self.playing = True
        cursors = {k: ctl(k)["last"] for k in ("input-log","events")}
        tick = self.guard(NETHER)["ticks"]
        emit("armed", goal=GOAL, delays=[8*n for _,n in LINES], tick=tick)
        check(call("agent.campaign_start", stages=[GOAL], seconds=seconds)["active"], "Campaign refused")
        seen, items = set(), set()
        clear_since = None
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            state = self.guard(NETHER)
            game = call("game.get_state")
            status = call("agent.campaign_status")
            check(state["gamemode"] == "survival" and not state["paused"] and not game["dead"]
                  and status["active"] and not status["creativeSeen"] and not status["respawns"],
                  "Interrupted or unsuccessful campaign")
            inside = [e for e in game["entities"] if -11 <= e["pos"][0] < 12
                      and 112 <= e["pos"][1] < 116 and -7 <= e["pos"][2] < 8]
            alive = sorted(e["id"] for e in inside if e["type"] == "minecraft:blaze" and e["health"] > 0)
            ground = sorted(e["id"] for e in inside if e["type"] == "minecraft:item")
            seen.update(alive)
            items.update(ground)
            rods = sum(i["count"] for i in game["inventory"] if i["item"] == "minecraft:blaze_rod")
            tick = state["ticks"]
            emit("wave", tick=tick, alive=alive, items=ground, rods=rods, hp=game["health"],
                 active=status["active"], phase=status["phase"], pos=game["position"],
                 action=(status.get("lastResult") or {}).get("action"))
            audit(cursors)
            if len(seen) == 3 and not alive and not ground:
                if clear_since is None:
                    clear_since = tick
                if tick-clear_since >= 60:
                    break
            else:
                clear_since = None
            time.sleep(.18)
        else:
            emit("wave_timeout", observed=sorted(seen), items=sorted(items))
            raise RuntimeError("Missing kills or pickup")
        self.cancel_audited(cursors)
        def test(predicate):
            return self.command("execute " + predicate, NETHER)
        inventory = counts()
        result = dict(kills=test(f"if score @s {self.objectives['blaze']} matches 3"),
                      survivors=test(f"unless entity @e[type=blaze,{ROOM}]"),
                      floor=test(f"unless entity @e[type=item,{ROOM}]"),
                      spent=[test(f"unless items block 12 112 {z} container.* blaze_spawn_egg") for z,_ in LINES],
                      picked=test(f"if score @s {self.stats['pickup']} matches {rods}"),
                      pickupCount=rods, inventory=inventory, audit=True,
                      inventoryChat=test("if items entity @s container.* blaze_rod"))
        emit("wave_result", **result, observedItemIds=sorted(items))
        verify_server(result, rods)
        if not rods:
            emit("diagnostic", passed=False, outcome="unverified_drop" if items else "no_drop_observed")
            raise RuntimeError("Three kills but no verified rod")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--epoch", required=True)
    parser.add_argument("--seconds", type=int, required=True, choices=range(30, 181))
    args = parser.parse_args()
    Waves(args.epoch).run(args.seconds)
