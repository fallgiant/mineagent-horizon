"""Supplied, disposable Nether fortress escape replay. Never a credits run.

eval "$(agentdesk env)"
MINEAGENT_QA_TPS=100 MINEAGENT_QA_INCIDENTS="$HOME/.cache/horizon-mineagent/terrace-incidents" \
python3 -B tools/qa/bounded.py --mib 2336 --seconds 300 -- python3 -B -u tools/qa/fortress_terrace_lab.py VERSION

The default cross-section is translated from an observed Nether shelf. The
approach, width, shell and kit are supplied. Also try --mirror or --case tunnel.
Only a native credits goal is handed over, without a route, targets or edits.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import math
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

from fortress_patrol_lab import KIT, POLICY
from field_lab import NAME, lab
from nether_arrival_lab import Arrival, NETHER, OVER, Y, audit, check, emit, field, mq, session
from qa_speed import accelerate
from stair_escape_lab import run

# The player needs a real walk before a second pass. The controller has
# no prior visits or pending treads and can choose any of nine lanes.
START, LEFT, RIGHT, HALF = -26, -29, 14, 4
CASES = ("terrace", "tunnel")
GOAL = dict(POLICY, seconds=180)


def top(case, x):
    if case == "tunnel":
        return 4 if 1 <= x <= 7 else -1
    check(case == "terrace", "Unknown course")
    return -1 if x <= 6 else -2 if x == 7 else -8 if x == 8 else -9


def layers(case):
    # The interior is otherwise air, with no preexisting tunnel or ramp.
    yield LEFT, RIGHT, -9
    if case == "terrace":
        yield LEFT, 8, -8
        yield LEFT, 7, -2
        yield LEFT, 6, -1
    else:
        yield LEFT, RIGHT, -1
        yield 1, 7, 4


def geometry(case, sign):
    check(sign in (-1, 1) and case in CASES, "Unknown orientation or course")
    lo, hi = sorted(((LEFT-1)*sign, (RIGHT+1)*sign))
    yield f"fill {lo} {Y-10} {-HALF-1} {hi} {Y+6} {HALF+1} blackstone hollow"
    for a, b, height in layers(case):
        x0, x1 = sorted((a*sign, b*sign))
        yield f"fill {x0} {Y-9} {-HALF} {x1} {Y+height} {HALF} netherrack"
    yield f"fill {lo+1} {Y+5} {-HALF} {hi-1} {Y+5} {HALF} shroomlight"


def expected(case):
    return {(x, h, z) for x in range(LEFT, RIGHT+1)
            for h in range(-9, top(case, x)+1) for z in range(-HALF, HALF+1)}


def terrain(sign):
    # Keep each read below 2,000 cells. Check for duplicate or substituted
    # cells instead of treating every non-air block as intact rock.
    result = set()
    for a in range(LEFT, RIGHT+1, 14):
        b = min(a+13, RIGHT)
        x0, x1 = sorted((a*sign, b*sign))
        for x, y, z, block in mq.ctl("blocks", x0, Y-9, -HALF, x1, Y+4, HALF)["blocks"]:
            point = (sign*x, y-Y, z)
            check(block.removeprefix("minecraft:") == "netherrack" and point not in result
                  and a <= sign*x <= b and -9 <= y-Y <= 4 and abs(z) <= HALF,
                  ("Unexpected terrain", point, block))
            result.add(point)
    return result


def channel(case, z):
    if case == "tunnel":
        return {(x, h, z) for x in range(1, 8) for h in (0, 1)}
    # Three cells on every underground tread so that the reverse jump
    # has headroom. Do not count air above the rim as an excavation.
    return {(x, h, z) for x in range(1, 9)
            for h in range(-x, min(-x+2, top(case, x))+1)}


def local(row, sign):
    x, y, z = map(math.floor, row["pos"])
    return sign*x, y-Y, z


def reached(row, case, sign):
    x, h, _ = local(row, sign)
    return row["ground"] and (x >= 9 and h == -8 if case == "terrace" else x >= 8 and h == 0)


def verify(case, sign, rows, final):
    intact = expected(case)
    missing = intact-final
    lanes = [z for z in range(-HALF, HALF+1) if missing == channel(case, z)]
    check(len(lanes) == 1 and final <= intact, ("Unexpected excavation", len(missing), sorted(missing)[:24]))
    lane = lanes[0]
    first = rows[0]
    check(first["ground"] and math.dist(first["pos"], [sign*START+.5, Y, .5]) < .12,
          "Wrong starting point")
    prev = first
    treads = set()
    survey = cut = None
    for row in rows:
        x, h, z = local(row, sign)
        dt = row["tick"]-prev["tick"]
        game_dt = row["gameTick"]-prev["gameTick"]
        check(0 <= dt <= 25 and 0 <= game_dt <= 25,
              ("Sampling gap", prev["tick"], row["tick"], prev["gameTick"], row["gameTick"]))
        check(math.dist(row["pos"], prev["pos"]) <= .95+.5*game_dt
              and LEFT <= x <= RIGHT and abs(z) <= HALF and -8 <= h <= 1,
              ("Discontinuous or out-of-bounds movement", prev["pos"], row["pos"], game_dt))
        check(row["health"] == 20 and row["air"] == 300 and not row["combat"],
              "Damage, suffocation or combat")
        if row["kind"] == "fortress" and row["action"] == "baritone.goto":
            if row["strategy"] == "nether_egress":
                if cut is None:
                    cut = row["tick"]
            elif survey is None:
                survey = row["tick"]
        if row["ground"]:
            # The player's centre can cross a block boundary while a
            # shoulder of the collision box still rests on the old ledge.
            px, _, pz = row["pos"]
            check(any((sign*math.floor(px+dx), h-1, math.floor(pz+dz)) in intact
                      for dx in (-.3, .3) for dz in (-.3, .3)), "Missing original footing")
            if 1 <= x <= (8 if case == "terrace" else 7) and z == lane:
                if h == (-x if case == "terrace" else 0):
                    treads.add(x)
        prev = row
    ticks = rows[-1]["tick"]-first["tick"]
    check(survey is not None and cut is not None and survey < cut < rows[-1]["tick"]
          and 0 < ticks <= GOAL["seconds"]*20 and reached(rows[-1], case, sign),
          "Missing native fortress survey, excavation or lower landing")
    check(len(treads) >= 4, ("Insufficient observed treads", sorted(treads)))
    return dict(case=case, mirror=sign < 0, lane=lane, blocksRemoved=len(missing),
                maxTickGap=max(max(b[k]-a[k] for k in ("tick", "gameTick")) for a,b in zip(rows, rows[1:])),
                observedTreads=sorted(treads), ticks=ticks, firstCutOrderTick=cut, end=rows[-1]["pos"])


class Terrace(Arrival):
    def prepare(self, case):
        session(self.proc, self.epoch)
        field.reset()
        self.command("gamerule minecraft:spawn_mobs false", OVER)
        self.command("gamemode spectator @s", OVER)
        self.transfer(OVER, NETHER, f"0.5 {Y} 0.5")
        for cmd in (*geometry(case, self.sign), "kill @e[type=item,distance=..60]",
                    f"tp @s {self.sign*START+.5} {Y} 0.5 {-90*self.sign} 0",
                    "gamemode survival @s", "clear @s", "effect clear @s"):
            self.command(cmd, NETHER)
        for slot, stack in KIT.items():
            self.command(f"item replace entity @s {slot} with {stack}", NETHER)
            item, *count = stack.split()
            self.command(f"execute if items entity @s {slot} {item}", NETHER,
                         f"Test passed. Count: {count[0] if count else 1}")
        self.command("difficulty normal", NETHER)
        self.command("difficulty", NETHER, "The difficulty is Normal")
        field.ticks(10)
        check(terrain(self.sign) == expected(case), "Invalid initial terrain")
        hint = mq.call("agent.progression", **dict(GOAL, goal="dragon", pinnedGather=True, creditsRun=True))
        check(hint["next"]["kind"] == "fortress", ("Unexpected opening goal", hint["next"]))

    def snapshot(self, active, pool):
        # At 100 TPS four consecutive horizon-ctl processes could span
        # 29 ticks. Overlap passive reads only. Native calls stay serial.
        check(not self.cancelled() and lab.owns_control(self.proc, NAME), "Lost disposable client")
        state = pool.submit(mq.ctl, "state")
        info = pool.submit(mq.ctl, "status")
        bridge = mq.call("mineagent.bridge_status")
        game = mq.call("game.get_state", entities=False)
        status = mq.call("agent.campaign_status")
        host, server = state.result(), info.result()["server"]
        check(host["world"] == "FleetLab" and server["address"] == "local"
              and server["players"] == [server["name"]] == [bridge["player"]] == ["CourseQA2"]
              and bridge["instance"] == game["instance"] == NAME and bridge["epoch"] == self.epoch
              and bridge["inWorld"] and host["dimension"] == server["dimension"] == NETHER,
              "Unexpected world, dimension, player or bridge")
        check(game["dimension"] == NETHER and game["inWorld"] and not game["dead"]
              and host["gamemode"] == "survival" and not game["creative"] and not host["paused"]
              and not host["player"]["effects"] and status["active"] is active
              and (not active or not status["creativeSeen"] and status["respawns"] == 0),
              "Lost solo survival run")
        last = status.get("lastResult") or {}
        return dict(tick=host["ticks"], gameTick=game["tick"], pos=game["position"], ground=game["onGround"],
                    health=game["health"], air=game["air"], combat=game["combat"] != "idle",
                    kind=(last.get("next") or {}).get("kind"), phase=status.get("phase"),
                    action=last.get("action"), strategy=last.get("strategy"))

    def execute(self, case):
        self.prepare(case)
        speed = accelerate(mq.call) or dict(rate=20, multiplier=1)
        with ThreadPoolExecutor(max_workers=4) as pool:
            return self.measure(case, speed, pool)

    def measure(self, case, speed, pool):
        cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
        transitions = []
        self.playing = True
        rows = [self.snapshot(False, pool)]
        emit("fixture", case=case, mirror=self.sign < 0, policy=GOAL, speed=speed, kit=KIT, **rows[0])
        start = time.monotonic()
        check(mq.call("agent.campaign_start", **GOAL)["active"], "Campaign refused")
        while time.monotonic()-start < GOAL["seconds"]:
            # Each worker owns its stream's cursor. Join both before
            # accepting a sample or issuing any further campaign action.
            pages = [{key: value} for key, value in cursors.items()]
            reads = [pool.submit(audit, page, transitions, itinerary=()) for page in pages]
            row = self.snapshot(True, pool)
            for page, read in zip(pages, reads):
                read.result()
                cursors.update(page)
            rows.append(row)
            emit("sample", **row)
            if reached(row, case, self.sign):
                break
            check(row["tick"]-rows[0]["tick"] < GOAL["seconds"]*20, "Game-time budget exhausted")
            time.sleep(.04/speed["multiplier"])
        elapsed = time.monotonic()-start
        check(not mq.call("agent.campaign_cancel")["active"], "Campaign remained active")
        self.snapshot(False, pool)
        final = terrain(self.sign)
        audit(cursors, transitions, itinerary=())
        proof = verify(case, self.sign, rows, final)
        self.playing = False
        self.cleanup()
        return dict(proof, speed=speed, seconds=round(elapsed, 3),
                    observedTPS=round(proof["ticks"]/elapsed, 2))


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=CASES, default="terrace")
    parser.add_argument("--mirror", action="store_true")
    args = parser.parse_args()
    interrupted = False

    def cancel(*_):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        def trial(*params):
            return Terrace(*params, -1 if args.mirror else 1).execute(args.case)
        print(json.dumps(run(args.version, lambda: interrupted, scenario=trial)), flush=True)
    except Exception as exc:
        emit("verdict", case=args.case, mirror=args.mirror, passed=False, reason=str(exc))
        sys.exit(1)
