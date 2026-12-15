"""Disposable FleetLab regression for the low-roof credits5 flood.

eval "$(agentdesk env)"
python3 -B -u tools/qa/flood_lab.py VERSION [--rotation 0]

The default runs all four quarter turns. The initial resource is already
carried. The only navigation request is the dry endpoint after the automatic
escape, never a path through the water. This is not a credits result.
"""
import argparse
import math
import os
from pathlib import Path
import signal
import tempfile
import time

import course_lab as course
import eye_lab as eye
import field
from field import check
import mq
from portal_lab import emit, identity

NAME = course.NAME
BASE = field.X, field.Y+2, field.Z
LIP = (-1, 1, -1)
END = (-7, 1, -1)
# Offsets from (-167,46,-397) in credits5-flood.json. Keep the source on a
# shelf so a single cell feeds the spill in place of the full upstream lake.
PROFILE = {
    (0, -1, 0): "water[level=8]", (0, 0, 0): "water[level=1]",
    (0, 1, 0): "air", (0, 2, 0): "stone",
    (0, -1, -1): "stone", (0, 0, -1): "water[level=8]",
    (0, 1, -1): "water[level=1]", (0, 2, -1): "air",
    (1, 1, -1): "water[level=0]", (1, 2, -1): "stone",
    LIP: "air", (-1, 2, -1): "air", (-1, 0, -1): "stone",
    (-1, 1, 0): "stone", END: "air", (-7, 0, -1): "stone",
}


def rotate(p, turns):
    x,y,z = p
    for _ in range(turns % 4):
        x,z = -z,x
    return x,y,z


def pos(p, turns):
    return tuple(a+b for a,b in zip(BASE, rotate(p, turns)))


def cell(player, turns):
    return rotate(tuple(math.floor(a)-b for a,b in zip(eye.point(player,3),BASE)), -turns)


def fixture(turns):
    def fill(a,b,block):
        return f"fill {field.xyz(pos(a,turns))} {field.xyz(pos(b,turns))} {block}"
    return [
        fill((-8,-2,-2),(2,4,1),"stone"),
        fill((0,-1,0),(0,1,0),"air"),
        fill((0,0,-1),(0,2,-1),"air"),
        fill(END,(-1,2,-1),"air"),
        f"setblock {field.xyz(pos((1,1,-1),turns))} water",
    ]


def stages(turns):
    return [dict(goal="resource", item="birch_log", count=1, freshWorld=True,
                 allowBreak=False, allowPlace=False),
            dict(goal="route", waypoints=[dict(zip("xyz", pos(END,turns)))],
                 allowBreak=False, allowPlace=False, allowWater=False)]


def verify_profile(turns):
    for p, expected in PROFILE.items():
        field.expect(pos(p,turns), expected)


def verify(rows, turns):
    check(len(rows) >= 4, "Insufficient escape telemetry")
    swim = dry = None
    prior = -1
    for row in rows:
        t = row["seconds"]
        check(prior < t <= 30 and row["health"] == 20 and row["air"] > 0,
              "Invalid time or unsafe escape")
        prior = t
        x,y,z = cell(row["player"],turns)
        if row["wet"] and row["phase"] == "swimming_ashore" and (x,z) == (0,0) and y in (-1,0):
            swim = t if swim is None else swim
        if swim is not None and not row["wet"] and row["ground"] and y == 1 and z == -1:
            if dry is None and -2 <= x <= -1:
                dry = t
        if dry is not None:
            check(not row["wet"], "Slipped back into the current")
    last = rows[-1]
    check(swim is not None and dry is not None and swim < dry < prior
          and last["ground"] and cell(last["player"],turns) == END
          and last["phase"] == "completed" and last["complete"] is True
          and last["active"] is False and last["stage"] == 2,
          "Missing automatic escape, dry turn or completed onward route")
    return dict(swimming=swim, dry=dry, arrived=prior, minAir=min(r["air"] for r in rows))


def settle(turns):
    # A control-socket wait is itself audited input. Preserve the original
    # twelve-tick hold even when the client is lagging or paused.
    start = time.monotonic()
    first = prior = None
    while True:
        state = field.guard()
        player = eye.verified_player(state)
        tick = state["ticks"]
        check(type(tick) is int and tick >= 0 and (prior is None or tick >= prior)
              and state["paused"] is False, "Interrupted settlement clock")
        check(cell(list(player), turns) == END and state["player"]["on_ground"]
              and state["player"]["health"] == 20, "Not settled on the far dry floor")
        prior = tick
        if first is None:
            first = tick
        elapsed = time.monotonic() - start
        check(elapsed <= 8, "Settlement timed out")
        if elapsed >= .65 and tick-first >= 12:
            return player, tick-first
        time.sleep(.08)


class Flood(eye.Trial):
    # Reuse EyeLab's exact contiguous input/event audit with FleetLab ownership.
    def control(self, *args):
        check(course.owns_control(self.proc,NAME), "Lost flood client")
        reply = mq.ctl(*args, instance=NAME)
        check(isinstance(reply,dict) and not reply.get("error") and reply.get("ok",True),reply)
        return reply

    def sample(self, start):
        s = mq.call("game.get_state", entities=False)
        c = mq.call("agent.campaign_status")
        b = mq.call("mineagent.bridge_status")
        check(b["instance"] == s["instance"] == NAME and b["epoch"] == self.epoch
              and b["inWorld"] and s["inWorld"] and s["dimension"] == eye.OVERWORLD
              and not s["dead"] and not s["creative"] and not c.get("creativeSeen")
              and not c.get("respawns"), "Interrupted escape")
        motion = b["adapter"]["motion"].split()
        check(any(m in motion for m in ("water=false","water=true"))
              and "lava=false" in motion and "fire=false" in motion, "Unknown fluid state")
        return dict(seconds=time.monotonic()-start,player=s["position"],air=s["air"],
                    health=s["health"],ground=s["onGround"],wet="water=true" in motion,
                    **{k:c[k] for k in ("active","complete","phase","stage")})

    def run_case(self, turns):
        identity(self.proc,self.epoch)
        field.reset()
        field.tp(field.X+7,field.Y,field.Z+7)
        field.ticks(4)
        field.supply(birch_log=1)
        for text in fixture(turns):
            identity(self.proc,self.epoch)
            self.control("command",text)
        field.ticks(45)
        verify_profile(turns)
        identity(self.proc,self.epoch)
        # Face into the flow with the original off-centre heel against the wall.
        dx,_,dz = rotate((.016,0,.199),turns)
        x,y,z = BASE
        self.control("command",f"tp @s {x+.5+dx} {y+.199} {z+.5+dz} {-186.76+90*turns} 15")
        field.ticks(2)
        check(field.player()["block_pos"] == list(BASE), "Missed low roof spawn")
        cursors = {k:self.control(k)["last"] for k in ("input-log","events")}
        start = time.monotonic()
        rows = []
        emit("prepared",rotation=turns,epoch=self.epoch,stages=stages(turns),origin=BASE)
        try:
            reply = mq.call("agent.campaign_start", stages=stages(turns),seconds=30)
            check(reply.get("active"),reply)
            due = start+1
            while time.monotonic()-start < 30:
                row = self.sample(start)
                rows.append(row)
                emit("movement",rotation=turns,**row)
                if not row["active"]:
                    break
                if time.monotonic() >= due:
                    identity(self.proc,self.epoch)
                    self.audit(cursors)
                    due = time.monotonic()+1
                time.sleep(.08)
        finally:
            if course.owns_control(self.proc,NAME):
                mq.call("agent.campaign_cancel")
        self.audit(cursors)
        score = verify(rows,turns)
        player,score["settledTicks"] = settle(turns)
        self.audit(cursors)
        identity(self.proc,self.epoch)
        verify_profile(turns)
        x,y,z = pos(END,turns)
        for text in ("execute if block ~ ~ ~ air if block ~ ~1 ~ air if block ~ ~-1 ~ stone",
                     f"execute positioned {x+.5} {y} {z+.5} if entity @s[distance=..0.71]"):
            expected = "Test passed. Count: 1" if "entity" in text else "Test passed"
            chat = self.control("command",text)["chat"]
            check(chat[-1:] == [expected],(text,chat))
        field.server_items("birch_log",1)
        emit("verified",rotation=turns,player=player,trace=cursors,**score)


def run(version, rotations):
    course.private_display()
    folder = course.build(version)
    cache = course.CACHE
    cache.mkdir(mode=0o700,parents=True,exist_ok=True)
    check(cache.resolve()==cache and cache.stat().st_uid==os.getuid()
          and not cache.stat().st_mode & 0o022, "Unsafe flood workspace")
    with tempfile.TemporaryDirectory(dir=cache,prefix="flood-") as home, \
         tempfile.TemporaryDirectory(dir="/tmp",prefix="flood-") as tmp:
        game,runtime = Path(home),Path(tmp)
        course.copy_world(game)
        previous = mq.RUN,mq.INSTANCE,field.INSTANCE
        mq.RUN,mq.INSTANCE,field.INSTANCE = runtime/"horizon-mineagent",NAME,NAME
        try:
            mq.RUN.mkdir(mode=0o700)
            proc = course.launch(game,folder,runtime)
            try:
                course.wait_course(proc,lambda:False)
                trial = Flood(proc,game,None)
                trial.epoch = identity(proc)
                for turns in rotations:
                    trial.run_case(turns)
            finally:
                course.shutdown(proc,NAME)
            check(proc.returncode==0,"Flood client failed to exit cleanly")
        finally:
            mq.RUN,mq.INSTANCE,field.INSTANCE = previous


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--rotation",type=int,choices=range(4))
    args = parser.parse_args()
    rotations = list(range(4)) if args.rotation is None else [args.rotation]
    signal.signal(signal.SIGTERM,eye.interrupt)
    try:
        run(args.version,rotations)
    except (Exception,KeyboardInterrupt) as exc:
        emit("failed",reason=str(exc))
        return 1
    emit("passed",rotations=rotations,version=args.version,fixture=True,creditsEligible=False)
    return 0


if __name__ == "__main__":
    os.umask(0o077)
    raise SystemExit(main())
