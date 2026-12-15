"""Destructive, supplied, solo FleetLab 4 milestone. Never a credits result.

MQ_INSTANCE=mineagent-lab-4 python3 -B tools/qa/portal_spring.py --epoch EPOCH --case combo

spring and corner stop after ten confirmed pickups. combo gives an igniter
and 16 scaffolds, and requires one continuous portal campaign to enter the
Nether. The source, pool, and shelter are fixture terrain. No assistance is
allowed between campaign start and the final observation. Replaces the glass
arena, inventory and effects. A combo can generate a linked Nether portal in
this disposable lab. Do not run another controller against the same lab.
"""
import argparse
import time
from collections import Counter

from barter_lab import inventory
from field import check, ticks, until
from mq import call, ctl
from nether_field import OVER, NETHER, Trial, emit

CASES = ("spring", "corner", "combo")


def in_arena(pos):
    x, y, z = pos
    return -39 <= x <= -23 and 122 <= y <= 132 and -8 <= z <= 8


def scan(*bounds):
    return {tuple(v[:3]): v[3].split("[")[0].removeprefix("minecraft:")
            for v in ctl("blocks", *bounds)["blocks"]}


def aperture(cells):
    gate = sorted(p for p, block in cells.items() if block == "nether_portal")
    if not gate:
        return None
    x, y, z = map(min, zip(*gate))
    dx = int(any(p[0] != x for p in gate))
    dz = 1 - dx
    expected = {(x+i*dx, y+j, z+i*dz) for i in range(2) for j in range(3)}
    check(set(gate) == expected, ("aperture", gate))
    rim = [(x+i*dx, y+j, z+i*dz) for i in (-1, 0, 1, 2)
           for j in ((-1, 3) if i in (0, 1) else (0, 1, 2))]
    check(all(cells.get(p) == "obsidian" for p in rim), ("rim", rim))
    return dict(gate=gate, rim=rim)


class Spring(Trial):
    def __init__(self, epoch, case):
        super().__init__(epoch, False)
        check(case in CASES and epoch, "invalid case or epoch")
        self.case = case
        self.transit = case == "combo"
        self.dimensions = []
        self.kit = Counter(diamond_pickaxe=1, bucket=1)
        if self.transit:
            self.kit.update(flint_and_steel=1, cobblestone=16)

    def arena(self):
        for cmd in ("fill -40 122 -9 -22 133 9 glass hollow",
                    "fill -39 122 -8 -23 122 8 stone",
                    "fill -39 123 -8 -23 123 8 smooth_stone",
                    "tp @s -30.5 124 0.5", "kill @e[type=item,x=-40,y=122,z=-9,dx=18,dy=11,dz=18]"):
            self.command(cmd, OVER)

    def prepare(self):
        self.arena()
        for cmd in ("clear @s", "effect clear @s",
                    "effect give @s instant_health 1 10 true", "effect give @s saturation 1 20 true",
                    "fill -35 125 -1 -34 127 1 stone", "setblock -33 123 0 air",
                    "setblock -34 126 0 water", "fill -28 123 -2 -25 123 2 lava"):
            self.command(cmd, OVER)
        if self.case == "corner":
            # Only the center notch is open on the near shore. The direct
            # ray to its center grazes a one-block buttress.
            for cmd in ("fill -29 124 -2 -29 124 -1 deepslate", "fill -29 124 1 -29 124 2 deepslate",
                        "setblock -30 124 0 deepslate", "tp @s -30.5 124 -1.5"):
                self.command(cmd, OVER)
        for slot, (item, count) in enumerate(self.kit.items()):
            self.command(f"item replace entity @s hotbar.{slot} with {item} {count}", OVER)
        for i, stat in enumerate(("mined", "picked_up")):
            name = self.tag + str(i)
            output = self.command(f"scoreboard objectives add {name} minecraft.{stat}:minecraft.obsidian", OVER)
            check(output and "Created" in output[-1], output)
            self.stats[stat] = name
            self.command(f"scoreboard players set @s {name} 0", OVER)
            self.command(f"execute if score @s {name} matches 0", OVER, "Test passed")
        ticks(26)
        state = self.guard(OVER)
        spawn = [-31, 124, -2 if self.case == "corner" else 0]
        check(state["player"]["block_pos"] == spawn, ("wrong spawn", state["player"]["block_pos"]))
        check(state["gamemode"] == "survival" and state["player"]["health"] == 20
              and not state["player"]["effects"], "unexpected initial player")
        check(inventory(call("game.get_state")) == self.kit, "wrong kit")
        cells = scan(-39, 122, -8, -23, 132, 8)
        check(not set(cells.values()) & {"obsidian", "nether_portal"}, "existing frame or obsidian")
        check({p for p, b in cells.items() if b == "lava"} ==
              {(x, 123, z) for x in range(-28, -24) for z in range(-2, 3)}, "bad pool")
        if self.case == "corner":
            notch = {(-29, 124, z) for z in (-2, -1, 1, 2)} | {(-30, 124, 0)}
            check({p for p, b in cells.items() if b == "deepslate"} == notch, "bad notch")
        for block, pos in (("water", "-34 126 0"), ("lava", "-28 123 0")):
            self.command(f"execute if block {pos} {block}[level=0]", OVER, "Test passed")
        self.command("execute unless entity @e[type=item,distance=..18]", OVER, "Test passed")
        self.command("execute unless items entity @s container.* obsidian", OVER, "Test passed")
        ticks()

    def audit(self):
        for key, cursor in self.cursors.items():
            batch = ctl(key, "--since", cursor)
            for e in batch["events"]:
                cursor += 1
                check(e["seq"] == cursor, (key, "log gap"))
                if key == "input-log":
                    check(e["origin"] == "game" and e["kind"] != "command", ("input", cursor))
                    continue
                check(e["event"] not in ("user-input", "world", "death", "teleport"), e)
                if e["event"] == "dimension":
                    check(self.transit and not self.dimensions and e["to"] == NETHER, e)
                    self.dimensions.append(e["to"])
                    emit("dimension", to=e["to"], tick=e["tick"])
            check(cursor == batch["last"], (key, "incomplete log"))
            self.cursors[key] = cursor

    def run(self, seconds):
        self.prepare()
        self.guard(OVER)
        self.playing = True
        self.cursors = {k: ctl(k)["last"] for k in ("input-log", "events")}
        t0 = time.monotonic()
        stage = dict(goal="portal", allowBreak=True, allowPlace=True, speedcast=False)
        emit("start", case=self.case, epoch=self.epoch, kit=self.kit, stage=stage,
             seconds=seconds, cursors=self.cursors)
        check(call("agent.campaign_start", stages=[stage], seconds=seconds, maxAttempts=60,
                   autoRespawn=False).get("active"), "start failed")
        peak = 0
        cooled = 0
        frame = last = None
        while True:
            # No intervention while the player loads on the far side.
            until("player loaded", lambda: ctl("state"), lambda s: s.get("player") is not None, 15)
            state = self.guard()
            campaign = call("agent.campaign_status")
            game = call("game.get_state")
            self.audit()
            elapsed = time.monotonic() - t0
            check(elapsed <= seconds, ("deadline exceeded", elapsed))
            elapsed = round(elapsed, 3)
            if state["dimension"] == OVER:
                check(in_arena(state["player"]["block_pos"]), ("left arena", state["player"]["block_pos"]))
            else:
                check(self.transit and frame, "unexpected transition before verified ignition")
            check(state["gamemode"] == "survival" and not game["dead"] and not campaign["creativeSeen"]
                  and not campaign["respawns"] and not game["creative"], "survival violated")
            check(campaign["phase"] != "speedcasting", "direct frame casting")
            if campaign["active"]:
                current = campaign["current"]
                check(campaign["stageCount"] == 1 and all(current.get(k) == v for k, v in stage.items()),
                      ("campaign changed", current))
            inv = inventory(game)
            peak = max(peak, inv["obsidian"])
            mark = (campaign["phase"], campaign["steps"], inv, state["dimension"])
            if mark != last:
                action = campaign.get("lastResult") or {}
                emit("sample", seconds=elapsed, tick=state["ticks"], block=game["block"],
                     health=game["health"], inventory=inv, phase=campaign["phase"],
                     steps=campaign["steps"], strategy=action.get("strategy"), action=action.get("action"))
                last = mark
            if state["dimension"] == OVER:
                if cooled < 10:
                    pool = scan(-28, 123, -2, -25, 123, 2)
                    new = sum(b == "obsidian" for b in pool.values())
                    if new > cooled:
                        cooled = new
                        emit("cooled", seconds=elapsed, blocks=cooled)
                if peak >= 10 and not self.transit:
                    break
                if peak >= 10 and frame is None and inv["obsidian"] == 0:
                    frame = aperture(scan(-39, 123, -8, -23, 132, 8))
                    if frame:
                        emit("lit", seconds=elapsed, **frame)
            elif self.transit and campaign["complete"] and not campaign["active"]:
                break
            check(campaign["active"], ("campaign stopped", mark, campaign["attempts"]))
            time.sleep(.22)
        self.stop()
        self.audit()
        check(cooled >= 10 and peak == 10 and game["health"] == 20, ("mining", cooled, peak, game["health"]))
        if self.transit:
            check(frame and self.dimensions == [NETHER] and state["dimension"] == NETHER, "missing portal evidence")
            proofs = campaign["verifiedCheckpoints"]
            check(not campaign["skippedStages"] and len(proofs) == 1 and proofs[0]["stage"] == 0
                  and proofs[0]["goal"] == "portal" and proofs[0]["dimension"] in (NETHER, "the_nether"),
                  ("missing Nether checkpoint", proofs))
        dim = NETHER if self.transit else OVER
        receipts = {}
        for stat, name in self.stats.items():
            receipts[stat] = self.command(f"scoreboard players get @s {name}", dim)
            check(receipts[stat] and " has 10 " in receipts[stat][-1], (stat, receipts[stat]))
            self.command(f"execute if score @s {name} matches 10", dim, "Test passed")
        self.command("execute if items entity @s container.* water_bucket", dim, "Test passed. Count: 1")
        if self.transit:
            self.command("execute unless items entity @s container.* obsidian", dim, "Test passed")
        else:
            self.command("execute if items entity @s container.* obsidian", dim, "Test passed. Count: 10")
        return dict(case=self.case, seconds=elapsed, peak=peak, cooled=cooled, receipts=receipts,
                    dimension=dim, health=game["health"], waterRecovered=True, cursors=self.cursors)

    def idle(self):
        s = self.guard(OVER)
        game = call("game.get_state")
        check(s["screen"] == "playing" and s["gamemode"] == "survival" and not s["busy"]
              and not game["dead"] and not game["job"] and game["combat"] == "idle"
              and not call("agent.campaign_status")["active"], "expected idle survival lab")
        self.command("difficulty", OVER, "The difficulty is Peaceful")
        self.command("execute if block -31 123 0 smooth_stone", OVER, "Test passed")
        return s, game

    def test(self, seconds):
        check(10 <= seconds <= 86400, "seconds must be in 10..86400")
        self.idle()
        try:
            result = self.run(seconds)
        finally:
            until("player restored", lambda: ctl("state"), lambda s: s.get("player") is not None, 20)
            self.cleanup()
            self.arena()
            ticks()
            state, game = self.idle()
            check(state["player"]["block_pos"] == [-31, 124, 0] and not inventory(game)
                  and not state["player"]["effects"] and state["player"]["health"] == 20,
                  "failed to restore player")
            check(not scan(-39, 124, -8, -23, 132, 8), "arena not cleared")
        emit("result", **result, cleanupVerified=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--epoch", required=True)
    parser.add_argument("--case", choices=(*CASES, "all"), default="all")
    parser.add_argument("--seconds", type=int, default=330)
    args = parser.parse_args()
    for case in CASES if args.case == "all" else (args.case,):
        Spring(args.epoch, case).test(args.seconds)
