"""Read-only diagnostics for supplied dimension_lab and end_arena End runs.

python3 -B tools/qa/dragon_report.py ~/.cache/horizon-mineagent/logs/dimension{4,5}.jsonl

One JSON object per file. Distances use sampled block positions. Windows and
pauses span first to last matching observation. Durations by action assign
the following interval to the latest reported action, which can be stale.
Gaps over 2.5 seconds split intervals. Inactivity means no observed position,
attack counter, supply changes, healing, cap clearance, cycle use or boss HP loss.
It cannot distinguish aiming or waiting from an actual control stall.
Inventory decreases are not proof of a hit. Health changes are sampled net
deltas, not damage attribution. The optional faster witness uses game ticks
without converting to wall time. No score or outcome is computed here.
"""
import argparse
from collections import Counter
import json
import math
from pathlib import Path

GAP = 2.5
WINDOW = {1: "strafe", 2: "approach", 3: "landing", 4: "takeoff",
          5: "perch", 6: "perch", 7: "perch", 9: "dying"}


def number(x):
    if type(x) not in (int, float) or not math.isfinite(x):
        raise ValueError("Expected finite number")
    return x


def radius(r):
    x, _, z = r["pos"]
    return math.hypot(number(x), number(z))


def action(r):
    return (r.get("last") or {}).get("action") or r.get("phase") or "unknown"


def windows(rows, clock, limit, key):
    previous = start = None
    label = None
    for r in rows:
        value = key(r)
        if start is not None and (label != value or r[clock]-previous[clock] > limit):
            yield label, start, previous
            start = None
        if value is not None and start is None:
            start, label = r, value
        previous = r
    if start is not None:
        yield label, start, previous


def span(first, last):
    return dict(start=first["seconds"], end=last["seconds"], seconds=last["seconds"]-first["seconds"],
                pos=first["pos"], action=action(first))


def summarize_boss(frames, ticks=False):
    clock, limit = ("tick",8) if ticks else ("seconds",GAP)
    injured = healed = 0
    hp = []
    previous = None
    for r in frames:
        t = number(r[clock])
        if previous and t < previous[clock]:
            raise ValueError("Out of order witness")
        if r.get("hp") is not None:
            hp.append(number(r["hp"]))
            if (previous and previous.get("hp") is not None and r.get("boss") is not None
                    and r["boss"] == previous.get("boss") and t-previous[clock] <= limit):
                delta = r["hp"]-previous["hp"]
                injured += max(0,-delta)
                healed += max(0,delta)
        previous = r
    def label(r):
        phase = WINDOW.get(r.get("phase"))
        return (phase,r.get("boss")) if phase else None
    runs = [dict(window=k[0], start=a[clock], end=b[clock], duration=b[clock]-a[clock],
                 hpStart=a.get("hp"), hpEnd=b.get("hp"),
                 **({} if ticks else dict(centerDistance=radius(a), playerHP=a["hpPlayer"],
                                           cycle=a["cycle"])))
            for k,a,b in windows(frames,clock,limit,label)]
    info = dict(unit=clock, observations=len(hp), windows=runs, observedLoss=injured, observedHealing=healed,
                first=hp[0] if hp else None, minimum=min(hp,default=None), lastSeen=hp[-1] if hp else None)
    if ticks:
        info["bedSightings"] = [dict(start=a[clock], end=b[clock], pair=a["beds"], phase=a["phase"])
                                for _,a,b in windows(frames,clock,limit,
                                    lambda r:r["beds"] if len(r.get("beds") or []) == 2 else None)]
    return info


def repeated_goals(samples):
    """Count separate runs of reported destinations, never duplicate polling."""
    def destination(r):
        if action(r) == "baritone.goto":
            reply = (r.get("last") or {}).get("reply") or {}
            pos = (reply.get("goal") or {}).get("pos")
            if isinstance(pos,list) and len(pos)==3:
                return tuple(number(x) for x in pos)
    seen = {}
    for goal, start, end in windows(samples,"seconds",GAP,destination):
        seen.setdefault(goal,[]).append(start["seconds"])
    return [dict(goal=list(k),started=v) for k,v in seen.items() if len(v)>1]


def summarize(rows):
    if not rows or rows[0]["event"] != "platform" or rows[0].get("supplied") is not True:
        raise ValueError("Expected a supplied End platform")
    header = rows[0]
    counts = Counter(r["event"] for r in rows)
    if (any(counts[k]>1 for k in ("platform","result","cycle_trace","restored","verdict"))
            or not header.get("epoch") or any(r.get("epoch",header["epoch"]) != header["epoch"] or r.get("creditsEligible")
                   or r.get("supplied") is False for r in rows)):
        raise ValueError("Mixed or conflicting trial scope")
    samples = [r for r in rows if r["event"] == "sample"]
    if not samples:
        raise ValueError("No End samples")
    events = {r["event"]:r for r in rows}
    result = events.get("result",{})
    campaign = result.get("campaign",{})
    frames, risk, gaps, drops = [], [], [], []
    clear = [number(r["seconds"]) for r in rows if r["event"]=="cleared_cap"]
    marks = {}
    by_action = Counter()
    lowest = min(samples,key=radius)
    best = math.inf
    horizontal = retreat = lost = healing = 0
    stock = {k:dict(start=header["inventory"].get(item,0), lastAlive=None, decreases=0, gains=0)
             for k,item in (("arrows","arrow"),("beds","white_bed"))}
    before = None
    anchors = {}
    longest = {}
    for r in samples:
        if r["dimension"]!="minecraft:the_end":
            raise ValueError("Unexpected dimension")
        t = number(r["seconds"])
        if t < 0 or before and t <= before["seconds"]:
            raise ValueError("Non-monotone samples")
        dist = radius(r)
        boss = r.get("dragon") or {}
        health = number(r["hp"])
        cycle = (r.get("dragonCycle") or {}).get("status")
        frames.append(dict(seconds=t, phase=boss.get("phase"), hp=boss.get("health"),
                           boss=boss.get("id"), pos=r["pos"], hpPlayer=health, cycle=cycle))
        for k,v in [("island",r.get("island")),("bossVisible",boss.get("id") is not None),
                    ("within40",dist<=40),("within10",dist<=10),("within5",dist<=5),
                    ("firstBed",cycle in ("placed","verifying","verified_hit")),
                    ("exit",r.get("exitSeen")),("winScreen",r["screen"]=="win")]:
            if v:
                marks.setdefault(k,t)
        flags = []
        if r.get("selfDefense") or r.get("phase") in ("evading_mobs","retreat","self_defense"):
            flags.append("defense")
        if action(r) == "player.eat":
            flags.append("eating")
        if cycle == "unsafe":
            flags.append("unsafe_cycle")
        if health <= 10:
            flags.append("low_health")
        if r["screen"]=="dead" or not health:
            flags.append("death")
        gap = t-before["seconds"] if before else 0
        connected = before and gap<=GAP
        if before and not connected:
            gaps.append([before["seconds"],t])
        alive = r["screen"]!="dead" and health>0
        changed = False
        if alive:
            for k,s in stock.items():
                if r.get(k) is None:
                    continue
                n = number(r[k])
                base = before.get(k) if connected and before["hp"]>0 else s["start"] if not before and t<=GAP else None
                if base is not None:
                    s["decreases"] += max(0,base-n)
                    s["gains"] += max(0,n-base)
                    changed |= n!=base
                s["lastAlive"] = n
        if connected:
            previous = before["pos"]
            step = math.hypot(r["pos"][0]-previous[0],r["pos"][2]-previous[2])
            horizontal += step
            retreat += max(0,dist-radius(before))
            by_action[action(before)] += gap
            delta = health-before["hp"]
            lost += max(0,-delta)
            healing += max(0,delta)
            if delta < 0:
                flags.append("health_loss")
                drops.append(dict(seconds=t, amount=-delta, hp=health, pos=r["pos"],
                                  priorAction=action(before), action=action(r), phase=boss.get("phase")))
            old = before.get("dragon") or {}
            changed |= (delta > 0 or r.get("attacks")!=before.get("attacks")
                        or (r.get("dragonCycle") or {}).get("uses")!=(before.get("dragonCycle") or {}).get("uses")
                        or boss.get("health") is not None and old.get("id")==boss.get("id")
                        and old.get("health") is not None and boss["health"]<old["health"]
                        or any(before["seconds"] < c <= t for c in clear))
        for k,reset in (("stationary",not connected or r["pos"]!=before["pos"]),
                        ("inactive",not connected or r["pos"]!=before["pos"] or changed),
                        ("noCloser",not connected or dist<best or dist<=5)):
            if reset or not alive:
                anchors[k]=r
            if alive and t-anchors[k]["seconds"] > longest.get(k,{}).get("seconds",0):
                longest[k]=span(anchors[k],r)
        best=min(dist,best)
        risk.append(dict(r,flags=flags))
        before=r
    warnings = [dict(**span(a,b), reason=flag, endHP=b["hp"]) for flag in ("health_loss","low_health","defense","death","unsafe_cycle","eating")
                for _,a,b in windows(risk,"seconds",GAP,lambda r:flag if flag in r["flags"] else None)]
    statuses = [dict(**span(a,b),status=k) for k,a,b in windows(samples,"seconds",GAP,
                lambda r:(r.get("dragonCycle") or {}).get("status"))]
    # Terminal campaign snapshots can reset cycle counters on player death.
    reports = [r["dragonCycle"] for r in [*samples,campaign] if r.get("dragonCycle")]
    peaks = {k:max(c[k] for c in reports if k in c)
             for k in ("uses","placed","confirmed","failures","firstPerch","beforePerch","bossDamage")
             if any(k in c for c in reports)}
    return dict(diagnosticOnly=True, supplied=True, creditsEligible=False, samples=len(samples),
                elapsedSeconds=result.get("seconds",before["seconds"]), lastScreen=before["screen"],
                campaignPhase=campaign.get("phase",before.get("phase")), sampleGaps=gaps,
                recorded=dict(result=result.get("ok"),restorationObserved="restored" in events,
                              outcome=events.get("cycle_audit",{}).get("outcome"),verdict=events.get("verdict",{}).get("passed")),
                route=dict(firstSeconds=marks, horizontalBlocks=horizontal, outwardBlocks=retreat,
                           closest=dict(distance=radius(lowest),seconds=lowest["seconds"],pos=lowest["pos"]),
                           longest=longest, actionSeconds=by_action, repeatedGoals=repeated_goals(samples)),
                player=dict(start=samples[0]["hp"],minimum=min(r["hp"] for r in samples),end=before["hp"],
                            observedLoss=lost,observedHealing=healing,damageIntervals=drops,riskWindows=warnings),
                boss=summarize_boss(frames), stock=stock, clearedCapSeconds=clear,
                beds=dict(statuses=statuses, peakReported=peaks, reported=campaign.get("dragonCycle") or before.get("dragonCycle")),
                witness=summarize_boss(events["cycle_trace"]["trace"],True) if "cycle_trace" in events else None)


def read(path):
    data = path.read_bytes()
    rows = []
    partial = False
    for i,line in enumerate(data.splitlines(keepends=True)):
        try:
            rows.append(json.loads(line))
        except json.JSONDecodeError as exc:
            if line.endswith(b"\n"):
                raise ValueError(f"Malformed record {i+1}") from exc
            partial=True
    return dict(file=str(path),partialTail=partial,**summarize(rows))


def compact(value):
    if isinstance(value,dict):
        return {k:compact(v) for k,v in value.items()}
    if isinstance(value,list):
        return [compact(v) for v in value]
    return round(value,3) if type(value) is float else value


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs",nargs="+",type=Path)
    args=parser.parse_args()
    for file in args.logs:
        print(json.dumps(compact(read(file)),allow_nan=False))
