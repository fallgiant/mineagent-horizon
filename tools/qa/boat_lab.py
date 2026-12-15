"""Disposable supplied survival travel benchmark. Never a credits result.

python3 -B -u tools/qa/boat_lab.py VERSION --case supplied --agent-display > supplied.jsonl
Repeat with --case gather and --case swim, then --audit FILE for each.
Compare completed routes with --compare swim.jsonl supplied.jsonl or --compare swim.jsonl gather.jsonl.
For a long ocean crossing, require --audit FILE --min-ride 256. This measures
net progress toward the frozen target in one continuous verified ride.
The total includes natural movement, provisioning, steering and landing delays.
Gather requires a fresh recording with unmounted inventory and native event evidence.
The audit certifies each mounted boat separately. Recovery requires a prior
craft, matching collection receipt and independent inventory gain and spend.
Older request-only logs cannot pass.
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
                                      "mangrove", "cherry", "pale_oak", "poplar")} | {"bamboo_raft"}
CASES = ("supplied", "gather", "swim")


def command(target):
    x, z = target
    return f"execute positioned {int(x)} ~ {int(z)} if entity @s[distance=..{eye.RADIUS}]"


class Evidence:
    """Score one contiguous stretch. Mount changes and telemetry gaps break the chain."""
    def __init__(self, case, provision=None):
        self.case = case
        self.provision = provision
        self.first = self.last = self.best = None
        self.steps = 0
        self.best_endpoints = None

    def observe(self, row):
        if self.provision is not None:
            self.provision.observe(row)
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
                     and (self.case != "gather" or self.provision is not None
                          or (type(boat["gatheredRequests"]) is int and boat["gatheredRequests"] > 0)))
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
            self.best_endpoints = (self.first[1], pos)
            self.best = dict(blocks=displacement, seconds=span, movingIntervals=self.steps,
                             vehicleId=ident, vehicle=vehicle)

    def result(self):
        check(self.best, f"No sustained {self.case} crossing")
        return self.best


WOODS = {h.removesuffix("_boat") for h in HULLS if h.endswith("_boat")}


def history(trial, after, until):
    """Read only the events covered by this unmounted game-state sample."""
    while after < until:
        reply = trial.native("agent.wait", after=after, all=True, limit=min(128, until-after))
        check(reply["epoch"] == trial.epoch and reply["truncated"] is False and reply["events"],
              "Missing provisioning history")
        for event in reply["events"]:
            after += 1
            check(type(event["id"]) is int and event["id"] == after <= until,
                  "Discontinuous provisioning history")
            # No chat, unrelated task payloads or hidden world information in the log.
            if event["type"] in ("block_mined", "crafting_completed"):
                yield event
            else:
                yield dict(id=after, type="other")


class Provision:
    """Each new vehicle consumes its own prior receipt. Reboarding that ID is free."""
    def __init__(self):
        self.cursor = None
        self.mined = set()
        self.logs = set()
        self.planks = {}
        self.boards = {}
        self.table_events = []
        self.pending = []
        self.mounted = {}
        self.request_count = None
        self.ridden = None
        self.recovered = {}

    def capture(self, trial, state, row):
        counts = row["hullCounts"] = {}
        for stack in state["inventory"]:
            name = stack["item"]
            if name.removeprefix("minecraft:") in HULLS:
                check(type(stack["count"]) is int and stack["count"] > 0, "Invalid boat stack")
                counts[name] = counts.get(name, 0) + stack["count"]
        if row["vehicleId"] is None:
            cursor = state["cursor"]
            logs = [i["item"] for i in state["inventory"] if i["item"].endswith("_log")
                    and type(i["count"]) is int and i["count"] > 0]
            row["provision"] = dict(cursor=cursor, logs=logs,
                events=list(history(trial, self.cursor, cursor)) if self.cursor is not None else [])

    def collect(self, row):
        # Only an unmounted observation can issue one replacement receipt.
        # A controller update may precede inventory by a frame. Keep waiting
        # for the matching gain until the next mount, never guess it.
        b = row["boat"]
        proof = b.get("lastRecovery")
        if not proof or b.get("recovery") != "collected":
            return
        check(all(type(proof.get(k)) is int for k in ("vehicleId","before","after","tick","launchTick")),
              "Invalid hull recovery receipt")
        ident = proof["vehicleId"]
        if ident in self.recovered:
            check(self.recovered[ident] == proof, "Changed hull recovery receipt")
            return
        item = proof.get("item")
        launch = b.get("lastLaunch") or {}
        exit = launch.get("dismount") or {}
        check(self.ridden and self.ridden[:3] == (ident,item,proof["launchTick"])
              and self.mounted[ident]["item"] == item and b.get("id") == ident
              and b.get("phase") == "Idle" and b.get("active") is False
              and b.get("outcome") == "landed" and row.get("inWater") is False
              and launch.get("tick") == proof["launchTick"] and launch.get("result") == "landed"
              and exit.get("reason") in ("goal_bank","intermediate_bank")
              and type(exit.get("tick")) is int and 0 <= proof["launchTick"] < exit["tick"] < proof["tick"]
              and 0 < row["elapsed"] - self.ridden[4] <= 6
              and 0 <= proof["before"] == self.ridden[3] == proof["after"] - 1,
              "Unverified boat recovery")
        if row.get("hullCounts", {}).get(item) != proof["after"]:
            return
        check(not any(r["item"] == item for r in self.pending), "Ambiguous replacement boat")
        self.recovered[ident] = dict(proof)
        self.pending.append(dict(item=item,craftEvent=self.mounted[ident]["craftEvent"],
                                 recoveredFrom=ident,recoveryTick=proof["tick"]))

    def observe(self, row):
        check(row["vehicleObserved"] is True, "Unobserved vehicle before boarding")
        ident = row["vehicleId"]
        counts = row.get("hullCounts")
        if counts is not None:
            check(isinstance(counts, dict) and all(type(n) is int and n > 0 for n in counts.values()),
                  "Malformed hull inventory")
        if ident is not None:
            check(type(ident) is int and ident > 0 and "provision" not in row, "Invalid mounted sample")
            check(ident not in self.recovered, "Recovered entity cannot be reboarded")
            launch = (row["boat"].get("lastLaunch") or {}).get("tick")
            item = row["vehicle"]
            carried = counts.get(item,0) if counts is not None else None
            if ident not in self.mounted:
                receipt = next((r for r in self.pending if r["item"] == row["vehicle"]), None)
                check(receipt, "New vehicle lacks an unused pre-boarding boat receipt")
                if "recoveredFrom" in receipt:
                    proof = self.recovered[receipt["recoveredFrom"]]
                    check(type(launch) is int and launch > proof["tick"]
                          and row["boat"].get("lastRecovery") == proof
                          and row["boat"].get("id") == ident and carried == proof["before"],
                          "Unverified redeployment")
                self.pending.remove(receipt)
                self.mounted[ident] = dict(receipt, vehicleId=ident, beforeMount=self.cursor)
            check(self.mounted[ident]["item"] == row["vehicle"], "Changed hull on an existing vehicle")
            # A campaign may reset the counter before launch. It cannot
            # harvest during the same uninterrupted mounted stretch.
            count = row["boat"]["gatheredRequests"]
            check(type(count) is int and count >= 0 and self.request_count in (None, (ident, count)),
                  "Inconsistent provisioning counter while mounted")
            self.request_count = (ident, count)
            self.ridden = ((ident,item,launch,carried,row["elapsed"])
                           if type(launch) is int and row["boat"].get("id") == ident
                           and row["boat"].get("active") is True
                           and row["boat"].get("phase") in ("Sail","Land") else None)
            return
        self.request_count = None
        check(row["vehicle"] is None and "provision" in row, "Missing unmounted inventory evidence")
        sample = row["provision"]
        cursor = sample["cursor"]
        check(type(cursor) is int and cursor >= 0 and isinstance(sample["events"], list)
              and isinstance(sample["logs"], list), "Malformed provisioning evidence")
        if self.cursor is None:
            check(not sample["logs"] and not sample["events"], "Expected empty timber baseline")
            self.cursor = cursor
        for event in sample["events"]:
            self.cursor += 1
            check(type(event["id"]) is int and event["id"] == self.cursor <= cursor,
                  "Reordered provisioning events")
            if event["type"] == "block_mined":
                data = event["data"]
                pos = data["pos"]
                check(type(data["mined"]) is int and data["mined"] == 1
                      and len(pos) == 3 and all(type(v) is int for v in pos), "Invalid mined block")
                self.mined.add(tuple(pos))
            elif event["type"] == "crafting_completed":
                data = event["data"]
                check(data["active"] is False and data["failure"] is None and data["phase"] == "completed"
                      and len(data["completed"]) == 1, "Incomplete workshop receipt")
                item = data["completed"][0]
                name, gain = item["item"], item["verifiedGain"]
                check(type(gain) is int and gain > 0 and type(item["requestedGain"]) is int
                      and item["requestedGain"] == gain,
                      "Invalid workshop gain")
                wood = name.removeprefix("minecraft:").removesuffix("_planks")
                if wood in WOODS and name == f"minecraft:{wood}_planks":
                    check(gain == 4 and sum(self.planks.values()) < 4 * len(self.mined),
                          "Missing independent harvest evidence")
                    self.planks[wood] = self.planks.get(wood, 0) + gain
                    self.boards.setdefault(wood, []).extend([self.cursor] * gain)
                elif name == "minecraft:crafting_table":
                    self.table_events.append(self.cursor)
                    check(gain == 1 and self.tables_possible(), "Unverified table supplies")
                elif name.endswith("_boat"):
                    species = name.removeprefix("minecraft:").removesuffix("_boat")
                    boards = self.boards.get(species, [])
                    check(gain == 1 and self.table_events and len(boards) >= 5
                          and f"minecraft:{species}_log" in self.logs,
                          "Unverified timber or boat supplies")
                    # Reserve the latest matching boards for each hull. Older
                    # boards can then satisfy every earlier mixed table that
                    # these newer boards could possibly have supplied.
                    del boards[-5:]
                    check(self.tables_possible(), "Boat reuses earlier table supplies")
                    self.pending.append(dict(item=name, craftEvent=self.cursor))
            else:
                check(event["type"] == "other", "Unexpected provisioning event")
        check(self.cursor == cursor, "Missing provisioning events")
        if self.mined:
            self.logs.update(sample["logs"])
        self.collect(row)

    def tables_possible(self):
        # Any species can fill a table, but all four planks must already have
        # existed when it was built. Match oldest unreserved boards first.
        remaining = sorted(t for boards in self.boards.values() for t in boards)
        return all(len(remaining) >= 4*n and remaining[4*n-1] < event
                   for n, event in enumerate(self.table_events, 1))

    def verify(self, crossing):
        receipt = self.mounted.get(crossing["vehicleId"])
        check(receipt and receipt["item"] == crossing["vehicle"], "Crossing used an unverified boat")
        return dict(distinctMinedBlocks=len(self.mined), observedLogs=sorted(self.logs),
                    plankGains=self.planks, craftedTable=bool(self.table_events), craftedBoat=receipt["item"],
                    boats=list(self.mounted.values()), crossingCraftEvent=receipt["craftEvent"])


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
            self.provision = Provision() if case == "gather" else None
            self.evidence = Evidence(case, self.provision)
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
            if self.provision:
                self.provision.capture(self, state, fields)
            eye.emit("water", **fields)
            self.evidence.observe(fields)

        def after_stop(self, target):
            text = command(target)
            chat = self.control("command", text)["chat"]
            eye.emit("arrival_check", command=text, chat=chat, crossing=self.evidence.best)
            check(chat[-1:] == ["Test passed. Count: 1"], "Server did not confirm arrival")
            self.evidence.result()
            if self.provision:
                self.provision.verify(self.evidence.best)

    return WaterTrial


def audit_result(rows, min_ride=0):
    check(type(min_ride) is int and min_ride >= 0, "Invalid minimum ride")
    trial = rows[0]
    case = trial["case"]
    cls = trial_type(case)
    check(trial.get("reach") is True and all(trial[k] == v for k, v in cls.header.items()),
          "Wrong trial policy")
    provision = Provision() if case == "gather" else None
    evidence = Evidence(case, provision)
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
    if provision:
        score["provision"] = provision.verify(evidence.result())
    crossing = evidence.result()
    if min_ride:
        check(case != "swim", "Minimum ride requires a boat trial")
        start, end = evidence.best_endpoints
        gained = math.dist(start, score["target"]) - math.dist(end, score["target"])
        check(gained >= min_ride, f"Longest ride advanced {gained:.2f} blocks toward goal, required {min_ride}")
        score["rideProgress"] = gained
    return dict(score, case=case, crossing=crossing,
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
    parser.add_argument("--min-ride", type=int, default=0, help="Required goal progress on longest ride during replay")
    parser.add_argument("--seed", type=int, default=990671)
    parser.add_argument("--seconds", type=int, default=1500)
    parser.add_argument("--max-error", type=float, default=32)
    parser.add_argument("--agent-display", action="store_true")
    parser.set_defaults(reach=True)
    args = parser.parse_args()
    if args.min_ride and not args.audit:
        parser.error("--min-ride requires --audit")
    if args.audit:
        eye.emit("verified", **audit_result(read(args.audit), args.min_ride))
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
