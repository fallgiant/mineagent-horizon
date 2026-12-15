"""Offline End evidence for a managed fresh credits streak, including partial streaks.

python3 -B tools/qa/fresh_end_report.py ~/.cache/horizon-mineagent/logs/series-{11,12}.jsonl

A console log supplies only a pointer. The private journal, per-game audit and
retained world are authoritative. Native bed counters describe sampled windows.
They cannot establish an uninterrupted boss trace, unbroken crystals, or the
damage source of a lethal hit. Never promote a native candidate to a cycle win.
"""
import argparse
import json
import math
from pathlib import Path
import re

import credits
import credits_resume
import fresh_end_trace
import credits_streak as streak
from credits import check


def decode(line):
    return json.loads(line, object_pairs_hook=streak.unique_object)


def read(path):
    return [decode(line) for line in credits_resume.regular(path).read_bytes().splitlines()]


def nat(x):
    return type(x) is int and x >= 0


def counters(rows):
    previous = None
    hits = []
    seen_perch = spent = False
    for r in rows:
        c = r.get("dragonCycle")
        check(isinstance(c,dict), "missing_cycle_snapshot")
        phase = r.get("dragonPhase")
        check("dragonPhase" in r and (phase is None or nat(phase) and phase <= 10),
              "invalid_phase")
        keys = ("placed","uses","confirmed","beforePerch","firstPerch","failures","useTick")
        check(all(nat(c.get(k)) for k in keys) and type(c.get("perchSeen")) is bool
              and type(c.get("terminal")) is bool, "invalid_cycle_counters")
        damage = c.get("bossDamage")
        check(type(damage) in (int,float) and math.isfinite(damage) and damage >= 0
              and c["placed"] >= c["uses"] >= c["confirmed"] == c["beforePerch"]+c["firstPerch"]
              and bool(c["uses"]) == bool(c["useTick"]) and bool(damage) == bool(c["confirmed"]),
              "inconsistent_cycle_counters")
        if previous:
            check(all(c[k] >= previous[k] for k in (*keys,"bossDamage"))
                  and (not previous["terminal"] or c["terminal"])
                  and (not previous["perchSeen"] or c["perchSeen"]), "reset_cycle_counters")
        if previous and c["uses"] == previous["uses"]:
            check(c["useTick"] == previous["useTick"] and c.get("phase")==previous.get("phase"),
                  "changed_use_receipt")
            if c["confirmed"] == previous["confirmed"]:
                check(all(c.get(k)==previous.get(k) for k in ("bossDamage","bossBefore","bossAfter")),
                      "changed_damage_receipt")
        if c["confirmed"] > (previous or {}).get("confirmed",0):
            hits.append(dict(confirmed=c["confirmed"], useTick=c["useTick"],
                             phase=c.get("phase"), before=c.get("bossBefore"),
                             after=c.get("bossAfter"), totalDamage=damage))
        spent |= phase == 4 or seen_perch and phase in (0,1,2,3,8)
        seen_perch |= c["perchSeen"] or phase in (5,6,7)
        previous = c
    return previous, hits, seen_perch, spent


def classify(events, verified):
    rows = [e for e in events if e["event"] == "campaign" and e.get("dimension")==credits.END]
    out = dict(verifiedFreshWin=verified, method="unclassified", endSamples=len(rows),
               nativeCandidate=None, serverHitReceipts=None)
    if not rows:
        return dict(out, reason="no_end_samples")
    try:
        c, hits, perch, spent = counters(rows)
        out.update(placed=c["placed"], uses=c["uses"], confirmed=c["confirmed"],
                   beforePerch=c["beforePerch"], firstPerch=c["firstPerch"],
                   nativeDamage=c["bossDamage"], observedHitCounters=hits,
                   crystalDrawRequested=any(bool(r["dragonCycle"].get("crystalRequest")) for r in rows),
                   lastStatus=c.get("status"))
        if not verified:
            return dict(out, reason="no_verified_fresh_win")
        entries = [i for i,e in enumerate(events) if e["event"]=="dimension" and e["dimension"]==credits.END]
        check(len(entries)==1 and not any(e["event"] in ("death","dimension")
              for e in events[entries[0]+1:]), "interrupted_end_visit")
        check(all(r.get("dimension")==credits.END for r in events[entries[0]+1:]
                  if r["event"]=="campaign"), "dimension_gap")
        check(all(r.get("active") is True or r.get("screen")=="win" for r in rows),
              "interrupted_campaign")
        death = any(r["dragonPhase"]==9 or r.get("lastPhase")=="dragon_defeated" for r in rows)
        check(death, "no_observed_defeat_transition")
        attacks = [r for r in rows if r.get("action")=="combat.start_entity" and
                   (r.get("lastNext") or {}).get("kind")=="dragon"
                   and r["dragonPhase"] in (0,1,2,3,4,5,6,7,8)]
        if not c["uses"]:
            check(not c["placed"] and not c["failures"] and attacks,
                  "missing_conventional_contact_or_unused_bed")
            return dict(out, method="conventional", reason="observed_dragon_combat_without_bed_use")
        check(c["confirmed"] == c["uses"] == c["placed"] and not c["failures"],
              "unconfirmed_bed_action")
        if (type(c.get("bossAfter")) in (float,int) and 1 < c["bossAfter"] <= 200
                and any(r["dragonCycle"]["terminal"] and r["dragonCycle"]["confirmed"]==c["confirmed"]
                        for r in attacks)):
            return dict(out, nativeCandidate="conventional_fallback",
                        reason="nonlethal_bed_window_then_dragon_combat")
        check(not out["crystalDrawRequested"] and not spent, "mixed_or_later_window")
        check(len(hits)==c["confirmed"] and all(h["confirmed"]==i for i,h in enumerate(hits,1)),
              "missed_hit_window")
        total, prior = 0., 0
        for h in hits:
            a,b = h["before"], h["after"]
            check(all(type(v) in (float,int) and math.isfinite(v) for v in (a,b))
                  and 0 <= b < a <= 200 and 0 < a-b <= 71 and h["useTick"] >= prior+11,
                  "invalid_damage_window")
            total += a-b
            check(abs(total-h["totalDamage"]) < .01, "damage_mismatch")
            prior = h["useTick"]
        check(hits[0]["before"] == 200 and total >= 199 and (hits[-1]["after"] == 0
              or hits[-1]["after"] == 1 and any(r["dragonPhase"]==9
                 and r["dragonCycle"]["confirmed"]==len(hits) for r in rows)),
              "no_lethal_cycle_receipt")
        check(all(h["phase"]==3 for h in hits[:c["beforePerch"]])
              and all(h["phase"] in (5,6,7) for h in hits[c["beforePerch"]:])
              and perch == bool(c["firstPerch"]), "ambiguous_perch")
        return dict(out, nativeCandidate="one_cycle" if perch else "zero_cycle",
                    reason="missing_independent_server_hit_and_crystal_trace")
    except (KeyError,TypeError,ValueError,RuntimeError,OverflowError) as exc:
        return dict(out,reason=str(exc))


def report(path):
    with path.open("rb") as stream:
        first = decode(stream.readline())
    if first.get("event")=="series":
        path = Path(first["evidence"])
    check(path.resolve()==path and path.name=="series.jsonl" and path.parent.parent==credits.LAB_ROOT
          and re.fullmatch(r"streak-[a-z0-9_]{8}",path.parent.name), "Unexpected series location")
    journal = read(path)
    policy = journal[0]["policy"]
    check(set(journal[0])=={"policy"}, "Invalid series header")
    streak.validate_policy(policy)
    trials,seen = [],set()
    i = 1
    while i < len(journal) and len(trials) < streak.REQUIRED:
        n = len(trials)+1
        start = journal[i]
        check(set(start)=={"begin","game"} and streak.exact(start["begin"],n), "Invalid world order")
        game = Path(start["game"])
        check(game.parent==credits.LAB_ROOT/policy["instance"] and game.resolve()==game
              and re.fullmatch(r"run-[a-z0-9_]{8}",game.name), "Unexpected game directory")
        events = read(game/"audit.jsonl")
        stop = journal[i+1] if i+1<len(journal) else None
        won = stop is not None and "won" in stop
        if won:
            seed = streak.verify(game, policy, path.parent.name, n, seen)
            check(streak.exact(stop,{"won":n,"seed":seed}) and read(game/"audit.jsonl")==events,
                  "Win record or audit changed")
        else:
            check(stop is None or streak.exact(stop,{"failed":n}), "Unexpected result")
            check(i+2>=len(journal),"Continuation after unsuccessful trial")
        # The sidecar never changes the saved-win or method decision.
        sidecar = game/fresh_end_trace.FILE
        diagnostic = dict(status="absent")
        try:
            if sidecar.exists():
                creation = next(e for e in events if e["event"]=="creating")
                diagnostic = fresh_end_trace.review(read(sidecar),creation["world"],policy["instance"])
        except (OSError,TypeError,KeyError,ValueError,IndexError,AttributeError,RuntimeError,
                OverflowError,StopIteration):
            diagnostic = dict(status="unverified")
        trials.append(dict(ordinal=n, result="credits" if won else "failed" if stop else "unfinished",
                           endTrace=diagnostic, **classify(events,won)))
        i += 2
    complete = i<len(journal)
    if complete:
        check(i+1==len(journal) and len(seen)==streak.REQUIRED
              and streak.exact(journal[i],{"complete":streak.REQUIRED}),"False completion")
    return dict(series=path.parent.name, version=policy["version"], verifiedWins=len(seen),
                complete=complete, attempts=trials)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths",type=Path,nargs="+")
    ok = True
    for path in parser.parse_args().paths:
        try:
            data = report(path.resolve())
        except (OSError,TypeError,KeyError,ValueError,IndexError,AttributeError,RuntimeError,EOFError,
                OverflowError,StopIteration) as exc:
            data = dict(error=str(exc),method="unclassified")
            ok = False
        print(json.dumps(data,allow_nan=False))
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
