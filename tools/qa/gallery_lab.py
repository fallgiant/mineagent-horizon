"""Supplied natural stronghold checkpoint. Only setup knows the starting room.

python3 -B tools/qa/gallery_lab.py VERSION --agent-display > gallery.jsonl
python3 -B tools/qa/gallery_lab.py --audit gallery.jsonl

--portal-room isolates the final activation and crossing, excluding discovery.
Use the same flag for its audit. No checkpoint data goes into the campaign.
MINEAGENT_QA_TPS selects an optional supplied-trial tick rate. The deadline
and reported seconds stay in wall time. A skipped activation still fails.
"""
import argparse
import math
import os
import signal
import sys
import time
from pathlib import Path

import eye_lab as eye
import ocean_entry as ocean
from field import check

SEED = 990671
START = [-333.5, -18, -1375.5]
END = "minecraft:the_end"
GROUND = eye.OVERWORLD
BASE = dict(ender_eye=12, cooked_beef=32, diamond_pickaxe=1, cobblestone=64)


def landing(cells):
    # The first visible brick layer is the roof. Rank only dry, interior,
    # naturally generated floor patches below it by distance to the stair.
    blocks = {tuple(q[:3]):q[3].split("[")[0].removeprefix("minecraft:") for q in cells}
    def floor(x,y,z):
        return (blocks.get((x,y-1,z)) in ocean.BRICKS
                and (x,y,z) not in blocks and (x,y+1,z) not in blocks)
    choices = []
    for x in range(-337,-330):
        for z in range(-1379,-1372):
            for y in range(-26,-19):
                if not floor(x,y,z):
                    continue
                p = [x+.5,y,z+.5]
                patch = {(x+i,y-1,z+j) for i in range(-2,3) for j in range(-2,3)
                         if floor(x+i,y,z+j)}
                if len(patch)>=5 and any(blocks[q] in {"mossy_stone_bricks","cracked_stone_bricks"}
                                         for q in patch):
                    choices.append((math.dist(p,START),p))
    check(choices,"No interior dry floor in generated stair")
    return min(choices)[1]


def ring(cells):
    """Identify a complete natural ring in one sample. No terrain sent to the campaign."""
    frames, portals = {}, set()
    for x,y,z,state in cells:
        name = state.split("[")[0].removeprefix("minecraft:")
        if name == "end_portal":
            portals.add((x,y,z))
        if name == "end_portal_frame":
            fields = state.split("[")[-1].rstrip("]").split(",")
            if "eye=true" in fields or "eye=false" in fields:
                frames[x,y,z] = "eye=true" in fields
    offsets = [(i,j) for i in range(-2,3) for j in range(-2,3)
               if max(abs(i),abs(j))==2 and min(abs(i),abs(j))<2]
    for x,y,z in frames:
        # Find the middle of the north side, then require every other frame.
        rim = [(x+i,y,z+2+j) for i,j in offsets]
        if all(q in frames for q in rim):
            return dict(center=[x,y,z+2], filled=sum(frames[q] for q in rim),
                        active=sum((x+i,y,z+2+j) in portals for i in range(-1,2) for j in range(-1,2)))


def room_landing(cells):
    """Select an ordinary dry floor in the approach aisle of the fixture."""
    frame = ring(cells)
    check(frame and not frame["active"] and frame["filled"] < 12, "Missing inactive ring")
    x, y, z = frame["center"]
    blocks = {tuple(q[:3]): q[3].split("[")[0].removeprefix("minecraft:") for q in cells}
    for offset in (6, 7, 5, 4):
        for dx in (0, 1, -1):
            for dy in (-1, -2, 0, 1):
                a, b, c = x + dx, y + dy, z - offset
                if (blocks.get((a,b-1,c)) in {"stone_bricks","cracked_stone_bricks","mossy_stone_bricks"}
                        and all((a,b+i,c) not in blocks for i in range(2))
                        and not any(blocks.get((a+j,b+i,c+k)) in {"lava","water","fire"}
                                    for i in (-1,0,1) for j in (-1,0,1) for k in (-1,0,1))):
                    return [a+.5,b,c+.5]
    raise RuntimeError("No dry portal approach")


class Exhaustion:
    """Retire only supplied searches with an explicitly spent native budget."""

    def __init__(self):
        self.first = None

    def stalled(self, row):
        room = row.get("room") or {}
        count = room.get("roomSearch")
        if (room.get("roomBudgetExhausted") is not True or type(count) is not int
                or count <= 0 or count != room.get("roomBudget") or row.get("eyes") != 12
                or row.get("ring") or row.get("threats") or row.get("action")
                or row.get("plan") != "locate" or row.get("phase") not in ("retrying", "mission")
                or type(row.get("failures")) is not int):
            self.first = None
            return False
        if self.first is None or self.first[0] != count or row["failures"] < self.first[1]:
            self.first = count, row["failures"], row["elapsed"]
        return (row["phase"] == "retrying" and row["elapsed"] - self.first[2] >= 30
                and row["failures"] - self.first[1] >= 10)


def arrival_position(state):
    # Keep the in-process receipt identical to its JSON representation.
    return list(eye.verified_player(state))


class Proof:
    def __init__(self):
        self.center = self.initial = None
        self.filled = 0
        self.eyes = 12
        self.active = False
        self.last = -1

    def observe(self, row):
        t = row["elapsed"]
        check(self.last < t and math.isfinite(t), "Reordered sample")
        self.last = t
        check(0 < row["health"] <= 20, "Lost health")
        pos = eye.point(row["player"], 3)
        n = row["eyes"]
        check(type(n) is int and 0 <= n <= self.eyes, "Unexpected eye inventory")
        self.eyes = n
        r = row.get("ring")
        if not r:
            check(n == 12 or self.center is not None, "Eyes spent before observing a ring")
            return
        center = eye.point(r["center"],3)
        check(all(type(v) is int for v in center) and math.dist(pos,center)<17, "Out-of-range ring")
        filled, active = r["filled"], r["active"]
        check(type(filled) is int and self.filled <= filled <= 12 and type(active) is int
              and 0 <= active <= 9 and (not active or filled == 12), "Invalid ring state")
        if self.center is None:
            check(n == 12 and filled < 12 and not active, "Already activated")
            self.center, self.initial = center, filled
        check(center == self.center, "Changed ring")
        self.filled = filled
        if active == 9 and filled == 12 and n == self.initial:
            self.active = True

    def finish(self, row):
        check(self.active and self.filled == 12 and self.initial == row["eyes"] == self.eyes,
              "Missing activation or eye receipt")
        check(row["fromDimension"] == GROUND and row["dimension"] == END
              and row["transitions"] == 1 and row["health"] > 0 and self.last < row["elapsed"]
              and math.dist(eye.point(row["player"],3), (100,49,0)) < 12,
              "Missing live End arrival")
        return dict(eyesUsed=12-self.initial, remaining=self.eyes, seconds=row["elapsed"])


def speed_fields(speed):
    if speed is None:
        return {}
    check(isinstance(speed, dict) and set(speed) == {"rate", "multiplier"}
          and type(speed["rate"]) is int and speed["rate"] in (40, 60, 100, 200, 400, 1000)
          and type(speed["multiplier"]) in (int, float)
          and speed["multiplier"] == speed["rate"] / 20, "Invalid tick rate receipt")
    return {"speed": speed}


class Gallery(ocean.ArmoredOcean):
    base_kit = BASE
    kit = dict(BASE, **{item:1 for _,item in ocean.ArmoredOcean.gear.values()})
    policy = dict(goal="dragon", freshWorld=True, allowBreak=True, allowPlace=True,
                  sightLimitedStronghold=True, eyeReserve=0)
    header = dict(case="gallery", campaign=policy, supplied=True, creditsEligible=False)

    def checkpoint(self):
        return landing(self.control("blocks",-339,-27,-1381,-329,-18,-1371)["blocks"])

    def setup(self):
        super().setup()
        for command in ("gamemode creative @s", "tp @s " + " ".join(map(str, START))):
            self.guard()
            self.control("command", command)
        self.control("wait", 60)
        point = self.checkpoint()
        self.guard()
        self.control("command","tp @s "+" ".join(map(str,point)))
        self.control("wait",8)
        check(math.dist(self.guard()["player"]["position"], point) < .2, "Wrong checkpoint")
        for cmd in ocean.CHECKS[:2]:
            check(self.control("command",cmd)["chat"][-1:] == ["Test passed"], "Outside generated piece")
        self.control("command","gamemode survival @s")
        self.control("wait",10)
        # Only fixture setup may change the tick rate. Recheck the checkpoint
        # and establish both input cursors after the speed command settles.
        from qa_speed import accelerate
        self.speed = accelerate(self.native)
        pos = eye.verified_player(self.guard())
        check(math.dist(pos,point)<.25, "Moved before handoff")
        check(self.native("agent.campaign_status")["active"] is False, "Existing campaign")
        eye.emit("handoff", player=pos, piece=True, eyes=self.count(), **speed_fields(self.speed))
        self.crossings = 0
        self.last_guard = 0.

    def count(self):
        inv = self.control("inventory")
        check(inv["carried"] is None, "Carried cursor")
        return sum(n for k,n in inv["counts"].items() if k.removeprefix("minecraft:")=="ender_eye")

    def trace(self,cursors):
        for stream, cursor in cursors.items():
            page = self.control(stream,"--since",cursor)
            for e in page["events"]:
                cursor += 1
                check(cursor==e["seq"], "Trace gap")
                if stream=="input-log":
                    check(e["origin"]=="game" and e["kind"]!="command", "External input")
                elif e["event"]=="dimension":
                    check(not self.crossings and e["from"]==GROUND and e["to"]==END, "Wrong dimension")
                    self.crossings += 1
                else:
                    check(e["event"] not in ("world","user-input","death","teleport"),
                          f"Interrupted by {e['event']}")
            check(cursor==page["last"],"Incomplete trace")
            cursors[stream] = cursor

    def sample_delay(self, proof):
        if self.speed is None:
            return .15
        # Once the room is visible, avoid sleeping through the last eye
        # placement and the short walk into the newly active portal.
        return 0 if proof.center is not None else .15 / self.speed["multiplier"]

    def eye_receipt(self, s, frame, proof):
        eyes = sum(i["count"] for i in s["inventory"]
                   if i["item"].removeprefix("minecraft:")=="ender_eye")
        if (self.speed and frame and frame["active"] == 9 and frame["filled"] == 12
                and proof.center is not None and eyes > proof.initial):
            # The inventory snapshot can precede the enabling click while the
            # block sample follows it. Only a real second inventory read counts.
            eyes = self.count()
        return eyes

    def measure(self, seconds, reach=False):
        proof = Proof()
        transition_delay = .1 / (self.speed["multiplier"] if self.speed else 1)
        exhaustion = Exhaustion()
        cursors = {k:self.control(k)["last"] for k in ("events","input-log")}
        start = time.monotonic()
        try:
            self.native("agent.campaign_start",**self.policy)
            while time.monotonic()-start<seconds:
                self.trace(cursors)
                state = self.control("state")
                status = self.native("agent.campaign_status")
                check(status["active"] and not status.get("creativeSeen") and not status.get("respawns"),
                      "Campaign interrupted")
                if state["dimension"]==END:
                    if self.crossings and state["screen"]=="playing":
                        break
                    time.sleep(transition_delay)
                    continue
                if self.crossings:
                    time.sleep(transition_delay)
                    continue
                if time.monotonic() - self.last_guard >= 2:
                    if self.control("status")["server"]["dimension"] != GROUND:
                        continue
                    self.guard()
                    self.last_guard = time.monotonic()
                check(state["dimension"]==GROUND and state["gamemode"]=="survival","Left survival")
                s = self.native("game.get_state",entities=True)
                if s["dimension"]!=GROUND:
                    continue
                check(s["instance"]==eye.NAME and s["inWorld"] and not s["dead"] and not s["creative"],
                      "Invalid traveler")
                x,y,z=map(math.floor,s["position"])
                # Read-only snapshot for the referee. Only an entire ring counts.
                cells=self.control("blocks",x-9,y-5,z-9,x+9,y+5,z+9)["blocks"]
                frame = ring(cells)
                eyes = self.eye_receipt(s, frame, proof)
                if self.control("state")["dimension"]!=GROUND:
                    continue
                last = status.get("lastResult") or {}
                row=dict(elapsed=time.monotonic()-start,player=s["position"],health=s["health"],
                         survival=s.get("survival"), navigation=s.get("navigation"), food=s.get("food"),
                         failures=status.get("failureCount"), attempts=status.get("attempts"),
                         goal=(last.get("reply") or {}).get("goal"), plan=(last.get("next") or {}).get("kind"),
                         doorway=[b for b in cells if b[3].split("[")[0].endswith("_door")
                                  and b[1] in (y,y+1) and max(abs(b[0]-x),abs(b[2]-z))<=2],
                         eyes=eyes,
                         phase=status.get("phase"), action=last.get("action"),
                         room=(status.get("stronghold") or {}).get("ocean"),ring=frame,
                         combat=s.get("combat"),blocking=s.get("blocking"),
                         threats=[[e["type"],e["distance"]] for e in s["entities"] if e["hostile"]])
                eye.emit("step",**row)
                proof.observe(row)
                check(not exhaustion.stalled(row), "Native room search exhausted without a portal")
                delay = self.sample_delay(proof)
                if delay:
                    time.sleep(delay)
            else:
                raise RuntimeError("Gallery transit timeout")
        finally:
            self.native("agent.campaign_cancel")
        self.trace(cursors)
        state = self.control("state")
        server = self.control("status")["server"]
        bridge = self.native("mineagent.bridge_status")
        check(state["dimension"]==server["dimension"]==END and state["world"]==eye.WORLD
              and server["address"]=="local" and server["players"]==[server["name"]]==[bridge["player"]]
              and bridge["instance"]==eye.NAME and bridge["epoch"]==self.epoch and bridge["inWorld"]
              and not self.native("agent.campaign_status")["active"], "Wrong final session")
        end = dict(elapsed=time.monotonic()-start,player=arrival_position(state),
                   health=state["player"]["health"],eyes=self.count(),trace=cursors,
                   transitions=self.crossings,fromDimension=GROUND,dimension=END)
        self.trace(cursors)
        eye.verify_save(self.game,self.seed)
        check(end["elapsed"]<=seconds,"Trial timed out")
        eye.emit("arrival",**end)
        self.result=dict(proof.finish(end), **speed_fields(self.speed))
        return 0


class PortalRoom(Gallery):
    # Private fixture only. The autonomous controller sees the same goal as
    # Gallery, no socket positions or room navigation hints.
    header = dict(Gallery.header, case="portal_room")

    def checkpoint(self):
        return room_landing(self.control("blocks",-302,-25,-1382,-290,-15,-1368)["blocks"])


def audit(rows, portal_room=False):
    check(len(rows)>=8,"Incomplete trial")
    trial,equip,start,*steps,end,shutdown,passed=rows
    check(trial["event"]=="trial" and trial["seed"]==str(SEED) and trial["version"]
          and trial["kit"]==Gallery.kit and all(type(v) is int for v in trial["kit"].values())
          and trial["supplied"] is True and trial["creditsEligible"] is False
          and trial["case"]==("portal_room" if portal_room else "gallery") and trial["campaign"]==Gallery.policy
          and all(type(v)==type(Gallery.policy[k]) for k,v in trial["campaign"].items()),
          "Wrong trial policy")
    check(equip==dict(event="equipped",slots={slot:item for slot,(_,item) in Gallery.gear.items()})
          and start["event"]=="handoff" and start["piece"] is True and start["eyes"]==12
          and (math.dist(eye.point(start["player"],3),[-295.5,-21,-1378.5])<4 if portal_room else
               math.dist(eye.point(start["player"],3),START)<10 and -26<=start["player"][1]<=-20),
          "Missing verified handoff")
    proof=Proof()
    for row in steps:
        check(row["event"]=="step","Unexpected event")
        proof.observe(row)
    check(end["event"]=="arrival" and end["elapsed"]<=trial["seconds"]
          and all(type(end["trace"][k]) is int and end["trace"][k]>=0 for k in ("input-log","events"))
          and shutdown==dict(event="shutdown",exitCode=0),"Missing arrival or shutdown")
    check("speed" not in start or start["speed"] is not None, "Missing tick rate receipt")
    score=dict(proof.finish(end), **speed_fields(start.get("speed")))
    check(passed==dict(event="passed",supplied=True,creditsEligible=False,**score),"Mismatched verdict")
    return score


def main():
    os.umask(0o077)
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version",nargs="?")
    parser.add_argument("--audit",type=Path)
    parser.add_argument("--seconds",type=int,default=360)
    parser.add_argument("--portal-room",action="store_true")
    parser.add_argument("--agent-display",action="store_true")
    parser.set_defaults(seed=SEED, reach=False, max_error=0)
    args=parser.parse_args()
    if args.audit:
        eye.emit("verified",supplied=True,creditsEligible=False,**audit(ocean.boat.read(args.audit),args.portal_room))
        return
    check(args.version and 30<=args.seconds<=1200,"Expected version and 30–1200s")
    signal.signal(signal.SIGTERM,eye.interrupt)

    class Trial(PortalRoom if args.portal_room else Gallery):
        def measure(self,*a):
            value=super().measure(*a)
            Trial.score=self.result
            return value
    eye.run(args,trial_type=Trial)
    eye.emit("passed",supplied=True,creditsEligible=False,**Trial.score)


if __name__=="__main__":
    try:
        main()
    except (Exception,KeyboardInterrupt) as exc:
        eye.emit("failed",reason=str(exc))
        sys.exit(1)
