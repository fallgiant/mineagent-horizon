"""Supplied, disposable natural boat drop trials. No item or motion injection.

python3 -B -u tools/qa/offshore_lab.py VERSION --agent-display --trials 4 --seconds 150

Default --require swim needs physical water entry. Use --require edge to
exercise a surface fetch that stays on dry ground. Only a verified pickup
with a clean shutdown may retry. Exhaustion exits nonzero. Each attempt
starts a separate game with its own time limit.
"""
import argparse
import math
import os
import signal
import sys

import boat_course as course
import eye_lab as eye
from field import check
from recovery_boat_lab import Pickup, RecoveryCourse


OUTCOME = {"swim": "offshore_recovered", "edge": "dry_edge_recovered"}


class OffshorePickup(Pickup):
    def __init__(self):
        super().__init__()
        self.stayed_dry = True
        self.edge = None
        self.fetch = self.anchor = self.drop = self.wet = self.observed = None

    def observe(self, row):
        landed = super().observe(row)
        b = row["boat"]
        trace = b.get("recoveryTrace") or {}
        tick = trace.get("surfaceFetchTick")
        if tick is None:
            check(self.fetch is None and b.get("recovery") not in ("surface_pickup", "returning_dry")
                  and not (b["phase"] == "Recover" and row["inWater"]),
                  "Missing or lost fetch tick")
            if landed:
                check("surfaceFetchTick" in trace, "Build lacks surface pickup telemetry")
            return landed
        anchor = eye.point(trace["anchor"], 3)
        launch = b["lastLaunch"]
        t = row["elapsed"]
        check(type(tick) is int and self.fetch in (None, tick)
              and self.course.crossed and self.ident == b["id"] == self.course.crossed["vehicleId"]
              and launch["tick"] == self.launch < launch["dismount"]["tick"] < trace["lastClickTick"] < tick
              and trace["hullGone"] is True and trace["clicks"] >= 8
              and course.far_bank(anchor) and self.anchor in (None, anchor)
              and row["vehicleObserved"] is True and row["vehicleId"] is None
              and row["vehicle"] is None and row["vehicleYaw"] is None
              and 12 <= row["health"] <= 20 and type(row["air"]) is int and row["air"] >= 240
              and (self.observed is None or t-self.observed <= 1.5),
              "Invalid fetch identity, timing or safety")
        self.fetch, self.anchor, self.observed = tick, anchor, t
        self.stayed_dry &= (row["inWater"] is False and row["onGround"] is True
                            and course.far_bank(row["player"]))
        if b["phase"] == "Recover":
            check(b["active"] is True and b["returning"] is False, "Inactive fetch")
            item = trace.get("nearbyItem")
            if item:
                ident = item["id"]
                x,y,z = eye.point(item["position"], 3)
                check(type(ident) is int and ident > 0 and ident != self.ident
                      and self.drop in (None, ident), "Changed drop")
                if (self.drop is None and row["oakBoats"] == 0 and abs(x-anchor[0]) <= .75
                        and 1.4 <= z-anchor[2] <= 3.1 and 168.35 <= y <= 170.8):
                    self.drop = ident
            x,y,z = eye.point(row["player"], 3)
            if (self.drop and row["inWater"] is True and row["onGround"] is False
                    and abs(x-anchor[0]) <= .3 and -97 <= z <= anchor[2]+3 and 168.25 <= y < 170):
                self.wet = t
            # The item can enter pickup range while the player's centre is
            # still above stone. Require a witnessed stock gain at the edge
            # before the controller issues its final collection receipt.
            if (self.drop and self.stayed_dry and b.get("recovery") == "returning_dry"
                    and row["oakBoats"] == 1 and item is None
                    and abs(x-anchor[0]) <= .3 and anchor[2] < z < -97):
                self.edge = t
        if landed:
            receipt = b["lastRecovery"]
            check(tick < receipt["tick"] <= tick+72 and math.dist(anchor, row["player"]) <= 1.5,
                  "Missing prompt dry return")
            check((self.wet is not None and self.wet < t)
                  or (self.stayed_dry and self.edge is not None and self.edge < t),
                  "No physical swim or observed dry edge pickup")
        return landed


def run(args):
    check(1 <= args.trials <= 8 and 30 <= args.seconds <= 240, "Invalid trial budget")
    required = OUTCOME[args.require]
    for attempt in range(1, args.trials+1):
        evidence = {}

        class OffshoreCourse(RecoveryCourse):
            proof_type = OffshorePickup
            recovery_interval = .04
            header = dict(RecoveryCourse.header, case="offshore_pickup", attempt=attempt, require=args.require)

            def measure(self, seconds, reach=False):
                error = super().measure(seconds, reach)
                evidence.update(surfaceFetchTick=self.proof.fetch, dropId=self.proof.drop,
                                waterSecondsFromStart=self.proof.wet, edgeSecondsFromStart=self.proof.edge)
                return error

        error = eye.run(args, trial_type=OffshoreCourse)
        # eye.run verifies shutdown and prediction after checking the pickup score.
        outcome = "dry_only"
        if evidence["surfaceFetchTick"] is not None:
            if evidence["waterSecondsFromStart"] is not None:
                outcome = OUTCOME["swim"]
            else:
                check(evidence["edgeSecondsFromStart"] is not None, "Missing dry edge evidence")
                outcome = OUTCOME["edge"]
        eye.emit("attempt", number=attempt, errorBlocks=error, supplied=True, creditsEligible=False,
                 outcome=outcome, require=args.require, **evidence)
        if outcome == required:
            return attempt
    raise RuntimeError(f"No verified {args.require} pickup within trial budget")


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--seconds", type=int, default=150)
    parser.add_argument("--trials", type=int, default=4)
    parser.add_argument("--require", choices=OUTCOME, default="swim")
    parser.add_argument("--agent-display", action="store_true")
    parser.set_defaults(seed=course.SEED, reach=True, max_error=32)
    signal.signal(signal.SIGTERM, eye.interrupt)
    try:
        args = parser.parse_args()
        attempts = run(args)
        eye.emit("verdict", passed=True, attempts=attempts, outcome=OUTCOME[args.require],
                 supplied=True, creditsEligible=False)
    except (Exception, KeyboardInterrupt) as exc:
        eye.emit("verdict", passed=False, reason=str(exc), supplied=True, creditsEligible=False)
        sys.exit(1)
