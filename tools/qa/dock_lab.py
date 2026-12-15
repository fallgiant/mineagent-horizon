"""Supplied EyeLab docking on natural 990671 terrain. Never credits or room entry.

python3 -B -u tools/qa/dock_lab.py VERSION --seconds 180 --agent-display > dock.jsonl
python3 -B tools/qa/dock_lab.py --audit dock.jsonl

The only terrain edit by the fixture is a sea-level casting deck. The second
throw can reach the open-water line observed in ocean_entry6. Neither the
solution nor the natural bank is supplied to the campaign. Require exit 0.
"""
import argparse
import math
import os
from pathlib import Path
import signal
import sys
import time

import boat_lab as boat
import eye_lab as eye
import ocean_entry as ocean
from field import check
from recovery_boat_lab import OAK, OBJECTIVE, PICKUP, boat_stock

SEED = 990671
START = (-336.5, 63, -1188.5)
DECK = "fill -344 62 -1189 -278 62 -1186 smooth_stone"
SUPPORTS = {"stone", "andesite", "granite", "diorite", "sandstone", "dirt",
            "grass_block", "clay", "coarse_dirt", "calcite", "tuff", "moss_block"}


def cell(player):
    return tuple(map(math.floor, eye.point(player, 3)))


class Docking:
    def __init__(self, target):
        check(175 <= eye.remaining(START, target) <= 215 and all(v % 16 == 0 for v in target),
              "Expected a solved nearby chunk")
        self.target = target
        self.ride = boat.Evidence("supplied")
        self.last = self.launch = self.ident = self.arrival = self.bank = self.recovery = None
        self.pending = self.above = self.tread = None

    def observe(self, row):
        t, b = row["elapsed"], row["boat"]
        check((self.last is None or self.last < t) and self.tread is None
              and 10 <= row["health"] <= 20 and row["hazard"] is False
              and type(row["oakBoats"]) is int and row["oakBoats"] in (0, 1),
              "Invalid or reordered docking sample")
        if self.ident is not None and self.recovery is None:
            check(t-self.last <= 1.5 and row["vehicleObserved"] is True
                  and row["vehicleId"] in (None, self.ident) and b["id"] == self.ident
                  and (self.bank is not None or row["vehicleId"] == self.ident),
                  "Lost sight of the launched boat before docking")
        self.last = t
        player = eye.point(row["player"], 3)
        launch = b.get("lastLaunch") or {}
        self.ride.observe(row)
        if self.ride.last:
            check(row["vehicle"].removeprefix("minecraft:") == "oak_boat"
                  and row["oakBoats"] == 0 and type(launch["tick"]) is int
                  and self.launch in (None, launch["tick"]) and self.ident in (None, row["vehicleId"]),
                  "Changed launch or duplicate boat")
            self.launch, self.ident = launch["tick"], row["vehicleId"]
            if self.arrival is None and eye.remaining(player, self.target) <= 6:
                check(self.ride.result()["blocks"] >= 100
                      and math.dist(self.ride.first[1], player[::2]) >= 100,
                      "Missing sustained crossing to column")
                self.arrival = t
            if launch.get("columnBank") is not None:
                bank = eye.point(launch["columnBank"], 3)
                check(self.arrival is not None and self.bank in (None, bank)
                      and 6 < eye.remaining(bank, self.target) <= 80 and bank[1] == 63,
                      "Dock was not selected after column arrival")
                self.bank = bank
        if self.bank is None:
            check(launch.get("columnBank") is None, "Missing mounted dock selection")
            return False
        check(b["id"] == self.ident and launch.get("tick") == self.launch
              and eye.point(launch["columnBank"], 3) == self.bank
              and b["returning"] is False, "Lost dock or changed boat")
        if not ocean.dry(row):
            return False
        if self.recovery is None:
            receipt = b.get("lastRecovery") or {}
            exit = launch.get("dismount") or {}
            check(b["outcome"] == launch.get("result") == "landed"
                  and b["recovery"] == "collected" and exit.get("reason") == "goal_bank"
                  and receipt.get("item") == OAK and receipt["vehicleId"] == self.ident
                  and all(type(receipt[k]) is int for k in ("launchTick","tick","vehicleId","before","after"))
                  and type(exit["tick"]) is int
                  and self.launch == receipt["launchTick"] < exit["tick"] < receipt["tick"]
                  and receipt["before"] == 0 and receipt["after"] == 1
                  and player[1] == 63 and math.dist(player, self.bank) <= 5,
                  "Missing dry pickup on the selected natural bank")
            self.recovery = t
        check(row["oakBoats"] == 1 and math.dist(player, self.bank) <= 16, "Lost pickup or bank")
        stage = row.get("stronghold", {}).get("ocean") or {}
        feet = cell(row["player"])
        if abs(player[1]-feet[1]) > .02:
            return False
        if feet[1] == 63:
            self.above = feet
            if stage.get("pending") is not None and stage["cuts"] > 0:
                candidate = eye.point(stage["pending"], 3)
                if (all(type(v) is int for v in candidate) and candidate[1] == 62
                        and sum(abs(a-b) for a,b in zip(feet[::2], candidate[::2])) == 1):
                    self.pending = candidate
            return False
        check(feet == self.pending and stage.get("cuts", 0) >= 1 and stage.get("surface") == 63
              and sum(abs(a-b) for a,b in zip(feet[::2], self.above[::2])) == 1,
              "Unobserved or skipped first descending tread")
        self.tread = feet
        return True


def checks(tread, support):
    check(type(support) is list and 1 <= len(support) <= 9 and support[-1] in SUPPORTS
          and all(v in ("sand", "red_sand", "gravel") for v in support[:-1]),
          "Unsupported or unstable tread")
    x, y, z = tread
    base = "".join(f" if block {x} {y-i} {z} {name}" for i,name in enumerate(support, 1))
    return [(PICKUP, "Test passed"),
            ("execute if items entity @s container.* minecraft:oak_boat", "Test passed. Count: 1"),
            (f"execute if block {x} {y} {z} air if block {x} {y+1} {z} air{base}", "Test passed")]


class Dock(ocean.Ocean):
    header = dict(ocean.Ocean.header, case="column_dock", suppliedDeck=DECK)

    def setup(self):
        check(self.seed == SEED, "Wrong docking seed")
        super().setup()
        for cmd in ("gamemode spectator @s", "tp @s -311.5 75 -1188.5"):
            self.guard()
            self.control("command", cmd)
        self.control("wait", 60)
        for cmd, expected in [
                ("execute if block -292 62 -1187 water if block -292 62 -1191 water", "Test passed"),
                (DECK, "Successfully filled"), (OBJECTIVE, "Created"),
                ("scoreboard players set @s recovered 0", None),
                ("execute if score @s recovered matches 0", "Test passed")]:
            check(self.guard()["gamemode"] == "spectator", "Lost setup mode")
            chat = self.control("command", cmd)["chat"]
            check(not expected or chat and expected in chat[-1], (cmd, chat))
        for cmd in ("tp @s -336.5 63 -1188.5 180 0", "gamemode survival @s"):
            self.guard()
            self.control("command", cmd)
        self.control("wait", 15)
        player = eye.verified_player(self.guard())
        inv = self.control("inventory")
        check(math.dist(player, START) < .1 and inv["carried"] is None
              and {k.removeprefix("minecraft:"): n for k,n in inv["counts"].items()} == self.kit,
              "Wrong starting kit or deck position")
        eye.emit("deck", player=player, criterion=OBJECTIVE, pickups=0)

    def reach(self, target, start, seconds, cursors):
        self.target = target
        self.proof = Docking(target)
        audit_at = start
        while time.monotonic()-start < seconds:
            if time.monotonic() >= audit_at:
                eye.verified_player(self.guard())
                self.audit(cursors)
                audit_at = time.monotonic()+1
            row = self.sample(True)
            row["oakBoats"] = boat_stock(self.native("game.get_state", entities=False))
            row["elapsed"] = time.monotonic()-start
            eye.emit("dock", **row)
            check(row["elapsed"] <= seconds, "Late dock observation")
            if self.proof.observe(row):
                return
            time.sleep(.12)
        raise RuntimeError(f"No tread, arrival={self.proof.arrival}, bank={self.proof.bank}, pickup={self.proof.recovery}")

    def validate_stop(self, target, player):
        self.stop = player
        check(ocean.same_cell(player, self.proof.tread) and ocean.dry(self.sample(False)),
              "Lost dry landing while cancelling")

    def after_stop(self, target):
        x,y,z = self.proof.tread
        blocks = self.control("blocks", x, y-9, z, x, y-1, z)["blocks"]
        column = {b[1]: b[3].split("[")[0].removeprefix("minecraft:") for b in blocks}
        support = []
        for k in range(y-1, y-10, -1):
            support.append(column.get(k))
            if support[-1] in SUPPORTS:
                break
        check(eye.remaining(self.stop, target) <= ocean.ENTRY_RADIUS, "Left the column region")
        for cmd, expected in checks(self.proof.tread, support):
            check(self.native("agent.campaign_status")["active"] is False, "Campaign resumed")
            chat = self.control("command", cmd)["chat"]
            player = eye.verified_player(self.guard())
            eye.emit("dock_check", player=player, command=cmd, chat=chat, support=support)
            check(chat[-1:] == [expected] and ocean.same_cell(player, self.stop), (cmd, chat))


def audit_result(rows):
    check(len(rows) >= 15, "Incomplete docking trial")
    trial, deck = rows[:2]
    check(trial["event"] == "trial" and trial["reach"] is True and trial["seed"] == str(SEED)
          and type(trial["seconds"]) is int and trial["seconds"] > 0 and trial["maxError"] == 0
          and all(trial[k] == v for k,v in Dock.header.items())
          and trial["supplied"] is True and trial["creditsEligible"] is False
          and all(type(n) is int for n in trial["kit"].values())
          and deck["event"] == "deck" and deck["criterion"] == OBJECTIVE and deck["pickups"] == 0
          and math.dist(eye.point(deck["player"],3), START) < .1, "Wrong supplied fixture")
    index = next((i for i,r in enumerate(rows) if r["event"] == "frozen"), None)
    check(index and index < len(rows)-9 and math.dist(eye.point(rows[index]["origin"],3), START) < 2,
          "Missing Eye solution from the deck")
    stopped = rows[-8]
    score = eye.audit_result([dict(trial, reach=False), *rows[2:index+1], stopped, *rows[-4:]], kit=Dock.kit)
    proof = Docking(score["target"])
    for row in rows[index+1:-8]:
        check(row["event"] == "dock" and score["seconds"] <= row["elapsed"] <= trial["seconds"],
              "Invalid docking chronology")
        proof.observe(row)
    player = eye.point(stopped["player"], 3)
    check(proof.tread and ocean.same_cell(player, proof.tread)
          and stopped["remaining"] == eye.remaining(player, score["target"]) <= ocean.ENTRY_RADIUS,
          "Missing dry step or moved after cancellation")
    support = rows[-7]["support"]
    for row, (cmd, expected) in zip(rows[-7:-4], checks(proof.tread, support)):
        check(row["event"] == "dock_check" and row["command"] == cmd and row["support"] == support
              and row["chat"][-1:] == [expected] and cell(row["player"]) == proof.tread,
              "Invalid server check")
    return dict(score, **Dock.header, crossing=proof.ride.result(), arrival=proof.arrival,
                bank=proof.bank, recovered=proof.recovery, tread=proof.tread, elapsed=proof.last)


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
        eye.emit("verified", **audit_result(boat.read(args.audit)))
        return
    check(args.version, "A pinned version is required")
    signal.signal(signal.SIGTERM, eye.interrupt)
    eye.emit("passed", errorBlocks=eye.run(args, trial_type=Dock))


if __name__ == "__main__":
    try:
        main()
    except (Exception, KeyboardInterrupt) as exc:
        eye.emit("failed", reason=str(exc))
        sys.exit(1)
