"""Offline lava search report. Run python3 -B tools/qa/lava_report.py RUN.jsonl [RUN2.jsonl ...]

One attempt per input, numbered in argument order. Never emits paths, seeds,
world labels or coordinates. All times are observed seconds since spawn or
resume. Milestones are first sightings, not certifications of goal completion.
Time is attributed to the preceding campaign sample only across gaps <=12s.
Regions are 64x64 horizontal cells, separated into surface and underground
at Y48. Returns count entries after >=300s away. Travel regions describe
sampled player positions; scanned regions require native survey receipts.
Same-block and revisited-region seconds may overlap and include productive
work. No sampled source does not establish absence. Limits overlap outcomes.
"""
import argparse
from collections import Counter
import json
import math
import sys


SKIPS = {"throttled", "not_ready"}
ACCEPTED = {"at_bank", "approach"}
CAUSES = {"no_sampled_source", "no_visible_source", "no_open_surface",
          "insufficient_donors", "no_bank", "no_eligible_bank", "rim_rejected",
          "site_rejected", "no_dry_route", "read_limit", "recently_failed"}
ITEMS = ("iron_ingot", "bucket", "water_bucket", "flint_and_steel", "diamond_pickaxe",
         "obsidian")
MODES = ("cast", "cast_or_cool", "cool")


def require(condition):
    if not condition:
        raise ValueError("inconsistent log")


def number(n):
    return type(n) in (float,int) and math.isfinite(n) and n>=0


class Regions:
    def __init__(self):
        self.last = {}
        self.entries = self.revisits = self.returns = 0
        self.previous = None
        self.repeated = False

    def visit(self,p,t):
        require(isinstance(p,list) and len(p)==3 and all(type(v) is int for v in p))
        x,y,z = p
        cell = (x//64,z//64,y>=48)
        if cell!=self.previous:
            self.entries += 1
            self.repeated = cell in self.last
            if self.repeated:
                self.revisits += 1
                self.returns += t-self.last[cell]>=300
        self.last[cell] = t
        self.previous = cell

    def report(self):
        return dict(distinct=len(self.last), surface=sum(c[2] for c in self.last),
                    entries=self.entries, revisits=self.revisits, returnsAfter300s=self.returns)


class Surveys:
    def __init__(self):
        self.previous = None
        self.counts = Counter()
        self.modes = Counter()
        self.limits = Counter()
        self.regions = Regions()
        self.last = Counter()
        self.resets = self.observed = self.scanned = self.largest = 0
        self.nearest = None

    def add(self,trace,t):
        seq,tick = trace["sequence"],trace["tick"]
        require(type(seq) is int and seq>0 and type(tick) is int and tick>=0)
        reason = trace["outcome"]
        tally = trace["totals"]
        require(reason in SKIPS|ACCEPTED|CAUSES and isinstance(tally,dict)
                and all(k in SKIPS|ACCEPTED|CAUSES and type(n) is int and n>0
                        for k,n in tally.items()) and sum(tally.values())==seq)
        current = Counter(tally)
        if self.previous == (seq,tick):
            require(current==self.last)
            return
        if self.previous and (seq<=self.previous[0] or tick<self.previous[1]):
            self.resets += 1
            self.last.clear()
        # Cumulative native counts can recover outcomes between polls.
        # Never invent positions, read budgets or modes for those decisions.
        require(current>=self.last and current[reason]>self.last[reason])
        self.counts.update(current-self.last)
        self.previous,self.last = (seq,tick),current
        self.observed += 1
        require(trace["scanned"] is (reason not in SKIPS))
        if not trace["scanned"]:
            return
        self.scanned += 1
        self.regions.visit(trace["origin"],t)
        mode = trace["mode"]
        require(mode in MODES)
        self.modes[mode] += 1
        for k in ("horizonBudgetStop","readDenied","candidateLimit"):
            require(type(trace[k]) is bool)
            self.limits[k] += trace[k]
        for k in ("reads","unknown","largestOpenPool","seeds","visibleSeeds"):
            require(type(trace[k]) is int and trace[k]>=0)
        require(trace["unknown"]<=trace["reads"] and trace["visibleSeeds"]<=trace["seeds"])
        self.limits["unknownTerrain"] += trace["unknown"]>0
        self.largest = max(self.largest,trace["largestOpenPool"])
        distance = trace["nearestVisible"]
        require((number(distance) if trace["visibleSeeds"] else distance is None))
        if distance is not None:
            self.nearest = min(self.nearest,distance) if self.nearest is not None else distance

    def report(self):
        if not self.observed:
            return None
        def subset(keys):
            return {k:self.counts[k] for k in sorted(keys) if self.counts[k]}
        return dict(decisions=sum(self.counts.values()), receipts=self.observed,
                    withoutDetails=sum(self.counts.values())-self.observed,
                    resets=self.resets, rejected=subset(CAUSES), accepted=subset(ACCEPTED),
                    skipped=subset(SKIPS), sampled=dict(scans=self.scanned, modes=self.modes,
                    regions=self.regions.report(), limits=self.limits,
                    largestOpenPool=self.largest if self.scanned else None,
                    nearestVisibleBlocks=None if self.nearest is None else round(self.nearest,2)))


def search_kind(r):
    if r.get("phase")!="exploring":
        return None
    hint = r.get("lastNext") or {}
    strategy = r.get("strategy")
    if strategy in ("deep_lake_probe","rejoin_lake_probe"):
        return "deepProbe"
    if "lava" not in hint.get("lookFor",[]):
        return None
    if strategy=="approach_bank":
        return "approach"
    if strategy in ("survey_bank","surface_forage","descend_bank_valley"):
        return "conventional" if "obsidian" in hint["lookFor"] else "casting"
    return None


def analyze(records):
    start = previous = None
    last_time = gap = 0
    milestones = {}
    duration = Counter()
    stationary = repeated = 0
    travel = Regions()
    surveys = Surveys()
    resumed = False
    samples = 0
    for row in records:
        event = row["event"]
        if event not in {"spawn","resume_start","campaign","lava_survey","death","dimension"}:
            continue
        t = row["seconds"]
        require(number(t) and t>=last_time)
        last_time = t
        if event in ("spawn","resume_start"):
            require(start is None)
            start,resumed = t,event=="resume_start"
            continue
        require(start is not None)
        if event=="lava_survey":
            surveys.add(row["trace"],t)
            continue
        if row.get("dimension") in ("minecraft:the_nether","the_nether"):
            milestones.setdefault("nether",t)
        if event in ("death","dimension"):
            previous = None
            travel.previous = None
            continue
        samples += 1
        inv = row["inventory"]
        require(isinstance(inv,dict) and all(type(n) is int and n>=0 for n in inv.values()))
        def count(k):
            return inv.get("minecraft:"+k,0)
        for key in ITEMS:
            if count(key):
                milestones.setdefault(key,t)
        if count("water_bucket") and count("bucket") and (count("flint_and_steel") or count("fire_charge")):
            milestones.setdefault("water_spare_ignition",t)
        if count("obsidian")>=10:
            milestones.setdefault("ten_obsidian",t)
        kind = search_kind(row)
        if kind:
            travel.visit(row["position"],t)
            milestones.setdefault("search",t)
        if previous:
            time,activity,pos,revisit = previous
            dt = t-time
            if dt>12:
                gap += dt
            elif activity:
                duration[activity] += dt
                if revisit:
                    repeated += dt
                if row.get("position")==pos:
                    stationary += dt
        previous = t,kind,row.get("position"),travel.repeated
    require(start is not None and samples)
    marks = []
    prev = start
    for name,t in milestones.items():
        marks.append(dict(firstObserved=name,seconds=round(t-start,2),sincePrevious=round(t-prev,2)))
        prev = t
    return dict(resumed=resumed,samples=samples,observedThrough=round(last_time-start,2),
                milestones=marks,searchSeconds={k:round(v,2) for k,v in duration.items()},
                sameBlockSearchSeconds=round(stationary,2),revisitedRegionSearchSeconds=round(repeated,2),
                excludedCampaignGapSeconds=round(gap,2),
                travelRegions=travel.report(),native=surveys.report())


def main(paths):
    failed = False
    for i,path in enumerate(paths,1):
        try:
            with open(path,encoding="utf-8") as stream:
                result = analyze(json.loads(line) for line in stream if line.strip())
            print(json.dumps(dict(run=i,**result),allow_nan=False))
        except (ValueError, OSError, KeyError, TypeError, AttributeError, OverflowError):
            print(json.dumps(dict(run=i,error="Unreadable, incomplete or inconsistent attempt")))
            failed = True
    return int(failed)


if __name__=="__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("runs",nargs="+")
    sys.exit(main(parser.parse_args().runs))
