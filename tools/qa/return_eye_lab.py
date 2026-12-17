"""Supplied Nether-to-stronghold transition on a generated 26.3 world.

python3 -B tools/qa/return_eye_lab.py VERSION --agent-display
Add --reach --seconds 1800 for physical arrival at the predicted start.
Uses one unmodified dragon campaign. No eye, coordinate, movement or
command is supplied after handoff. Not a random-seed or credits result.
"""
import argparse
import json
import math
from pathlib import Path
import signal
import time

import eye_lab as eye
import boat_lab as boat
from field import check

NETHER = "minecraft:the_nether"
OVER = eye.OVERWORLD
GEAR = dict(iron_pickaxe=1, iron_sword=1, shield=1, iron_chestplate=1,
            iron_leggings=1, iron_helmet=1, iron_boots=1, cooked_beef=32,
            blaze_rod=7, ender_pearl=14)
CRAFT = {"powder": "blaze_powder", "eyes": "ender_eye"}


def gate(y):
    return [f"fill -1 {y-1} 0 2 {y+3} 0 obsidian", f"fill 0 {y} 0 1 {y+2} 0 air",
            f"fill 0 {y} 0 1 {y+2} 0 nether_portal[axis=x]",
            f"execute if block 0 {y} 0 nether_portal[axis=x]"]


def traveler(state, stage, *, inventory=False):
    player = state["player"]
    check(state["gamemode"] == "survival" and player["health"] > 0
          and player["flying"] is False and (state["screen"] == "playing"
          or inventory and state["screen"] == "inventory"),
          ("Invalid traveler",stage,state["gamemode"],state["screen"],player["health"],player["flying"]))
    return eye.point(player["position"], 3)


class Return(eye.Trial):
    kit = GEAR
    header = dict(supplied=True, creditsEligible=False, departure=NETHER)

    def counts(self):
        inv = self.control("inventory")
        check(inv["carried"] is None, "Carried cursor")
        return {k.removeprefix("minecraft:"): v for k, v in inv["counts"].items()}

    def setup(self):
        super().setup()
        self.control("command", "gamemode spectator @s")
        for cmd in ["tp @s 0.5 66 6.5", "fill -6 65 -6 6 65 8 stone",
                    "fill -6 66 -6 6 76 8 air", *gate(66),
                    f"execute in {NETHER} run tp @s 0.5 112 7.5"]:
            self.guard()
            self.command(cmd)
        self.control("wait", 15)
        for cmd in ["fill -5 111 -4 6 118 10 netherrack hollow",
                    "fill -4 117 -3 5 117 9 shroomlight", *gate(112),
                    "gamemode survival @s",
                    *(f"scoreboard objectives add {name} minecraft.crafted:minecraft.{item}"
                      for name, item in CRAFT.items())]:
            self.nether_guard()
            self.command(cmd)
        self.control("wait", 15)
        state = self.nether_guard()
        check(state["gamemode"] == "survival" and self.counts() == GEAR
              and math.dist(traveler(state,"handoff"), [.5,112,7.5]) < .2, "Wrong starting kit or position")
        self.contact = self.crossed = False

    def command(self, cmd):
        reply = self.control("command", cmd)
        if cmd.startswith("execute if "):
            check(reply["chat"][-1:] == ["Test passed"], ("Missing server receipt",cmd))

    def nether_guard(self):
        state = self.control("state")
        server = self.control("status")["server"]
        bridge = self.native("mineagent.bridge_status")
        check(state["world"] == eye.WORLD and state["dimension"] == server["dimension"] == NETHER
              and bridge["instance"] == eye.NAME and bridge["epoch"] == self.epoch and bridge["inWorld"]
              and server["address"] == "local" and server["players"] == [server["name"]] == [bridge["player"]],
              "Lost private Nether session")
        return state

    def transit_audit(self, cursors):
        for stream, cursor in cursors.items():
            page = self.control(stream, "--since", cursor)
            for event in page["events"]:
                cursor += 1
                check(event["seq"] == cursor, "Trace gap")
                if stream == "input-log":
                    check(event["origin"] == "game" and event["kind"] != "command", "External input")
                elif event["event"] == "dimension":
                    check(self.contact and not self.crossed and (event["from"],event["to"]) == (NETHER,OVER),
                          "Missing gate contact or unexpected transition")
                    self.crossed = True
                else:
                    check(event["event"] not in ("user-input","teleport","death","world"), "Interrupted trial")
            check(cursor == page["last"], "Missing trace")
            cursors[stream] = cursor

    def departure(self, start, seconds, cursors):
        menu_start = None
        while time.monotonic() - start < min(60,seconds):
            state = self.control("state")
            self.transit_audit(cursors)
            if state["dimension"] == OVER and self.crossed:
                if self.control("status")["server"]["dimension"] != OVER:
                    continue
                arrived = traveler(self.guard(),"arrival")
                check(math.dist(arrived,[.5,66,.5]) <= 3, "Wrong return gate")
                status = self.native("agent.campaign_status")
                check(status["active"] and not status.get("respawns") and not status.get("creativeSeen"),
                      "Campaign interrupted during return")
                eye.emit("returned", elapsed=time.monotonic()-start, player=arrived, trace=dict(cursors))
                return
            if not self.crossed and state["dimension"] == NETHER and state.get("player"):
                pos = traveler(state,"approach", inventory=True)
                if state["screen"] == "inventory":
                    menu_start = menu_start or time.monotonic()
                    check(time.monotonic()-menu_start < 4, "Persistent inventory before crossing")
                    time.sleep(.1)
                    continue
                menu_start = None
                if math.floor(pos[0]) in (0,1) and math.floor(pos[2]) == 0 and pos[1] == 112:
                    if not self.contact:
                        self.nether_guard()
                        check(self.counts() == GEAR, "Changed supplies before returning")
                        eye.emit("contact", elapsed=time.monotonic()-start, player=pos)
                    self.contact = True
            time.sleep(.1)
        raise RuntimeError("No autonomous return")

    def before_reference(self):
        for name in CRAFT:
            self.guard()
            self.command(f"execute if score @s {name} matches 14")
        stock = self.counts()
        check(12 <= stock.get("ender_eye",0) <= 14 and all(not stock.get(i) for i in
              ("blaze_powder","blaze_rod","ender_pearl")), "Missing frame reserve or unused ingredients")
        eye.emit("crafted", powder=14, eyes=14, carried=stock["ender_eye"])


class Travel(Return):
    """Permit autonomous material gathering for boats. Never give a hull."""
    policy = dict(Return.policy, freshWorld=True, allowBreak=True, allowPlace=True)
    header = dict(Return.header, campaign=policy)
    next_sample = 0.

    def travel_sample(self, state, status, elapsed):
        if elapsed < self.next_sample:
            return
        self.next_sample = elapsed + .4
        bridge = self.native("mineagent.bridge_status")
        check(bridge["instance"] == eye.NAME and bridge["epoch"] == self.epoch
              and bridge["inWorld"] is True, "Lost vehicle observation session")
        adapter = bridge["adapter"]
        eye.emit("water", elapsed=elapsed, player=state["position"], boat=status["boat"],
                 inWater="water=true" in adapter["motion"].split(),
                 **{k:adapter[k] for k in ("vehicleObserved","vehicle","vehicleId","vehicleYaw")})

    def after_stop(self, target):
        chat = self.control("command", boat.command(target))["chat"]
        check(chat[-1:] == ["Test passed. Count: 1"], "Server did not confirm arrival")
        eye.emit("arrival_check", command=boat.command(target), chat=chat)


def audit_result(rows):
    check(len(rows) >= 11 and all(rows[0].get(k) == v for k,v in Return.header.items())
          and rows[0]["maxError"] == 32 and rows[0]["seed"] == "990671", "Invalid supplied trial")
    extra = {}
    if rows[0].get("reach"):
        check(rows[0].get("campaign") == Travel.policy, "Wrong travel policy")
        frozen = next(r for r in rows if r["event"] == "frozen")
        arrived = next(r for r in rows if r["event"] == "arrived")
        receipt = rows[-5]
        check(receipt["event"] == "arrival_check" and receipt["command"] == boat.command(frozen["target"])
              and receipt["chat"][-1:] == ["Test passed. Count: 1"], "Missing arrival receipt")
        sailing, swimming = boat.Evidence("supplied"), 0
        previous = frozen["elapsed"]
        for row in rows:
            if row["event"] != "water":
                continue
            check(previous <= row["elapsed"] <= arrived["elapsed"], "Reordered crossing")
            previous = row["elapsed"]
            sailing.observe(row)
            swimming += int(row["inWater"] and row["vehicleObserved"] and row["vehicle"] is None)
        check(previous > frozen["elapsed"], "Missing water observations")
        rows = [r for r in rows[:-5] if r["event"] != "water"] + rows[-4:]
        travel = next(r for r in rows if r["event"] == "travel")
        duration = arrived["elapsed"] - travel["elapsed"]
        check(duration > 0, "Missing trip")
        extra.update(bestRide=sailing.best, unmountedWetSamples=swimming, travelSeconds=duration,
                     netBlocksPerSecond=(travel["remaining"]-arrived["remaining"])/duration)
    contact, returned, crafted, stopped = rows[1],rows[2],rows[-6],rows[-5]
    check(contact["event"] == "contact" and returned["event"] == "returned"
          and crafted["event"] == "crafted" and stopped["event"] == "stopped"
          and 0 <= contact["elapsed"] < returned["elapsed"] <= min(60,rows[3]["elapsed"]),
          "Missing portal sequence")
    x,y,z = eye.point(contact["player"],3)
    check(math.floor(x) in (0,1) and y == 112 and math.floor(z) == 0
          and math.dist(eye.point(returned["player"],3),[.5,66,.5]) <= 3
          and all(0 <= returned["trace"][k] <= stopped["trace"][k] for k in ("input-log","events")),
          "Bad crossing evidence")
    check(crafted["powder"] == crafted["eyes"] == 14 and 12 <= crafted["carried"] <= 14,
          "Bad crafting receipt")
    score = eye.audit_result([rows[0], *rows[3:-6], *rows[-5:]], kit=GEAR)
    return dict(**score, supplied=True, creditsEligible=False, returnSeconds=returned["elapsed"], **extra)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", nargs="?")
    parser.add_argument("--audit", type=Path)
    parser.add_argument("--seconds", type=int, default=240)
    parser.add_argument("--agent-display", action="store_true")
    parser.add_argument("--reach", action="store_true")
    parser.set_defaults(seed=990671,max_error=32)
    signal.signal(signal.SIGTERM, eye.interrupt)
    try:
        args = parser.parse_args()
        if args.audit:
            with args.audit.open() as f:
                eye.emit("verified", **audit_result([json.loads(line) for line in f]))
            raise SystemExit(0)
        check(args.version, "Missing version")
        error = eye.run(args, trial_type=Travel if args.reach else Return)
    except (Exception, KeyboardInterrupt) as exc:
        eye.emit("failed", reason=str(exc), supplied=True, creditsEligible=False)
        raise SystemExit(1)
    eye.emit("passed", errorBlocks=error, supplied=True, creditsEligible=False)
