"""Disposable supplied survival travel benchmark. Never a credits result.

python3 -B -u tools/qa/boat_lab.py VERSION --case supplied --agent-display > supplied.jsonl
Repeat with --case gather and --case swim, then --audit FILE for each.
Compare completed routes with --compare swim.jsonl supplied.jsonl or --compare swim.jsonl gather.jsonl.
The total includes natural movement, provisioning, steering and landing delays.
"""
import argparse
import json
import math
import os
from pathlib import Path
import signal
import sys

import eye_lab as eye
from field import check

HULLS = {wood + "_boat" for wood in ("oak", "spruce", "birch", "jungle", "acacia", "dark_oak",
                                      "mangrove", "cherry", "pale_oak")} | {"bamboo_raft"}
CASES = ("supplied", "gather", "swim")


def command(target):
    x, z = target
    return f"execute positioned {int(x)} ~ {int(z)} if entity @s[distance=..{eye.RADIUS}]"


class Evidence:
    """Score one contiguous stretch. Mount changes and telemetry gaps break the chain."""
    def __init__(self, case):
        self.case = case
        self.first = self.last = self.best = None
        self.steps = 0

    def observe(self, row):
        t = row["elapsed"]
        pos = eye.point(row["player"], 3)[::2]
        boat = row["boat"]
        vehicle = row["vehicle"]
        ident = row["vehicleId"]
        check(type(t) in (int, float) and math.isfinite(t) and t >= 0, "Invalid sample time")
        if self.case == "swim":
            check(vehicle is None and ident is None and boat["active"] is False, "Mounted swim control")
            valid = row["vehicleObserved"] is True and row["inWater"] is True
        else:
            yaw = row["vehicleYaw"]
            valid = (boat["phase"] == "Sail" and boat["active"] is True
                     and boat["outcome"] == "crossing" and boat["returning"] is False
                     and row["vehicleObserved"] is True and type(ident) is int and ident > 0
                     and type(boat["id"]) is int and boat["id"] == ident
                     and type(yaw) in (int, float) and math.isfinite(yaw)
                     and isinstance(vehicle, str) and vehicle.removeprefix("minecraft:") in HULLS
                     and (self.case != "gather" or (type(boat["gatheredRequests"]) is int
                          and boat["gatheredRequests"] > 0)))
        if not valid:
            self.last = None
            return
        if (not self.last or (ident, vehicle) != self.last[2:]
                or not 0 < t - self.last[0] <= 1.5):
            self.first, self.steps = (t, pos), 0
        elif math.dist(pos, self.last[1]) >= .25:
            self.steps += 1
        self.last = (t, pos, ident, vehicle)
        span = t - self.first[0]
        displacement = math.dist(pos, self.first[1])
        if (self.steps >= 3 and span >= 2 and displacement >= 12
                and (not self.best or displacement > self.best["blocks"])):
            self.best = dict(blocks=displacement, seconds=span, movingIntervals=self.steps,
                             vehicleId=ident, vehicle=vehicle)

    def result(self):
        check(self.best, f"No sustained {self.case} crossing")
        return self.best


def trial_type(case):
    check(case in CASES, "Unknown crossing policy")

    class WaterTrial(eye.Trial):
        kit = dict(eye.KIT, **({"oak_boat": 1} if case == "supplied" else {}))
        policy = dict(eye.Trial.policy, allowPlace=case != "swim")
        if case == "gather":
            policy.update(freshWorld=True, allowBreak=True)
        header = dict(case=case, campaign=policy, supplied=True, creditsEligible=False)

        def __init__(self, *args):
            super().__init__(*args)
            self.evidence = Evidence(case)
            self.next_sample = 0

        def travel_sample(self, state, status, elapsed):
            if elapsed < self.next_sample:
                return
            self.next_sample = elapsed + .4
            bridge = self.native("mineagent.bridge_status")
            check(bridge["instance"] == eye.NAME and bridge["epoch"] == self.epoch
                  and bridge["inWorld"] is True, "Lost vehicle observation session")
            adapter = bridge["adapter"]
            water = "water=true" in adapter["motion"].split()
            fields = dict(elapsed=elapsed, player=state["position"], boat=status["boat"], inWater=water,
                          **{k: adapter[k] for k in ("vehicleObserved", "vehicle", "vehicleId", "vehicleYaw")})
            eye.emit("water", **fields)
            self.evidence.observe(fields)

        def after_stop(self, target):
            text = command(target)
            chat = self.control("command", text)["chat"]
            eye.emit("arrival_check", command=text, chat=chat, crossing=self.evidence.best)
            check(chat[-1:] == ["Test passed. Count: 1"], "Server did not confirm arrival")
            self.evidence.result()

    return WaterTrial


def audit_result(rows):
    trial = rows[0]
    case = trial["case"]
    cls = trial_type(case)
    check(trial.get("reach") is True and all(trial[k] == v for k, v in cls.header.items()),
          "Wrong trial policy")
    evidence = Evidence(case)
    base = []
    frozen = last = arrival = None
    for row in rows:
        event = row["event"]
        if event == "water":
            check(frozen and not arrival and last <= row["elapsed"] <= trial["seconds"],
                  "Invalid water sample ordering")
            evidence.observe(row)
            last = row["elapsed"]
            continue
        if event == "frozen":
            frozen = row
            last = row["elapsed"]
        if event in ("travel", "arrived"):
            check(frozen and last <= row["elapsed"], "Reordered travel")
            last = row["elapsed"]
            if event == "arrived":
                arrival = row
        if event == "arrival_check":
            check(arrival and base[-1]["event"] == "stopped" and row is rows[-5]
                  and row["command"] == command(frozen["target"])
                  and row["chat"][-1:] == ["Test passed. Count: 1"]
                  and row["crossing"] == evidence.result(), "Invalid server arrival evidence")
            continue
        base.append(row)
    check(rows[-5]["event"] == "arrival_check", "Missing server check")
    score = eye.audit_result(base, kit=cls.kit)
    return dict(score, case=case, crossing=evidence.result(),
                travelSeconds=score["arrivalSeconds"] - score["seconds"])


def compare(swim, boat):
    baseline, candidate = audit_result(swim), audit_result(boat)
    check(baseline["case"] == "swim" and candidate["case"] in ("supplied", "gather")
          and all(baseline[k] == candidate[k] for k in ("version", "seed", "target", "reference"))
          and all(swim[0][k] == boat[0][k] for k in ("seconds", "maxError")), "Unmatched courses")
    return dict(swim=baseline, boat=candidate,
                totalSecondsSaved=baseline["arrivalSeconds"] - candidate["arrivalSeconds"],
                travelSecondsSaved=baseline["travelSeconds"] - candidate["travelSeconds"])


def read(path):
    with path.open() as records:
        return [json.loads(line) for line in records]


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", nargs="?")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--case", choices=CASES)
    mode.add_argument("--audit", type=Path)
    mode.add_argument("--compare", nargs=2, type=Path, metavar=("SWIM", "BOAT"))
    parser.add_argument("--seed", type=int, default=990671)
    parser.add_argument("--seconds", type=int, default=1500)
    parser.add_argument("--max-error", type=float, default=32)
    parser.add_argument("--agent-display", action="store_true")
    parser.set_defaults(reach=True)
    args = parser.parse_args()
    if args.audit:
        eye.emit("verified", **audit_result(read(args.audit)))
        return
    if args.compare:
        eye.emit("comparison", **compare(*(read(path) for path in args.compare)))
        return
    check(args.version, "A pinned version is required")
    signal.signal(signal.SIGTERM, eye.interrupt)
    error = eye.run(args, trial_type=trial_type(args.case))
    eye.emit("passed", errorBlocks=error)


if __name__ == "__main__":
    try:
        main()
    except (Exception, KeyboardInterrupt) as exc:
        eye.emit("failed", reason=str(exc))
        sys.exit(1)
