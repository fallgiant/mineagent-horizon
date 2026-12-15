"""Supplied door course above a real stronghold. Never a credits result.

python3 -B -u tools/qa/door_lab.py VERSION --seconds 180
The disposable EyeLab process owns setup, the solo audit and cleanup. Native
eyes must solve the column on their own. The fixture starts immediately north
of that column, within reach of the ordinary corridor policy. No campaign
coordinates, movement, aiming or interaction commands are injected.
"""
import argparse
import math
import os
import signal
import sys
import time

import eye_lab as eye
from field import check

# Archived EyeLab reference. A fresh server check is required after cancellation.
SEED = 990671
X, Y, Z = -336, 170, -1376
START = X + .5, Y, Z + 48.5
BOUNDS = X-2, Y-1, Z-7, X+2, Y+2, Z+1
GATES = (("oak_door", -1), ("iron_door", -4))


def fixture():
    # Two high walls plus lintel/roof prevent jumping or approaching from behind.
    yield f"fill {X-64} {Y-1} {Z-12} {X+64} {Y-1} {Z+70} smooth_stone"
    yield f"fill {X-2} {Y-1} {Z-7} {X+2} {Y+2} {Z} stone_bricks"
    yield f"fill {X} {Y} {Z-6} {X} {Y+1} {Z} air"
    yield f"setblock {X} {Y-1} {Z+1} stone_bricks"
    # Strict placement keeps the lower half intact until its partner exists.
    for name, z in GATES:
        for i, half in enumerate(("lower", "upper")):
            yield (f"setblock {X} {Y+i} {Z+z} {name}"
                   f"[half={half},facing=north,hinge=left,open=false,powered=false] strict")
    for z, facing in [(-3, "south"), (-5, "north")]:
        yield f"setblock {X+1} {Y+1} {Z+z} stone_button[face=wall,facing={facing},powered=false] strict"


def decode(text):
    name, _, props = text.removeprefix("minecraft:").partition("[")
    return name, dict(v.split("=", 1) for v in props.rstrip("]").split(",") if v)


def read_gates(rows):
    cells = {(x-X, y-Y, z-Z): decode(state) for x, y, z, state in rows}
    check(len(cells) == len(rows), "Duplicate cells")
    # The physical walls, floor and backstop must remain intact. Only door
    # and button states can change. Air is omitted from simulation blocks.
    for x in range(-2, 3):
        for z in range(-7, 1):
            for y in range(-1, 3):
                if x == 1 and z in (-3, -5) and y == 1:
                    continue
                if x == 0 and z > -7 and y in (0, 1):
                    if z not in (-1, -4):
                        check((x, y, z) not in cells, "Obstructed passage")
                    continue
                check(cells.get((x, y, z), (None,))[0] == "stone_bricks", "Changed corridor")
    opened = []
    for name, z in GATES:
        halves = []
        for dy, half in enumerate(("lower", "upper")):
            kind, props = cells.get((0, dy, z), ("", {}))
            check(kind == name and props.get("half") == half and props.get("facing") == "north"
                  and props.get("hinge") == "left" and props.get("open") in ("true", "false"),
                  ("Invalid door", kind, props))
            halves.append(props["open"] == "true")
        check(halves[0] == halves[1], "Split door")
        opened.append(halves[0])
    for z, facing in [(-3, "south"), (-5, "north")]:
        kind, props = cells.get((1, 1, z), ("", {}))
        check(kind == "stone_button" and props.get("facing") == facing
              and props.get("face") == "wall" and props.get("powered") in ("true", "false"),
              "Invalid button")
        opened.append(props["powered"] == "true")
    return tuple(opened)


def landed(player):
    x, y, z = eye.point(list(player), 3)
    return X+.28 <= x <= X+.72 and abs(y-Y) < .05 and Z-5.72 <= z <= Z-4.3


class Crossing:
    def __init__(self):
        self.last = self.arrival = None
        self.proof = {}

    def observe(self, t, player, gates, dry):
        x, y, z = eye.point(list(player), 3)
        z -= Z
        check(math.isfinite(t) and t >= 0, "Invalid elapsed time")
        check(len(gates) == 4 and all(type(value) is bool for value in gates), "Invalid gate state")
        if self.last is None and (z >= 2 or (z >= 1 and not X+.28 <= x <= X+.72)):
            check(gates == (False,)*4, "Premature opening")
            return False
        check(dry is True and abs(y-Y) < .05 and X+.28 <= x <= X+.72,
              "Left dry lane")
        if self.last:
            before, prior = self.last
            check(0 < t-before <= .75 and abs(prior-z) <= 1.6, "Discontinuous traversal")
        self.last = t, z
        oak, iron, button, reverse = gates
        check(not reverse, "Return button pressed")
        if not self.proof:
            check(z >= 0 and not any(gates), "Missing closed approach")
            self.proof["threshold"] = t
        if oak:
            self.proof.setdefault("oakOpen", t)
        if z < 0:
            check("oakOpen" in self.proof and self.proof["oakOpen"] < t, "No prior oak opening")
            if -1 <= z < 0 and oak:
                self.proof.setdefault("oakTransit", t)
        if z <= -1.3:
            check("oakTransit" in self.proof, "Missing oak transit")
            self.proof.setdefault("oakExit", t)
        if iron or button:
            check("oakExit" in self.proof and button and iron, "Unpaired iron opening")
            self.proof.setdefault("ironPowered", t)
        if z < -3:
            check("ironPowered" in self.proof and self.proof["ironPowered"] < t, "No prior iron opening")
            if -4 <= z < -3 and iron:
                self.proof.setdefault("ironTransit", t)
        if not landed(player):
            self.arrival = None
            return False
        check("ironTransit" in self.proof, "Missing iron transit")
        if self.arrival is None:
            self.arrival = t
        return t-self.arrival >= .15


class Course(eye.Trial):
    kit = dict(eye.KIT, iron_pickaxe=1)
    header = dict(fixture="supplied_doors", supplied=True, creditsEligible=False,
                  campaign=eye.Trial.policy)

    def gates(self):
        return read_gates(self.control("simulation", "blocks", *BOUNDS)["blocks"])

    def setup(self):
        check(self.seed == SEED, "Incorrect seed")
        super().setup()
        for cmd in ("gamemode spectator @s", f"tp @s {X+.5} {Y+5} {Z+24.5}"):
            self.guard()
            self.control("command", cmd)
        self.control("wait", 50)
        for cmd in fixture():
            check(self.guard()["gamemode"] == "spectator", "Lost setup mode")
            chat = self.control("command", cmd, timeout=60)["chat"]
            if cmd.startswith("fill "):
                check(chat and "Successfully filled" in chat[-1], (cmd, chat))
        for cmd in (f"tp @s {START[0]} {Y} {START[2]} 180 0", "gamemode survival @s"):
            self.guard()
            self.control("command", cmd)
        self.control("wait", 20)
        check(math.dist(eye.verified_player(self.guard()), START) < .1, "Invalid starting position")
        check(self.gates() == (False,)*4, "Expected two closed doors")
        inv = self.control("inventory")
        check(inv["carried"] is None and {k.removeprefix("minecraft:"): v
              for k, v in inv["counts"].items()} == self.kit, "Wrong kit")
        eye.emit("fixture", commands=list(fixture()), origin=START, epoch=self.epoch)

    def reach(self, target, start, seconds, cursors):
        check(tuple(target) == (X, Z), "Native eyes missed the course")
        crossing = Crossing()
        audit_at = trace_at = start
        while time.monotonic()-start < seconds:
            now = time.monotonic()
            if now >= audit_at:
                eye.verified_player(self.guard())
                self.audit(cursors)
                audit_at = now+1
            state = self.native("game.get_state", entities=False)
            status = self.native("agent.campaign_status")
            bridge = self.native("mineagent.bridge_status")
            check(state["instance"] == bridge["instance"] == eye.NAME and bridge["epoch"] == self.epoch
                  and state["inWorld"] and bridge["inWorld"] and state["dimension"] == eye.OVERWORLD
                  and not state["creative"] and not state["dead"] and state["health"] > 0
                  and status["active"] is True and status["creativeSeen"] is False
                  and status["respawns"] == 0 and tuple(status["stronghold"]["target"]) == (X, Z),
                  "Interrupted, replaced or redirected campaign")
            pos = eye.point(state["position"], 3)
            adapter = bridge["adapter"]
            dry = (state["onGround"] is True and "water=false" in adapter["motion"].split()
                   and "lava=false" in adapter["motion"].split()
                   and adapter["vehicleObserved"] is True and adapter["vehicle"] is None
                   and adapter["vehicleId"] is None)
            gates = self.gates()
            t = time.monotonic()-start
            if pos[2] < Z+5 or now >= trace_at:
                eye.emit("doors", elapsed=t, player=pos, gates=gates, dry=dry,
                         phase=status["phase"], lastResult=status.get("lastResult"))
                trace_at = now+2
            if crossing.observe(t, pos, gates, dry):
                check(t <= seconds and landed(eye.verified_player(self.guard())), "Unverified exit")
                self.proof = crossing.proof
                eye.emit("traversal", elapsed=t, proof=self.proof)
                return
            time.sleep(.03 if pos[2] < Z+5 else .15)
        raise RuntimeError("No verified two-door traversal within budget")

    def after_stop(self, target):
        check(landed(eye.verified_player(self.guard())), "Left exit before cancellation")
        check(self.gates()[0], "Oak door no longer open")
        text = f"execute if entity @s[x={X},y={Y},z={Z-6},dx=0,dy=1,dz=1]"
        chat = self.control("command", text)["chat"]
        check(chat[-1:] == ["Test passed. Count: 1"], "Server did not confirm exit")
        eye.emit("exit", command=text, chat=chat, proof=self.proof)


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--agent-display", action="store_true")
    parser.add_argument("--seconds", type=int, default=180)
    parser.set_defaults(seed=SEED, max_error=0, reach=True)
    signal.signal(signal.SIGTERM, eye.interrupt)
    error = eye.run(parser.parse_args(), trial_type=Course)
    eye.emit("verdict", passed=True, supplied=True, creditsEligible=False, errorBlocks=error)


if __name__ == "__main__":
    try:
        main()
    except (Exception, KeyboardInterrupt) as exc:
        eye.emit("verdict", passed=False, supplied=True, creditsEligible=False, reason=str(exc))
        sys.exit(1)
