"""Short supplied shoreline fixture. Never an arrival at a stronghold or a credits run.

python3 -B -u tools/qa/boat_course.py VERSION --agent-display --seconds 150
Add --gather to require native oak harvest and boat crafting with no supplied boat.
The archived 990671 survey in docs/results/stronghold points north with a
westward component. Leave both sides open for autonomous eye triangulation.
"""
import argparse
import math
import os
import signal
import sys
import time

import boat_lab
import eye_lab as eye
from field import check

SEED = 990671
START = (7.5, 170, 1.5)
# Full floor and two solid layers before replacing their interior with
# sources. All commands are below the vanilla fill limit. No flowing edges.
FILLS = [f"fill -78 {y} -118 79 {y} 22 smooth_stone" for y in (167, 168, 169)] + [
    "fill -76 168 -97 77 169 -26 water"]
CHECKS = [f"execute if block {x} {y} {z} {block}" for x, y, z, block in (
    (7, 169, 1, "smooth_stone"), (0, 169, -25, "smooth_stone"),
    (-76, 169, -26, "water"), (77, 168, -97, "water"), (0, 167, -70, "smooth_stone"),
    (0, 169, -98, "smooth_stone"), (-77, 169, -60, "smooth_stone"),
    (78, 169, -60, "smooth_stone"))]


def far_bank(pos):
    x, y, z = eye.point(list(pos), 3)
    return -76 <= x < 78 and abs(y-170) < .05 and -118 <= z < -97


class Crossing:
    def __init__(self, case="supplied"):
        self.ride = boat_lab.Evidence(case)
        self.crossed = None
        self.dry_since = None

    def observe(self, row):
        self.ride.observe(row)
        x, y, z = row["player"]
        t = row["elapsed"]
        boat = row["boat"]
        if self.ride.last:
            self.dry_since = None
            if (not -76 <= x < 78 or not -97 <= z < -25 or not 168 <= y < 172
                    or row["vehicle"].removeprefix("minecraft:") != "oak_boat"):
                self.ride.last = None
                return False
            t0, (_, z0) = self.ride.first
            if (z0 >= -35 and z0-z >= 60 and self.ride.steps >= 6 and t-t0 >= 4):
                self.crossed = dict(vehicleId=row["vehicleId"], northBlocks=z0-z,
                                    seconds=t-t0, movingIntervals=self.ride.steps)
        dry = (self.crossed and boat["id"] == self.crossed["vehicleId"]
               and boat["phase"] == "Idle" and boat["outcome"] == "landed"
               and boat["active"] is False and boat["returning"] is False
               and row["vehicleObserved"] is True and row["vehicle"] is None
               and row["vehicleId"] is None and row["inWater"] is False
               and row["onGround"] is True and far_bank(row["player"]))
        if not dry:
            self.dry_since = None
        elif self.dry_since is None or t-self.dry_since > 1.5:
            self.dry_since = t
        else:
            return t-self.dry_since >= .2
        return False


class Landed(Exception):
    """Exit the inherited reach loop through its unconditional cancellation."""


class Course(boat_lab.trial_type("supplied")):
    header = dict(boat_lab.trial_type("supplied").header, fixture="shoreline", laneBlocks=72)

    fills = FILLS
    checks = CHECKS

    def setup(self):
        check(self.seed == SEED, "Wrong course seed")
        super().setup()
        # Hold the player in spectator mode over the center while the
        # integrated server loads the far bank. No commands during play.
        for text in ("gamemode spectator @s", "tp @s 0.5 173 -48.5"):
            self.guard()
            self.control("command", text)
        self.control("wait", 40)
        for text in self.fills:
            check(self.guard()["gamemode"] == "spectator", "Lost setup mode")
            chat = self.control("command", text, timeout=60)["chat"]
            check(chat and "Successfully filled" in chat[-1], (text, chat))
        for text in self.checks:
            self.guard()
            check(self.control("command", text)["chat"][-1:] == ["Test passed"], text)
        for text in ("tp @s 7.5 170 1.5 180 0", "gamemode survival @s"):
            self.guard()
            self.control("command", text)
        self.control("wait", 20)
        self.origin = eye.verified_player(self.guard())
        check(math.dist(self.origin, START) < .1, "Wrong starting bank")
        inventory = self.control("inventory")
        check(inventory["carried"] is None and
              {k.removeprefix("minecraft:"): v for k, v in inventory["counts"].items()} == self.kit,
              "Starting kit changed")
        eye.emit("basin", origin=self.origin, fills=self.fills, checked=self.checks, epoch=self.epoch)

    def reach(self, target, start, seconds, cursors):
        check(all(v % 16 == 0 for v in target), "Expected a predicted chunk corner")
        crossing = Crossing(self.header["case"])
        audit_at = start
        while time.monotonic()-start < seconds:
            now = time.monotonic()
            if now >= audit_at:
                check(self.guard()["gamemode"] == "survival", "Left survival")
                self.audit(cursors)
                audit_at = now + 1
            state = self.native("game.get_state", entities=False)
            status = self.native("agent.campaign_status")
            bridge = self.native("mineagent.bridge_status")
            check(bridge["instance"] == state["instance"] == eye.NAME and bridge["epoch"] == self.epoch
                  and bridge["inWorld"] and state["inWorld"] and state["dimension"] == eye.OVERWORLD
                  and not state["creative"] and not state["dead"] and state["health"] > 0
                  and status["active"] is True and not status.get("creativeSeen")
                  and not status.get("respawns"), "Invalid crossing session")
            a = bridge["adapter"]
            elapsed = time.monotonic()-start
            row = dict(elapsed=elapsed, player=state["position"], health=state["health"],
                       onGround=state["onGround"], inWater="water=false" not in a["motion"].split(),
                       boat=status["boat"], phase=status.get("phase"), navigation=state["navigation"],
                       **{k: a[k] for k in ("vehicleObserved", "vehicle", "vehicleId", "vehicleYaw")})
            if self.header["case"] == "gather":
                row["supplies"] = {item: sum(stack["count"] for stack in state["inventory"]
                    if stack["item"].removeprefix("minecraft:") == item)
                    for item in ("oak_log", "oak_planks", "crafting_table", "oak_boat")}
                row["cursor"] = state["cursor"]
                if self.mount_cursor is None and a["vehicleId"] is not None:
                    self.mount_cursor = state["cursor"]
            eye.emit("lane", **row)
            if crossing.observe(row):
                observed = eye.verified_player(self.guard())
                check(far_bank(observed) and time.monotonic()-start <= seconds, "Unverified far bank")
                self.landing = (cursors, target, observed, crossing.crossed, elapsed)
                raise Landed
            time.sleep(.2)
        raise RuntimeError("No sustained crossing and dry landing within trial budget")

    def measure(self, seconds, reach=False):
        check(reach, "Course requires travel")
        try:
            super().measure(seconds, reach=True)
        except Landed:
            cursors, target, observed, crossing, elapsed = self.landing
        else:
            raise RuntimeError("Missing course evidence")
        # EyeLab has cancelled in its finally block. Check the final input
        # cursors and ownership before any server query.
        self.audit(cursors)
        eye.verify_save(self.game, self.seed)
        check(self.native("agent.campaign_status")["active"] is False, "Campaign still active")
        stopped = eye.verified_player(self.guard())
        check(far_bank(stopped), "Left far bank before stop")
        self.audit(cursors)
        eye.emit("stopped", trace=cursors, player=stopped, observed=observed,
                 crossing=crossing, arrivalSeconds=elapsed)
        for text, expected in [
                ("execute if block ~ ~-1 ~ smooth_stone", "Test passed"),
                ("execute if entity @s[x=-76,y=170,z=-118,dx=153,dy=1,dz=20]", "Test passed. Count: 1")]:
            reply = self.control("command", text)
            eye.emit("bank_check", command=text, chat=reply["chat"])
            check(reply["chat"][-1:] == [expected], "Server rejected far bank")
        if self.header["case"] == "gather":
            self.verify_harvest()
        text = eye.locate_command(self.origin)
        chat = self.control("command", text, timeout=120)["chat"]
        actual = eye.reference(chat, self.origin)
        error = math.dist(target, actual)
        eye.emit("score", command=text, chat=chat, target=target, reference=actual, errorBlocks=error,
                 provisional=True, crossing=crossing, arrivalSeconds=elapsed)
        return error


# The first supplied run reached the shore around x=53. Leave the launch
# approach and eye trajectory clear. Mirror the grove for westward baselines.
TREES = [(59, -17), (48, -19), (-44, -17), (-33, -19)]


def oak(x, z):
    # A five-block trunk rooted in grass with a broad lower crown and tapered top.
    return [f"fill {x-1} 169 {z-1} {x+1} 169 {z+1} grass_block",
            f"fill {x-2} 173 {z-2} {x+2} 174 {z+2} oak_leaves[persistent=true]",
            f"fill {x-1} 175 {z-1} {x+1} 175 {z+1} oak_leaves[persistent=true]",
            f"fill {x} 170 {z} {x} 174 {z} oak_log"]


class GatherCourse(Course):
    kit = dict(eye.KIT)
    policy = dict(eye.Trial.policy, freshWorld=True, allowPlace=True, allowBreak=True)
    header = dict(Course.header, case="gather", campaign=policy)
    fills = FILLS + [text for x, z in TREES for text in oak(x, z)]
    checks = CHECKS + [f"execute if block {x} {y} {z} {block}" for x, z in TREES
                       for y, block in ((170, "oak_log"), (174, "oak_log"), (175, "oak_leaves"))]

    def setup(self):
        super().setup()
        self.guard()
        reply = self.control("command", "scoreboard objectives add bclogs minecraft.picked_up:minecraft.oak_log")
        check(reply["chat"] and "Created" in reply["chat"][-1], "Cannot observe log pickups")
        self.guard()
        self.control("command", "scoreboard players set @s bclogs 0")
        self.begin_cursor = self.native("mineagent.bridge_status")["cursor"]
        self.mount_cursor = None

    def verify_harvest(self):
        # Read the authoritative counter after the final command and input
        # audit. The workshop receipt survives even a very short crafting job.
        text = "execute if score @s bclogs matches 3.."
        reply = self.control("command", text)
        eye.emit("harvest", command=text, chat=reply["chat"])
        check(reply["chat"][-1:] == ["Test passed"], "Missing three collected oak logs")
        check(type(self.mount_cursor) is int and self.mount_cursor > self.begin_cursor,
              "No pre-mount event interval")
        cursor = self.begin_cursor
        while cursor < self.mount_cursor:
            reply = self.native("agent.wait", after=cursor, all=True, limit=min(128, self.mount_cursor-cursor))
            check(reply["epoch"] == self.epoch and reply["truncated"] is False
                  and reply["events"], "Missing workshop history")
            for event in reply["events"]:
                cursor += 1
                check(event["id"] == cursor <= self.mount_cursor, "Discontinuous workshop history")
                if event["type"] != "crafting_completed":
                    continue
                for item in event["data"]["completed"]:
                    if (item["item"].removeprefix("minecraft:") == "oak_boat"
                            and type(item["verifiedGain"]) is int and item["verifiedGain"] == 1):
                        eye.emit("boat_crafted", receipt=event, beforeMount=self.mount_cursor)
                        return
        raise RuntimeError("No verified oak boat craft before boarding")


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--seconds", default=150, type=int)
    parser.add_argument("--agent-display", action="store_true")
    parser.add_argument("--gather", action="store_true")
    parser.set_defaults(seed=SEED, reach=True, max_error=32)
    signal.signal(signal.SIGTERM, eye.interrupt)
    args = parser.parse_args()
    error = eye.run(args, trial_type=GatherCourse if args.gather else Course)
    outcome = "gathered_far_bank_landed" if args.gather else "far_bank_landed"
    eye.emit("verdict", passed=True, outcome=outcome, supplied=True, creditsEligible=False, errorBlocks=error)


if __name__ == "__main__":
    try:
        main()
    except (Exception, KeyboardInterrupt) as exc:
        eye.emit("verdict", passed=False, outcome="incomplete", reason=str(exc),
                 supplied=True, creditsEligible=False)
        sys.exit(1)
