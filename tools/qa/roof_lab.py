"""Short supplied roof ingress test on a fresh 990671 EyeLab copy.

python3 -B -u tools/qa/roof_lab.py VERSION --agent-display --seconds 180
python3 -B tools/qa/roof_lab.py --audit trial.jsonl

A lit eye-throwing gallery and approach end at Y -13. The native campaign
must triangulate and descend into the unmodified structure below. No boat,
full ocean crossing, random world or credits result is claimed.
"""
import argparse
import math
import os
from pathlib import Path
import signal
import sys
import time

import eye_lab as eye
from field import check
import ocean_entry as ocean

SEED = 990671
START = [-336.5, -13, -1334.5]
TARGET = [-336, -1376]
# Inclusive setup bounds. The deepest change is Y -14, five above the
# observed ceiling. Both throws have >12 horizontal and >10 vertical air.
FILLS = [
    "fill -343 -14 -1359 -280 1 -1329 glowstone hollow",
    "fill -339 -14 -1379 -332 -9 -1359 stone hollow",
    "fill -338 -9 -1378 -333 -9 -1360 glowstone",
    "fill -338 -13 -1359 -333 -10 -1359 air",
]
CHECKS = [
    "execute if block -337 -14 -1335 glowstone",
    "execute if block -289 -14 -1335 glowstone",
    "execute if block -336 -13 -1359 air",
    "execute if block -336 -14 -1376 stone",
    "execute if block -336 -13 -1376 air",
    "execute if block -334 -19 -1376 stone_bricks",
]
FLOORS = {"stone_bricks", "cracked_stone_bricks", "mossy_stone_bricks"}


def cell(position):
    return tuple(map(math.floor, eye.point(position, 3)))


def confirmations(roof):
    x, y, z = roof
    return [f"execute positioned {x} {y} {z} unless predicate {ocean.PIECE}",
            f"execute positioned {x} {y-1} {z} if predicate {ocean.PIECE}", *ocean.CHECKS]


def settled(row):
    """Bracket the slower room inspection with two independent engine states."""
    before, after = row.get("approach", {}), row.get("latest", {})
    a, b = before.get("tick"), after.get("tick")
    check(type(a) is int and type(b) is int and 0 <= a <= b, "Missing or rewound approach clock")
    start, end = eye.point(before["position"], 3), eye.point(after["position"], 3)
    player = row["player"]
    # The navigator may report moving while actually paused in a doorway,
    # or idle while coasting. Require observed calm and clearance for drag.
    return (2 <= b-a <= 12 and ocean.same_cell(start, player) and ocean.same_cell(end, player)
            and max(math.dist(start, player), math.dist(end, player), math.dist(start, end)) <= .04
            and all(abs(v-round(v)) >= .12 for v in end[::2]))


class Ingress:
    def __init__(self):
        self.roof = self.entry = self.last = None
        self.steps = 0

    def observe(self, row):
        elapsed, steps = row["elapsed"], row["roofSteps"]
        check(self.entry is None and (self.last is None or self.last < elapsed)
              and type(steps) is int and self.steps <= steps <= 6
              and 0 < row["health"] <= 20 and row["hazard"] is False, "Unsafe or reordered descent")
        self.last, self.steps = elapsed, steps
        x, y, z = cell(row["player"])
        if (not ocean.dry(row) or abs(row["player"][1]-y) > .02 or y >= -14
                or eye.remaining(row["player"], TARGET) > 24):
            return False
        if self.roof is None:
            floor = any(b["pos"] == [x,y-1,z] and b["block"] in FLOORS
                        for b in row.get("masonry", []))
            if floor and steps <= 1 and not ocean.room(row):
                self.roof = (x,y,z)
            return False
        if steps and y < self.roof[1] and ocean.room(row) and settled(row):
            self.entry = row["player"]
            return True
        return False


class Roof(ocean.Ocean):
    kit = dict(eye.KIT, diamond_pickaxe=1)
    policy = dict(ocean.Ocean.policy, allowPlace=False)
    header = dict(case="roof_ingress", campaign=policy, supplied=True, creditsEligible=False)

    def setup(self):
        check(self.seed == SEED, "Unexpected fixture seed")
        eye.Trial.setup(self)
        self.guard()
        self.control("command", "gamemode creative @s")
        self.control("wait", 10)
        check(self.guard()["gamemode"] == "creative", "Lost fixture setup")
        self.control("command", "tp @s -312.5 68 -1350.5")
        self.control("wait", 60)
        for text in FILLS + CHECKS:
            check(self.guard()["gamemode"] == "creative", "Wrong setup mode")
            chat = self.control("command", text, timeout=60)["chat"]
            eye.emit("fixture", command=text, chat=chat)
            fixture_receipt(text, chat)
        self.control("command", "tp @s -336.5 -13 -1334.5 180 0")
        self.control("wait", 5)
        self.guard()
        self.control("command", "gamemode survival @s")
        self.control("wait", 20)
        pos = eye.verified_player(self.guard())
        inv = self.control("inventory")
        check(math.dist(pos, START) < .1 and inv["carried"] is None
              and {k.removeprefix("minecraft:"): n for k,n in inv["counts"].items()} == self.kit,
              "Unexpected start or kit")
        eye.emit("gallery", origin=pos, epoch=self.epoch)

    def probe(self):
        state = self.control("state")
        check(state["world"] == eye.WORLD and state["dimension"] == eye.OVERWORLD
              and state["paused"] is False, "Invalid approach state")
        return dict(tick=state["ticks"], position=list(eye.verified_player(state)))

    def reach(self, target, start, seconds, cursors):
        check(list(target) == TARGET, "Eye solution outside fixture")
        self.target, self.start, self.seconds, self.cursors = target, start, seconds, cursors
        self.trace = Ingress()
        audit_at = start
        while time.monotonic()-start < seconds:
            if time.monotonic() >= audit_at:
                eye.verified_player(self.guard())
                self.audit(cursors)
                audit_at = time.monotonic()+1
            before = self.probe() if self.trace.roof else None
            row = self.sample(True)
            status = self.native("agent.campaign_status")
            check(status["active"] is True and status["stronghold"]["target"] == list(target),
                  "Lost original solution")
            if before and ocean.room(row):
                row.update(approach=before, latest=self.probe())
            row.update(roofSteps=status["stronghold"]["roofSteps"], elapsed=time.monotonic()-start)
            eye.emit("descent", **row)
            check(row["elapsed"] <= seconds, "Late descent")
            if self.trace.observe(row):
                self.entry = self.trace.entry
                return
            if "latest" not in row:
                time.sleep(.06)
        raise RuntimeError(f"No dry ingress from {self.trace.roof} after {self.trace.steps} roof steps")

    def after_stop(self, target):
        for text in confirmations(self.trace.roof):
            check(self.native("agent.campaign_status")["active"] is False, "Campaign resumed")
            chat = self.control("command", text)["chat"]
            player = eye.verified_player(self.guard())
            eye.emit("membership", command=text, chat=chat, player=player)
            ocean.verify_membership(text, chat, player, self.stop)


def fixture_receipt(text, chat):
    check(chat and ("Successfully filled" in chat[-1] if text in FILLS else chat[-1] == "Test passed"),
          ("Unverified gallery", text, chat))


def audit_result(rows):
    setup = FILLS + CHECKS
    first = 2+len(setup)
    check(len(rows) > first, "Missing setup")
    trial, gallery = rows[0], rows[first-1]
    check(trial["event"] == "trial" and trial["seed"] == str(SEED) and trial["reach"] is True
          and trial["maxError"] == 0 and trial["case"] == Roof.header["case"]
          and trial["supplied"] is True and trial["creditsEligible"] is False
          and type(trial["seconds"]) is int and trial["seconds"] > 0
          and trial["campaign"] == Roof.policy
          and all(type(trial["campaign"][k]) is type(v) for k,v in Roof.policy.items())
          and all(type(n) is int for n in trial["kit"].values()) and gallery["event"] == "gallery"
          and math.dist(eye.point(gallery["origin"],3), START) < .1, "Wrong supplied trial")
    for text,row in zip(setup, rows[1:first-1], strict=True):
        check(row["event"] == "fixture" and row["command"] == text, "Changed fixture")
        fixture_receipt(text, row["chat"])
    freeze = next((i for i,row in enumerate(rows) if row["event"] == "frozen"), None)
    stop = len(rows)-5-len(ocean.CHECKS)-2
    check(freeze is not None and stop-6 > freeze+1, "Missing roof observations")
    stopped = rows[stop]
    score = eye.audit_result([dict(trial, reach=False), *rows[first:freeze+1], stopped, *rows[-4:]],
                             kit=Roof.kit)
    check(list(score["target"]) == TARGET and math.dist(eye.point(rows[freeze]["origin"],3), START) < 1.,
          "Wrong solver origin or solution")
    trace = Ingress()
    for row in rows[freeze+1:stop-6]:
        check(row["event"] == "descent" and score["seconds"] <= row["elapsed"] <= trial["seconds"],
              "Invalid descent")
        trace.observe(row)
    pos = eye.point(stopped["player"],3)
    check(trace.entry and ocean.same_cell(pos, trace.entry)
          and stopped["remaining"] == eye.remaining(pos, TARGET), "Missing entry")
    elapsed, tick = trace.last, None
    check(rows[stop-6]["tick"] >= rows[stop-7]["latest"]["tick"], "Hold predates arrival")
    for row in rows[stop-6:stop]:
        check(row["event"] == "hold" and row["elapsed"] > elapsed and type(row["tick"]) is int
              and row["tick"] >= 0 and (tick is None or row["tick"]-tick >= 20), "Invalid hold")
        ocean.validate_hold(row, trial["seconds"], pos)
        elapsed, tick = row["elapsed"], row["tick"]
    check(elapsed-rows[stop-6]["elapsed"] >= 4, "Short hold")
    for text,row in zip(confirmations(trace.roof), rows[stop+1:-4], strict=True):
        check(row["event"] == "membership" and row["command"] == text, "Wrong membership check")
        ocean.verify_membership(text, row["chat"], eye.point(row["player"],3), pos)
    return dict(score, **Roof.header, roof=trace.roof, roofSteps=trace.steps, entry=pos,
                entrySeconds=trace.last)


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", nargs="?")
    parser.add_argument("--audit", type=Path)
    parser.add_argument("--agent-display", action="store_true")
    parser.add_argument("--seconds", type=int, default=180)
    parser.set_defaults(seed=SEED, reach=True, max_error=0)
    args = parser.parse_args()
    if args.audit:
        eye.emit("verified", **audit_result(ocean.boat.read(args.audit)))
        return
    check(args.version, "A pinned version is required")
    signal.signal(signal.SIGTERM, eye.interrupt)
    error = eye.run(args, trial_type=Roof)
    eye.emit("passed", errorBlocks=error, supplied=True, creditsEligible=False)


if __name__ == "__main__":
    try:
        main()
    except (Exception, KeyboardInterrupt) as exc:
        eye.emit("failed", reason=str(exc))
        sys.exit(1)
