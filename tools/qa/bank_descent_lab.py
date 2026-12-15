"""Disposable supplied bank descent, with real Eye flights and verified mined steps.

python3 -B -u tools/qa/bank_descent_lab.py VERSION --agent-display --seconds 150
python3 -B tools/qa/bank_descent_lab.py --audit trial.jsonl
python3 -B -u tools/qa/bank_descent_lab.py VERSION --seam --agent-display

The seam case uses Ocean's supplied equipment and campaign. Six consecutive
landings must cross from a four-block dirt cap into the stone below it.

Uses the archived 990671 region to place a broad raised basin over generated
terrain. The campaign receives no coordinates. This tests only the beginning
of the dry staircase, never room entry, boat travel or a credits run.
"""
import argparse
import math
import os
from pathlib import Path
import signal
import sys
import time

import eye_lab as eye
import ocean_entry as ocean
from field import check

SEED = 990671
START = (-336.5, 170, -1334.5)
# 128 x 97 x 2 per fill. The shore leaves a lateral baseline on either side.
FILLS = [f"fill -400 {y} -1396 -273 {y+1} -1300 stone" for y in range(162, 170, 2)]
FILLS += ["fill -398 168 -1394 -275 169 -1341 water"]
CHECKS = [f"execute if block {x} {y} {z} {block}" for x, y, z, block in (
    (-337, 169, -1335, "stone"), (-390, 169, -1340, "stone"),
    (-280, 169, -1340, "stone"), (-390, 169, -1341, "water"),
    (-280, 168, -1341, "water"), (-330, 167, -1370, "stone"))]


# Top four layers of the dry bank are dirt. Landings 1–3 have dirt
# supports, 4–6 have stone supports. The fifth cut first mines stone.
SEAM_FILLS = FILLS[:2] + [cmd.replace(" stone", " dirt") for cmd in FILLS[2:4]] + FILLS[4:]
SEAM_CHECKS = [cmd.replace(" stone", " dirt") for cmd in CHECKS] + [
    f"execute if block {x} 166 -1335 dirt if block {x} 165 -1335 stone if block {x} 163 -1335 stone"
    for x in (-390, -337, -280)]


def cell(values):
    p = eye.point(values, 3)
    check(all(type(v) is int for v in p), "Nonintegral tread")
    return p


def over_basin(target):
    check(all(v % 16 == 0 for v in target) and -394 <= target[0] <= -279
          and -1390 <= target[1] <= -1345, "Eye solution outside basin")


class Descent:
    def __init__(self, seam=False):
        self.seam = seam
        self.required = 6 if seam else 3
        self.last = self.entrance = None
        self.pending = set()
        self.treads = []
        self.cuts = 0

    def observe(self, row):
        elapsed = row["elapsed"]
        check(self.last is None or elapsed > self.last, "Out of order bank trace")
        self.last = elapsed
        player = eye.point(row["player"], 3)
        check(0 < row["health"] <= 20 and row["hazard"] is False, "Unsafe descent")
        stage = row["stronghold"]["ocean"]
        cuts = stage["cuts"]
        check(type(cuts) is int and cuts >= self.cuts, "Rewound ocean cuts")
        self.cuts = cuts
        if stage["entrance"] is None:
            check(not cuts and self.entrance is None, "Lost ocean approach")
            return False
        origin = cell(stage["entrance"])
        check(self.entrance in (None, origin) and stage["surface"] == origin[1] == 170
              and -400 <= origin[0] <= -273 and -1340 <= origin[2] <= -1300,
              "Wrong staircase origin")
        self.entrance = origin
        if stage["pending"] is not None:
            check(cuts > 0, "Pending without a cut")
            self.pending.add(cell(stage["pending"]))
        feet = tuple(map(math.floor, player))
        # A later dispatch can already be pending by the time we see the
        # previous landing. Keep all observed destinations until confirmed.
        if not ocean.dry(row) or abs(player[1]-feet[1]) > .02:
            return False
        if self.seam and feet[1] < 170-len(self.treads):
            check(feet in self.pending and feet[1] == 169-len(self.treads),
                  "Unplanned or skipped landing at seam")
        if feet not in self.pending:
            return False
        x, y, z = feet
        if y != 169-len(self.treads):
            return False
        check(-400 <= x <= -273 and -1340 <= z <= -1300
              and cuts > len(self.treads), "Unverified stone tread")
        if self.treads or self.seam:
            a, _, b = self.treads[-1] if self.treads else origin
            check(abs(a-x)+abs(b-z) == 1, "Nonadjacent descent")
        self.treads.append(feet)
        return len(self.treads) == self.required


def confirmations(treads, seam=False):
    check(len(treads) == (6 if seam else 3), "Missing physical steps")
    for x, y, z in treads:
        support = "dirt" if seam and y-1 >= 166 else "stone"
        yield (f"execute if block {x} {y} {z} air if block {x} {y+1} {z} air "
               f"if block {x} {y-1} {z} {support}")
    yield "execute if block ~ ~-1 ~ stone if block ~ ~ ~ air if block ~ ~1 ~ air"


class Bank(ocean.Ocean):
    seam = False
    fills, checks = FILLS, CHECKS
    kit = dict(eye.KIT, diamond_pickaxe=1)
    policy = dict(ocean.Ocean.policy, allowPlace=False)
    header = dict(case="bank_descent", campaign=policy, supplied=True, creditsEligible=False)

    def setup(self):
        check(self.seed == SEED, "Unexpected course seed")
        super().setup()
        for text in ("gamemode spectator @s", "tp @s -335.5 174 -1347.5"):
            self.guard()
            self.control("command", text)
        self.control("wait", 60)
        for text in self.fills + self.checks:
            check(self.guard()["gamemode"] == "spectator", "Lost setup mode")
            chat = self.control("command", text, timeout=60)["chat"]
            check(chat and ("Successfully filled" in chat[-1] if text in self.fills
                            else chat[-1] == "Test passed"), (text, chat))
        for text in ("tp @s -336.5 170 -1334.5 180 0", "gamemode survival @s"):
            self.guard()
            self.control("command", text)
        self.control("wait", 20)
        pos = eye.verified_player(self.guard())
        inv = self.control("inventory")
        check(math.dist(pos, START) < .1 and inv["carried"] is None
              and {k.removeprefix("minecraft:"): n for k, n in inv["counts"].items()} == self.kit,
              "Wrong starting position or kit")
        eye.emit("basin", origin=pos, fills=self.fills, checked=self.checks, epoch=self.epoch)

    def reach(self, target, start, seconds, cursors):
        over_basin(target)
        self.target = target
        self.trace = Descent(self.seam)
        audit_at = start
        while time.monotonic()-start < seconds:
            if time.monotonic() >= audit_at:
                eye.verified_player(self.guard())
                self.audit(cursors)
                audit_at = time.monotonic()+1
            row = self.sample(True)
            row["elapsed"] = time.monotonic()-start
            eye.emit("bank", **row)
            check(row["elapsed"] <= seconds, "Late descent")
            if self.trace.observe(row):
                return
            time.sleep(.08)
        raise RuntimeError(f"Descent timeout, {self.trace.cuts} dispatched, {self.trace.treads} reached")

    def validate_stop(self, target, player):
        check(ocean.same_cell(player, self.trace.treads[-1]) and ocean.dry(self.sample(False)),
              "Lost final dry tread before stop")

    def after_stop(self, target):
        for text in confirmations(self.trace.treads, self.seam):
            check(self.native("agent.campaign_status")["active"] is False, "Campaign resumed")
            chat = self.control("command", text)["chat"]
            player = eye.verified_player(self.guard())
            eye.emit("tread_check", command=text, chat=chat, player=player)
            ocean.verify_membership(text, chat, player, self.trace.treads[-1])


class Seam(Bank):
    seam = True
    fills, checks = SEAM_FILLS, SEAM_CHECKS
    kit = ocean.Ocean.kit
    policy = ocean.Ocean.policy
    header = dict(case="bank_descent_seam", campaign=policy, supplied=True, creditsEligible=False)


def audit_result(rows, *, require_seam=False):
    check(len(rows) >= 2, "Missing bank evidence")
    trial, basin = rows[:2]
    course = Seam if trial.get("case") == Seam.header["case"] else Bank
    check(not require_seam or course is Seam, "Expected the seam course")
    trace = Descent(course.seam)
    check(trial["reach"] is True and trial["seed"] == str(SEED)
          and trial["maxError"] == 0 and trial["supplied"] is True
          and trial["creditsEligible"] is False and trial["case"] == course.header["case"]
          and trial["campaign"] == course.policy and basin["event"] == "basin"
          and basin["fills"] == course.fills and basin["checked"] == course.checks
          and math.dist(eye.point(basin["origin"], 3), START) < .1, "Invalid fixture")
    index = next((i for i, r in enumerate(rows) if r["event"] == "frozen"), None)
    # One post-stop check per tread, one relative footing check, and
    # EyeLab's four mandatory reference, score and shutdown records.
    stop = len(rows) - trace.required - 6
    check(index is not None and stop > index + trace.required and rows[stop]["event"] == "stopped",
          "Missing bank trace or post-stop checks")
    stopped = rows[stop]
    score = eye.audit_result([dict(trial, reach=False), *rows[2:index+1], stopped, *rows[-4:]],
                             kit=course.kit)
    over_basin(score["target"])
    done = False
    for row in rows[index+1:stop]:
        check(not done and row["event"] == "bank" and score["seconds"] <= row["elapsed"]
              <= trial["seconds"], "Unexpected travel evidence")
        done = trace.observe(row)
    check(done and ocean.same_cell(eye.point(stopped["player"], 3), trace.treads[-1])
          and stopped["remaining"] == eye.remaining(stopped["player"], score["target"]),
          "Incomplete physical descent")
    for row, text in zip(rows[stop+1:-4], confirmations(trace.treads, course.seam), strict=True):
        check(row["event"] == "tread_check" and row["command"] == text, "Wrong tread query")
        ocean.verify_membership(text, row["chat"], eye.point(row["player"], 3), trace.treads[-1])
    return dict(score, **course.header, treads=trace.treads, descentSeconds=trace.last-score["seconds"])


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", nargs="?")
    parser.add_argument("--audit", type=Path)
    parser.add_argument("--agent-display", action="store_true")
    parser.add_argument("--seam", action="store_true", help="Require six dry treads across dirt and stone")
    parser.add_argument("--seconds", type=int, default=150)
    parser.set_defaults(seed=SEED, reach=True, max_error=0)
    args = parser.parse_args()
    if args.audit:
        eye.emit("verified", **audit_result(ocean.boat.read(args.audit), require_seam=args.seam))
        return
    check(args.version, "A pinned version is required")
    signal.signal(signal.SIGTERM, eye.interrupt)
    error = eye.run(args, trial_type=Seam if args.seam else Bank)
    eye.emit("passed", errorBlocks=error)


if __name__ == "__main__":
    try:
        main()
    except (Exception, KeyboardInterrupt) as exc:
        eye.emit("failed", reason=str(exc))
        sys.exit(1)
