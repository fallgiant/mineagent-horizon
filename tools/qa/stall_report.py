"""Offline diagnostics for sampled grounded retry loops in credits stdout JSONL.

    python3 -B tools/qa/stall_report.py RUN1.jsonl RUN2.jsonl
    python3 -B tools/qa/stall_report.py --fail-on-stall --min-seconds 15 RUN.jsonl

A window spans only consecutive dry, grounded, active campaign observations
with the same block position, inventory totals and completed step count. Its
duration excludes unobserved tails. It is evidence of stalled progress, not
proof that the player never moved between samples. A five-second gap, a
noncampaign record, a new life or a clock reset splits the window. Normal
ten-second heartbeats alone cannot establish a retry loop. At least two
observed increases in attempts and a retrying sample are required. The report never
assesses credits, changes a streak verdict, reads saves or controls a client.

Input indices are one-based. Output deliberately omits filenames, positions,
identifiers and arbitrary log strings. Exit 2 means invalid input. Exit 1 is
opt-in and only indicates a diagnostic match.
"""
import argparse
from collections import Counter
import json
import math
from pathlib import Path
import sys

MAX_LINE = 1 << 20
MAX_GAP = 5
MAX_TICKS = 110
MAX_FILES = 32
STRATEGIES = frozenset(("no_dry_forage_route", "no_dry_survey_route", "lake_search_exhausted",
                        "lake_exit_blocked", "survey_bank", "escape_stone_loop", "shaft_up",
                        "shaft_down", "stone_stair", "cut_return_step", "surface_forage"))


def integer(n):
    return type(n) is int and 0 <= n <= 2**53-1


def number(n):
    return type(n) in (int,float) and math.isfinite(n) and 0 <= n <= 2**53-1


def eligible(r):
    return (r.get("active") is True and r.get("complete") is False
            and r.get("screen")=="playing" and r.get("combat")=="idle"
            and r.get("onGround") is True and r.get("inWater") is False
            and r.get("eyeInWater") is False and r.get("usingItem") is False
            and r.get("blocking") is False and r.get("health",0)>0
            and r.get("phase") in ("mission","retrying","exploring","replanning","planning"))


def validate(r):
    pos,inv = r.get("position"),r.get("inventory")
    if not (number(r.get("seconds")) and number(r.get("health"))
            and all(integer(r.get(k)) for k in ("steps","attempts","respawns","observedTick"))
            and isinstance(r.get("dimension"),str) and r["dimension"]
            and isinstance(pos,list) and len(pos)==3 and all(type(n) is int for n in pos)
            and isinstance(inv,dict) and all(integer(v) for v in inv.values())):
        raise ValueError("Invalid campaign sample")


def continuous(a,b):
    return (0 < b["seconds"]-a["seconds"] <= MAX_GAP
            and 0 < b["observedTick"]-a["observedTick"] <= MAX_TICKS
            and a["attempts"]<=b["attempts"]
            and all(a[k]==b[k] for k in ("dimension","respawns","position","inventory","steps")))


def report(lines, min_seconds=30, min_attempts=5, limit=10):
    if not (integer(min_seconds) and 1<=min_seconds<=86400 and integer(min_attempts)
            and 2<=min_attempts<=10000 and integer(limit) and 1<=limit<=100):
        raise ValueError("Invalid thresholds")
    first = prev = None
    campaigns = eligible_count = total = 0
    top = []
    strategies = Counter()
    retries = samples = increases = 0

    def finish():
        nonlocal total
        if first is None or not retries or increases < 2:
            return
        duration = prev["seconds"]-first["seconds"]
        attempts = prev["attempts"]-first["attempts"]
        if duration>=min_seconds and attempts>=min_attempts:
            total += 1
            top.append(dict(startSeconds=first["seconds"], endSeconds=prev["seconds"],
                            spanSeconds=round(duration,3), samples=samples, attemptDelta=attempts,
                            retrySamples=retries, steps=first["steps"], strategies=dict(strategies)))
            top.sort(key=lambda r: -r["spanSeconds"])
            del top[limit:]

    for line in lines:
        if len(line)>MAX_LINE:
            raise ValueError("Oversize row")
        r = json.loads(line)
        if not isinstance(r,dict) or not isinstance(r.get("event"),str):
            raise ValueError("Invalid row")
        campaign = r["event"]=="campaign"
        campaigns += campaign
        if not campaign or not eligible(r):
            finish()
            first = prev = None
            continue
        validate(r)
        eligible_count += 1
        if prev is None or not continuous(prev,r):
            finish()
            first = r
            retries = samples = increases = 0
            strategies.clear()
        elif r["attempts"]>prev["attempts"]:
            increases += 1
        samples += 1
        retries += r["phase"]=="retrying"
        strategy = r.get("strategy")
        strategies[strategy if isinstance(strategy,str) and strategy in STRATEGIES else "other"] += 1
        prev = r
    finish()
    if not campaigns:
        raise ValueError("Missing campaign samples")
    return dict(campaignSamples=campaigns, eligibleSamples=eligible_count,
                windows=total, omitted=total-len(top), longest=top)


class Parser(argparse.ArgumentParser):
    def error(self,message):
        self.exit(2,"Invalid arguments. See --help.\n")


def main(argv=None):
    parser = Parser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("logs",nargs="+",type=Path)
    parser.add_argument("--min-seconds",type=int,default=30)
    parser.add_argument("--min-attempts",type=int,default=5,help="Attempt delta (2..10000)")
    parser.add_argument("--limit",type=int,default=10,help="Windows per input (1..100)")
    parser.add_argument("--fail-on-stall",action="store_true")
    args = parser.parse_args(argv)
    if len(args.logs)>MAX_FILES:
        parser.error("Too many logs")
    results = []
    for index,path in enumerate(args.logs,1):
        try:
            if not path.is_file():
                raise ValueError
            with path.open("rb") as stream:
                lines = iter(lambda:stream.readline(MAX_LINE+1),b"")
                result = report(lines,args.min_seconds,args.min_attempts,args.limit)
        except (OSError,ValueError,TypeError,RecursionError,OverflowError):
            print(f"Invalid or unreadable input {index} or thresholds.",file=sys.stderr)
            return 2
        results.append(dict(input=index,**result))
    print(json.dumps(dict(diagnosticOnly=True,minSeconds=args.min_seconds,minAttempts=args.min_attempts,
                          maxGapSeconds=MAX_GAP,inputs=results),allow_nan=False))
    return int(args.fail_on_stall and any(r["windows"] for r in results))


if __name__=="__main__":
    sys.exit(main())
