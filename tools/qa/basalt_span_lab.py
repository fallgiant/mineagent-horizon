"""Supplied active-gate replay with an elevated eastern shore. No credits.

python3 -B tools/qa/isolated_lane.py --mib 2030 --seconds 600 -- \
    python3 -B -u tools/qa/basalt_span_lab.py VERSION

Geometry is known only to the referee. An unchanged credits policy chooses
the route. Require the final verdict emitted after clean disposable shutdown.
"""
import argparse
from collections import Counter
import math
import os
import signal
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-4"

import basalt_gate_lab as gate
from bastion_checkpoint_lab import report, run_cases
from field import check, counts
import mq
from nether_arrival_lab import POLICY, audit
from nether_field import NETHER

SHORE = (9, 32, -9, 15, 39, 5)
BOUND = (-3, 31, -3, 11, 42, 1)
# First step south of the pillar exists. Two clockwise turns finish
# beside its east face. Every later tread and bridge support starts empty.
RING = ((-2, -1), (-3, -1), (-3, -2), (-3, -3),
        (-2, -3), (-1, -3), (-1, -2), (-1, -1))
STAIR = tuple((x, 32 + i//2, z) for i, (x, z) in enumerate((RING*2)[:-1]))
SPAN = tuple((x, 39, -2) for x in range(SHORE[0]))
BUILT = STAIR[1:] + SPAN
BLOCKS = {"cobblestone", "cobbled_deepslate", "dirt", "andesite", "granite", "diorite"}


def original():
    a, b, c, d, e, f = BOUND
    cells = {p: v for p, v in gate.EXPECTED.items()
             if a <= p[0] <= d and b <= p[1] <= e and c <= p[2] <= f}
    for x in range(8, d+1):
        for z in range(c, f+1):
            cells[x, 31, z] = gate.LAVA
            if x >= SHORE[0]:
                for y in range(32, 40):
                    cells[x, y, z] = "netherrack"
    return cells


ORIGINAL = original()


def receipts(cells):
    """Every observed edit must extend the supported prefix, never skip a gap."""
    check(all(cells.get(p) == v for p, v in ORIGINAL.items()), "Gate, footing, sea or shore changed")
    added = cells.keys() - ORIGINAL.keys()
    check(added == set(BUILT[:len(added)]), ("Unexpected construction", sorted(added)))
    materials = [cells[p] for p in BUILT[:len(added)]]
    check(set(materials) <= BLOCKS, "Not ordinary carried scaffold")
    return materials


def read_blocks():
    raw = mq.ctl("blocks", *BOUND)["blocks"]
    cells = {tuple(r[:3]): r[3].removeprefix("minecraft:") for r in raw}
    check(len(raw) == len(cells), "Duplicate terrain samples")
    return receipts(cells)


def landed(row):
    x, y, z = row["pos"]
    return (row["ground"] and abs(y-40) <= .02 and 10 <= x < 15 and -8 <= z < 5)


def validate(row, previous):
    x, y, z = row["pos"]
    check(all(map(math.isfinite, (x, y, z, row["seconds"]))) and 31.99 <= y <= 41.3
          and row["dim"] == NETHER and row["hp"] == 20 and not row["unsafe"],
          "Damage, transit, unsafe footing or invalid telemetry")
    check(set(row["supports"]) <= BLOCKS and len(row["supports"]) <= len(BUILT), "Invalid receipt")
    if previous is None:
        check(row["ground"] and (math.floor(x), math.floor(y), math.floor(z)) == (0, 32, 0)
              and not row["supports"], "Missing unsolved active gate start")
        return
    dt = row["tick"] - previous["tick"]
    check(0 <= dt <= 12 and row["seconds"] >= previous["seconds"], "Lost movement trace")
    check(math.dist(row["pos"], previous["pos"]) <= .65 * dt + 1., "Discontinuous movement")
    check(row["supports"][:len(previous["supports"])] == previous["supports"],
          "Scaffold removed or changed")
    if 33 < y < 39.99:
        check(-3.35 <= x <= .35 and -3.35 <= z <= .35, "Climbed outside the pillar")
    if 1 <= x < SHORE[0]:
        check(abs(y-40) <= .03 and -2.31 <= z <= -.69, "Left the high span")


def verify(rows, before, after):
    check(rows, "No trial")
    previous = staged = summit = crossed = since = None
    levels = set()
    for row in rows:
        validate(row, previous)
        x, y, z = row["pos"]
        t = row["tick"]
        if staged is None and gate.landed(row):
            staged = t
        if staged is not None and -3.31 <= x <= .31 and -3.31 <= z <= .31:
            if 33 <= y < 40:
                levels.add(math.floor(y))
            if (summit is None and row["ground"] and abs(y-40) <= .02 and -1 <= x < 0
                    and -2 <= z < -1 and len(row["supports"]) >= len(STAIR)-1):
                summit = t
        if (summit is not None and crossed is None and row["ground"] and 3 <= x < 7
                and len(row["supports"]) >= len(STAIR) + math.floor(x)):
            crossed = t
        since = (t if since is None else since) if landed(row) else None
        previous = row
    check(len(levels) >= 6 and None not in (staged, summit, crossed, since)
          and staged < summit < crossed < since and rows[-1]["tick"] - since >= 8,
          ("Missing climb, crossing or sustained mainland landing", staged, sorted(levels),
           summit, crossed, since))
    spent = Counter(rows[-1]["supports"])
    check(sum(spent.values()) == len(BUILT)
          and all(before.get(k, 0)-after.get(k, 0) == spent[k] for k in BLOCKS),
          "Construction does not reconcile with inventory")
    start = rows[0]["tick"]
    return dict(stagingTicks=staged-start, climbTicks=summit-staged, spanTicks=since-summit,
                settledTicks=rows[-1]["tick"]-since, landing=rows[-1]["pos"],
                placed=dict(spent), seconds=rows[-1]["seconds"])


class BasaltSpan(gate.BasaltGate):
    def prepare_shore(self):
        self.command("fill " + " ".join(map(str, SHORE)) + " netherrack", NETHER)

    def setup(self):
        super().setup()
        check(not read_blocks(), "Prebuilt route")
        self.before = counts()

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
            check(host["gamemode"] == "survival" and not game["dead"] and not game.get("creative")
                  and not status.get("creativeSeen") and not status.get("respawns"), "Unsafe play")
            audit(cursors, [], itinerary=())
            row = dict(tick=host["ticks"], dim=game["dimension"], hp=game["health"],
                       ground=game["onGround"], pos=game["position"], phase=status.get("phase"),
                       unsafe=bool(game.get("inLava") or game.get("onFire")),
                       strategy=(status.get("lastResult") or {}).get("strategy"),
                       navigation=game.get("navigation"), supports=read_blocks(),
                       seconds=round(time.monotonic()-start, 3))
            report("sample", **row)
            validate(row, rows[-1] if rows else None)
            if not rows:
                check(not status["active"], "Busy checkpoint")
                policy = dict(POLICY, allowPlace=True, seconds=seconds+10)
                check(mq.call("agent.campaign_start", **policy)["active"], "Campaign refused")
            else:
                check(status["active"], "Premature campaign end")
            rows.append(row)
            since = (row["tick"] if since is None else since) if landed(row) else None
            if since is not None and row["tick"] - since >= 8:
                break
            time.sleep(.03)
        check(not mq.call("agent.campaign_cancel")["active"], "Cancellation failed")
        self.guard(NETHER)
        after = counts()
        check(rows and read_blocks() == rows[-1]["supports"], "Unconfirmed final route")
        audit(cursors, [], itinerary=())
        self.playing = False
        metrics = verify(rows, self.before, after)
        self.command(f"execute if score @s {self.stats['hurt']} matches 0", NETHER, "Test passed")
        self.command("execute if entity @s[x=10,y=40,z=-8,dx=4,dy=1,dz=12]"
                     " if block ~ ~-1 ~ netherrack if block ~ ~ ~ air if block ~ ~1 ~ air",
                     NETHER, "Test passed")
        # Validate each support independently on the server after handoff.
        observed = list(zip(BUILT, rows[-1]["supports"], strict=True))
        observed.extend((p, v) for p, v in ORIGINAL.items() if v == gate.PORTAL)
        for i in range(0, len(observed), 5):
            conditions = " ".join(f"if block {x} {y} {z} {name}"
                                  for (x, y, z), name in observed[i:i+5])
            self.command("execute " + conditions, NETHER, "Test passed")
        self.metrics = dict(case=self.case, **metrics)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--seconds", type=int, default=180)
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    run_cases(args.version, ["basalt_span"], 0, args.seconds, False, lambda: interrupted, BasaltSpan)
