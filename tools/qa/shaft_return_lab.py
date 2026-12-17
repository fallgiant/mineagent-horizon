"""Supplied, vertically compressed S19 mine return in a disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 600 -- python3 -B -u tools/qa/shaft_return_lab.py VERSION [--baseline PREVIOUS_VERSION]

The capture was taken *after* excavation. Recreate its five cap columns,
not the resulting spiral. Use a blind survey to establish the mouth and
trigger the normal handle reserve. No coordinates are sent to the campaign.
Only paired runs measure a change in return time and horizontal travel.
"""
import argparse
import json
import math
import os
import signal
import sys
import time

def paired(candidate, version, cancelled):
    """A failed baseline cannot establish a speedup or erase the candidate's proof."""
    emit("candidate", proof=candidate)
    try:
        baseline = disposable(version, cancelled, scenario=lambda *a: trial(*a,False))
    except Exception as exc:
        return dict(event="verdict", supplied=True, creditsEligible=False, passed=False,
                    candidate=candidate, candidatePassed=True, baselineVersion=version,
                    baselinePassed=False, comparison=None, comparisonValid=False,
                    reason=f"Invalid comparison: baseline failed verification ({exc})")
    emit("baseline", proof=baseline)
    comparison = compare(baseline, candidate)
    return dict(candidate, baselineVersion=version, comparison=comparison,
                candidatePassed=True, baselinePassed=True, comparisonValid=True)


if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

from shaft_lab import (DEPTH, KIT, PICK, POLICY, X, Y, Z, audit, check, disposable,
                       emit, field, field_lab, mq, playing_tick, sample)

BOTTOM, TOP = Y-DEPTH, 90
START = [X+.5, Y, Z+.5]
GOAL = dict(POLICY, seconds=195)
SUPPLY = dict(KIT, dirt=48)
# credits7-s19-shaft.json, relative to (-369,-4,917), dry surface Y73.
# Map vein starts onto 28 rises, keeping both layers of each cap.
BANDS = [(0, 0, 48, "iron_ore"), (1, 0, 48, "iron_ore"), (1, 0, 15, "gravel"),
         (-1, 0, 35, "copper_ore"), (-1, 0, 38, "coal_ore"), (0, 1, 59, "coal_ore")]
# Keep gravel above the warm-up descent and a rock spacer between
# copper and coal so compression cannot merge the two veins.
HEIGHT = {15:73, 35:76, 38:79, 48:82, 59:85}
CAPS = {(X+dx, HEIGHT[y]+i, Z+dz): block
        for dx, dz, y, block in BANDS for i in (0, 1)}
# A single shallow recess biases the old cheapest-step heuristic toward
# copper. It does not provide a walkable exit or open the descent column.
RECESS = (X-1, BOTTOM+2, Z)


def observe():
    rows = mq.ctl("blocks", X-2, BOTTOM-1, Z-2, X+2, TOP+1, Z+2)["blocks"]
    return {tuple(r[:3]): r[3].removeprefix("minecraft:").split("[")[0] for r in rows}


def terrain():
    cells = {(x,y,z): "stone" for x in range(X-2,X+3)
             for y in range(BOTTOM-1, TOP) for z in range(Z-2,Z+3)}
    for p in ((X,Y,Z), (X,Y+1,Z), RECESS):
        del cells[p]
    cells.update(CAPS)
    return cells


def setup(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    field.reset()
    playing_tick(proc, epoch, cancelled)
    field.cmd(f"fill {X-12} {BOTTOM-7} {Z-12} {X+12} {TOP-1} {Z+12} stone")
    field.cmd(f"fill {X-12} {TOP} {Z-12} {X+12} {TOP+10} {Z+12} air")
    field.cmd(f"fill {X} {Y} {Z} {X} {Y+1} {Z} air")
    field.cmd(f"setblock {field.xyz(RECESS)} air")
    for p, block in CAPS.items():
        field.cmd(f"setblock {field.xyz(p)} {block}")
    field.cmd(f"tp @s {field.xyz(START)} 0 0")
    field.ticks(10)
    field.cmd("kill @e[type=minecraft:item,distance=..20]")
    field.supply(**SUPPLY)
    field.cmd(f"item replace entity @s hotbar.8 with minecraft:{PICK}")
    field.ticks(6)
    field.server_items(PICK, 1, slots="hotbar.8")
    check(observe() == terrain(), "Wrong starting cap or shaft")
    playing_tick(proc, epoch, cancelled)
    hint = mq.call("agent.progression", **dict(GOAL, goal="dragon", creditsRun=True, pinnedGather=True))["next"]
    check(hint["kind"] == "scout" and "iron_ore" in hint["lookFor"] and hint["nearbyMatches"] == 0,
          ("No blind iron start", hint))
    emit("fixture", epoch=epoch, hint=hint, policy=GOAL,
         origin=START, caps=[[*p,block] for p,block in CAPS.items()], kit=SUPPLY, pick=PICK)


def verify(rows, epoch, page, cells, candidate=True):
    first, last = rows[0], rows[-1]
    check(first["ground"] and not first["running"] and math.dist(first["pos"], START)<.03,
          "Wrong origin")
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= last["cursor"]
          and [e["id"] for e in events] == list(range(first["cursor"]+1, page["cursor"]+1))
          and sum(e["type"] == "campaign_started" for e in events) == 1
          and not any(e["type"] in ("player_died","navigation_started","world_left","disconnected")
                      for e in events), "Interrupted or incomplete campaign")
    prev = first
    bottom = landed = None
    down = False
    cuts, pillars, columns = set(), set(), []
    travel = 0.
    for i,r in enumerate(rows):
        x,y,z = r["pos"]
        dt = r["tick"]-prev["tick"]
        check(0<=dt<=24 and r["cursor"]>=prev["cursor"] and r["hp"]==20 and r["air"]==300
              and not r["wet"] and BOTTOM-.02<=y<=TOP+1.4 and math.hypot(x-X-.5,z-Z-.5)<7
              and math.dist(prev["pos"],r["pos"])<=1.1+.42*dt, ("Unsafe or missing sample", r))
        if i:
            check(r["running"] == (landed is None), "Campaign stopped early or restarted")
        if landed:
            check(r["ground"] and abs(y-TOP)<.02, "Unstable arrival")
        move = (r["move"] or {}).get("kind")
        if bottom is None:
            check(math.hypot(x-X-.5,z-Z-.5)<.49, "Changed descent column")
            down |= r["strategy"]=="shaft_down" and move=="downward"
            if r["ground"] and abs(y-BOTTOM)<.02:
                bottom = r["tick"]
                columns.append((X,Z))
        elif not landed:
            travel += math.hypot(x-prev["pos"][0],z-prev["pos"][2])
            check(move!="downward" and r["strategy"]!="shaft_down" or abs(y-BOTTOM)<.02,
                  "Restarted descent")
            if r["handles"]:
                if r["strategy"]=="cut_return_step" and move=="ascend":
                    cuts.add(r["tick"])
                if r["strategy"]=="shaft_up" and move=="pillar":
                    pillars.add(math.floor(y))
            if r["ground"] and abs(y-round(y))<.02:
                column = math.floor(x), math.floor(z)
                if not columns or columns[-1]!=column:
                    columns.append(column)
                if abs(y-TOP)<.02:
                    landed = r["tick"]
        prev = r
    check(down and bottom and landed and last["tick"]-landed>=8 and not last["running"]
          and cuts and columns, "Missing autonomous descent, rising cut or stable return")
    check(all(cells.get(p)==v for p,v in CAPS.items()), "Ore or gravel cap disturbed")
    if candidate:
        check(columns == [(X,Z),(X,Z-1)] and len(pillars)>=TOP-BOTTOM-3 and travel<2.5,
              ("Expected one offset and sustained pillar", columns, sorted(pillars), travel))
        # The original descent and one adjacent pillar are the only allowed changes.
        expected = terrain()
        for y in range(BOTTOM,Y):
            del expected[X,y,Z]
        for y in range(BOTTOM+1,TOP):
            p = (X,y,Z-1)
            check(cells.get(p) in ("dirt","cobblestone"), ("Missing pillar receipt",p))
            expected[p] = cells[p]
        check(cells==expected, "Unexpected cut or placement in shaft envelope")
    return dict(returnTicks=landed-bottom, rise=TOP-BOTTOM, horizontalBlocks=round(travel,3),
                columns=columns, pillarLevels=len(pillars), capsPreserved=len(CAPS), bottomTick=bottom,
                arrivalTick=landed, singleOffsetRequired=candidate)


def trial(proc, epoch, cancelled, candidate):
    setup(proc, epoch, cancelled)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample(proc,epoch,cancelled,False)]
    after, events = rows[0]["cursor"], []
    check(mq.call("agent.campaign_start", **GOAL)["active"] is True, "Campaign refused")
    deadline = time.monotonic()+180
    while time.monotonic()<deadline:
        time.sleep(.04)
        r = sample(proc,epoch,cancelled,True)
        rows.append(r)
        if len(rows)%8==0:
            audit(cursors)
        if r["cursor"]-after>=64:
            page = mq.call("agent.wait",after=after,all=True,limit=128)
            check(page["epoch"]==epoch and page["truncated"] is False, "Missing campaign history")
            events.extend(page["events"])
            after = page["cursor"]
        if r["ground"] and abs(r["pos"][1]-TOP)<.02:
            break
    else:
        raise RuntimeError("No autonomous return in 180 seconds")
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign refused cancellation")
    stop = rows[-1]["tick"]
    deadline = time.monotonic()+5
    while rows[-1]["tick"]-stop<8:
        check(time.monotonic()<deadline,"Frozen landing")
        time.sleep(.06)
        rows.append(sample(proc,epoch,cancelled,False))
    cells = observe()
    page = mq.call("agent.wait",after=after,all=True,limit=128)
    page["events"] = events+page["events"]
    audit(cursors)
    emit("history", candidate=candidate, page=page,
         capChanges=[dict(pos=p, before=name, after=cells.get(p, "air"))
                     for p,name in CAPS.items() if cells.get(p) != name])
    proof = verify(rows,epoch,page,cells,candidate)
    # Independent server confirmation only after the campaign and audit.
    for p,name in CAPS.items():
        field.expect(p,name)
    return proof


def compare(old, new):
    check(old["version"]!=new["version"] and old["rise"]==new["rise"]
          and old["returnTicks"]>new["returnTicks"] and old["horizontalBlocks"]>new["horizontalBlocks"]
          and len(old["columns"])>len(new["columns"]), "No paired reduction in time and spiral motion")
    return dict(ticksSaved=old["returnTicks"]-new["returnTicks"],
                horizontalSaved=round(old["horizontalBlocks"]-new["horizontalBlocks"],3))


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--baseline")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig,cancel)
    try:
        result = disposable(args.version, lambda: interrupted, scenario=lambda *a: trial(*a,True))
        result["comparison"] = None
        if args.baseline:
            result = paired(result, args.baseline, lambda: interrupted)
        print(json.dumps(result), flush=True)
        if not result["passed"]:
            sys.exit(1)
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
