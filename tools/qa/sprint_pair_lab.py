"""Paired straight-line sprint and explicit walk regression, disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 360 -- python3 -B -u tools/qa/sprint_pair_lab.py VERSION

The supplied destination is identical in both legs. This tests the real
navigator, without campaign selection. Measure game ticks, never wall FPS.
"""
import argparse
import json
import math
import os
import re
import signal
import sys
import time

if __name__=="__main__":
    os.environ["MQ_INSTANCE"]="mineagent-lab-2"

from surface_parkour_lab import field, field_lab, mq, X, Y, Z, check, audit, emit, disposable

START = [X+.5,Y,Z+.5]
END = [X+40,Y,Z]
GOAL = dict(type="block",pos=END)
FLAGS = dict(x=END[0],y=Y,z=Z,allowBreak=False,allowPlace=False,allowParkour=False,
             allowWater=False,maxFall=0)
STATS = {"sp_run":"sprint_one_cm", "sp_walk":"walk_one_cm"}


def terrain():
    cells = mq.ctl("blocks", X-2,Y-1,Z-2, X+43,Y+2,Z+2)["blocks"]
    check({tuple(b[:3]): b[3].removeprefix("minecraft:") for b in cells} ==
          {(x,Y-1,z):"stone" for x in range(X-2,X+44) for z in range(Z-2,Z+3)},
          "Flat lane, shoulders or headroom changed")


def setup():
    field.reset()
    field.cmd(f"fill {X-6} {Y} {Z-6} {X+46} {Y+6} {Z+6} air")
    field.cmd(f"fill {X-6} {Y-2} {Z-6} {X+46} {Y-1} {Z+6} stone")
    for objective,stat in STATS.items():
        field.cmd(f"scoreboard objectives add {objective} minecraft.custom:minecraft.{stat}")


def scores():
    values = {}
    for key in STATS:
        reply = field.cmd(f"scoreboard players get @s {key}")
        match = re.search(r"\bhas (\d+)\b", (reply.get("chat") or [""])[-1])
        check(match, ("Missing server stat",key))
        values[key] = int(match[1])
    return values


def check_frames(frames):
    check(frames and math.dist(frames[0]["position"],START)<.01, "Wrong start")
    for f in frames:
        x,y,z = f["position"]
        check(f["on_ground"] and not f["effects"] and f["health"]==20
              and abs(y-Y)<.001 and abs(z-Z-.5)<.12 and X<=x<X+41,
              "Unsupported, damaged, boosted or off course")
    for a,b in zip(frames,frames[1:]):
        dx = b["position"][0]-a["position"][0]
        check(b["tick"]==a["tick"]+1 and -.002<=dx<=.32, "Missing tick or discontinuous motion")
    check(len(frames)>=9 and all(math.floor(f["position"][0])==END[0] for f in frames[-9:]),
          "No eight-tick finish hold")


def verify(allow, frames, stats, history, after, epoch):
    check_frames(frames)
    events = history["events"]
    check(history["epoch"]==epoch and history["truncated"] is False
          and [e["id"] for e in events]==list(range(after+1,history["cursor"]+1))
          and [e["type"] for e in events if e["type"].startswith("navigation_")]
              ==["navigation_started","navigation_arrived"]
          and not any(e["type"] in ("block_mined","block_placed","player_hurt","player_died",
                                    "disconnected","campaign_started","stopped") for e in events),
          "Incomplete or interrupted navigation history")
    for e in events:
        if e["type"]=="navigation_started":
            check(e["data"]["goal"]==GOAL,"Wrong navigation target")
        if e["type"]=="navigation_arrived":
            check(e["data"]["position"]==END,"Wrong native arrival")
    # Interpolate equal crossing planes, excluding acceleration and braking.
    def crossing(plane):
        for a,b in zip(frames,frames[1:]):
            x1,x2 = a["position"][0], b["position"][0]
            if x1 < plane <= x2:
                return a["tick"]+(plane-x1)/(x2-x1)
        raise RuntimeError("Missing distance gate")
    times = [crossing(START[0]+i) for i in range(4,37,4)]
    splits = [b-a for a,b in zip(times,times[1:])]
    run,walk = stats["sp_run"],stats["sp_walk"]
    check(3800<=run+walk<=4200, "Server distance disagrees with lane")
    if allow:
        check(run>=3500 and all(13<=dt<=16.5 for dt in splits), "Sprint interrupted or too slow")
    else:
        check(run==0 and all(17.5<=dt<=20.5 for dt in splits), "Sprint opt-out or walk pace failed")
    return dict(allowSprint=allow, serverCm=stats, splits=splits, ticks=times[-1]-times[0],
                blocksPerSecond=640/(times[-1]-times[0]), frames=len(frames))


def compare(fast,slow):
    check(fast["allowSprint"] is True and slow["allowSprint"] is False and
          fast["ticks"]<=.86*slow["ticks"], "Less than 14 percent saved on matched lane")
    return dict(sprint=fast,walk=slow,savedTicks=slow["ticks"]-fast["ticks"],
                secondsSavedAt20TPS=(slow["ticks"]-fast["ticks"])/20)


def leg(proc,epoch,cancelled,allow):
    field_lab.session(proc,epoch)
    field.cmd(f"tp @s {field.xyz(START)} -90 0")
    field.ticks(18)
    for key in STATS:
        field.cmd(f"scoreboard players set @s {key} 0")
    check(scores()==dict.fromkeys(STATS,0), "Nonzero starting distance")
    terrain()
    p = field.player()
    check(p["health"]==p["food"]==20 and p["on_ground"] and not p["effects"]
          and math.dist(p["position"],START)<.01 and math.hypot(*p["velocity"][::2])<.01,
          "Unfair start")
    args = dict(FLAGS,allowSprint=allow)
    emit("leg",args=args)
    after = mq.call("game.get_state",entities=False)["cursor"]
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    frames = []

    def capture(action):
        result = mq.call("mineagent.bridge_status",course=action)
        check(result["instance"]==field_lab.NAME and result["epoch"]==epoch and result["inWorld"]
              and isinstance(result.get("course"),list), "Lost native tick stream")
        batch = result["course"]
        for f in batch:
            if frames and frames[-1]["tick"]==f["tick"]:
                check(frames[-1]==f, "Conflicting tick")
            else:
                frames.append(f)
        if batch:
            emit("frames", allowSprint=allow, samples=batch)

    capture("start")
    try:
        deadline = time.monotonic()+24
        # First record stationary frames, especially after the sprint leg.
        while not frames:
            check(not cancelled() and time.monotonic()<deadline, "No start frame")
            time.sleep(.05)
            capture("read")
        receipt = mq.call("baritone.goto",**args)
        check(receipt["started"] and receipt["goal"]==GOAL, "Route refused")
        moving = False
        while time.monotonic()<deadline:
            check(not cancelled(), "Interrupted")
            field_lab.session(proc,epoch)
            nav = mq.call("baritone.get_status")
            capture("read")
            audit(cursors)
            check(nav["state"] in ("moving","arrived") and nav["goal"]==GOAL
                  and not nav["paused"] and nav["blocksBroken"]==nav["blocksPlaced"]==0
                  and all(nav[k]==v for k,v in FLAGS.items() if k not in ("x","y","z")),
                  ("Failed route or changed permissions",nav))
            if nav["state"]=="moving":
                check(nav["task"]=="goto" and (nav["next"] or {}).get("kind") in (None,"traverse"),
                      "Unexpected movement")
                moving = True
            elif len(frames)>=9 and all(math.floor(f["position"][0])==END[0] for f in frames[-9:]):
                check(moving,"No live navigation")
                break
            time.sleep(.12)
        else:
            raise RuntimeError("No stable arrival")
    finally:
        mq.call("mineagent.bridge_status",course="stop")
    history = mq.call("agent.wait",after=after,all=True,limit=128)
    field_lab.session(proc,epoch)
    audit(cursors)
    terrain()
    stats = scores()
    emit("receipt", allowSprint=allow, serverCm=stats, final=nav)
    return verify(allow,frames,stats,history,after,epoch)


def trial(proc,epoch,cancelled):
    field_lab.session(proc,epoch)
    setup()
    return compare(leg(proc,epoch,cancelled,True),leg(proc,epoch,cancelled,False))


if __name__=="__main__":
    os.umask(0o077)
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    interrupted=False

    def cancel(signum,frame):
        global interrupted
        interrupted=True

    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig,cancel)
    try:
        print(json.dumps(disposable(parser.parse_args().version,lambda:interrupted,scenario=trial)),flush=True)
    except Exception as exc:
        emit("verdict",passed=False,reason=str(exc))
        sys.exit(1)
