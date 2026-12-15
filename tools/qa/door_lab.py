"""Supplied door course above a real stronghold. Never a credits result.

python3 -B -u tools/qa/door_lab.py VERSION --seconds 180
The disposable EyeLab process owns setup, the solo audit and cleanup. Native
eyes must solve the column on their own. The fixture starts immediately north
of that column, within reach of the ordinary corridor policy. No campaign
coordinates, movement, aiming or interaction commands are injected.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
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
            check(0 < t-before <= .75 and abs(prior-z) <= 1.6,
                  f"Discontinuous traversal: gap={t-before:.3f}s dz={z-prior:+.3f} "
                  f"from={prior:.3f} to={z:.3f} last={next(reversed(self.proof), None)}")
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

    def observed_gates(self, box=None):
        # Simulation requests are logged as external input. During a scored
        # leg, read only the loaded block states via the native observer.
        if box is None:
            box = self.native("world.scan_blocks", radius=16, verticalRadius=3, maxResults=5000)
        check(not box["truncated"], "Incomplete gate observation")
        return read_gates([(b["x"], b["y"], b["z"], b["state"])
                           for b in box["matches"]
                           if X-2 <= b["x"] <= X+2 and Y-1 <= b["y"] <= Y+2
                           and Z-7 <= b["z"] <= Z+1])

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

    def snapshot(self, radius):
        # Batch runs on one native snapshot, including both door halves and the
        # pose. The adapter is available only on a top-level bridge query.
        calls = [dict(tool="game.get_state", arguments=dict(entities=False)),
                 dict(tool="agent.campaign_status"), dict(tool="baritone.get_status"),
                 dict(tool="mineagent.bridge_status")]
        if radius:
            calls.append(dict(tool="world.scan_blocks",
                              arguments=dict(radius=radius, verticalRadius=2, maxResults=5000)))
        results = self.native("agent.batch", calls=calls)["results"]
        check([r["tool"] for r in results] == [c["tool"] for c in calls]
              and all("error" not in r["result"] for r in results), "Incomplete door snapshot")
        state, status, nav, session, *boxes = (r["result"] for r in results)
        check(session["epoch"] == self.epoch and session["instance"] == eye.NAME
              and session["inWorld"] is True, "Replaced door session")
        return state, status, nav, boxes[0] if boxes else None

    def reach(self, target, start, seconds, cursors):
        check(tuple(target) == (X, Z), "Native eyes missed the course")
        crossing = Crossing()
        audit_at = trace_at = start
        radius = 16
        pending = None
        gap = 0
        def audit_session():
            eye.verified_player(self.guard())
            self.audit(cursors)

        # Guard and trace subprocesses used to stall movement observation for
        # several ticks once per second. Only one reader owns the audit cursors;
        # join and propagate any error before acknowledging a crossing.
        with ThreadPoolExecutor(max_workers=2) as pool:
            while time.monotonic()-start < seconds:
                now = time.monotonic()
                if pending and pending.done():
                    pending.result()
                    pending = None
                if now >= audit_at and pending is None:
                    pending = pool.submit(audit_session)
                    audit_at = now+1
                adapter_read = pool.submit(self.native, "mineagent.bridge_status")
                state, status, nav, box = self.snapshot(radius)
                t = time.monotonic()-start
                bridge = adapter_read.result()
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
                if crossing.last is None and (abs(pos[0]-X) > 9 or pos[2] > Z+7):
                    if now >= trace_at:
                        eye.emit("approach", elapsed=t, player=pos, phase=status["phase"])
                        trace_at = now+2
                    radius = 16 if abs(pos[0]-X) <= 13 and pos[2] <= Z+12 else 0
                    time.sleep(.10)
                    continue
                if box is None and crossing.last is None and pos[2] >= Z+2:
                    radius = 16
                    continue
                check(box is not None and box["origin"] == dict(zip("xyz", map(math.floor, pos))),
                      "Missing synchronized gate observation")
                gates = self.observed_gates(box)
                radius = 10 if pos[2] < Z+2 else 16
                dt, dz = (t-crossing.last[0], pos[2]-Z-crossing.last[1]) if crossing.last else (0.,0.)
                gap = max(gap, dt)
                last = status.get("lastResult") or {}
                reply = last.get("reply") or {}
                eye.emit("doors", elapsed=t, player=pos, gates=gates, dry=dry, gap=dt, dz=dz,
                         sampleMs=round((time.monotonic()-now)*1000, 1),
                         yaw=state.get("yaw"), pitch=state.get("pitch"), phase=status["phase"],
                         held=adapter.get("held"), controls=adapter.get("lastControls"),
                         action=last.get("action"), goal=reply.get("goal"), target=reply.get("target"),
                         navigation={k:nav.get(k) for k in ("state","goal","next","lastReason","replans")},
                         proof=list(crossing.proof))
                if crossing.observe(t, pos, gates, dry):
                    if pending:
                        pending.result()
                    check(landed(eye.verified_player(self.guard())) and time.monotonic()-start <= seconds,
                          "Unverified exit")
                    self.proof = crossing.proof
                    eye.emit("traversal", elapsed=t, proof=self.proof, maxGap=gap)
                    return
                # The native RPC already waits for a new game tick.
            if pending:
                pending.result()
        raise RuntimeError(f"No verified two-door traversal within budget, proof={crossing.proof}")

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
