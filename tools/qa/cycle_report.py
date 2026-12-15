"""Offline End diagnostics. Run python3 -B tools/qa/cycle_report.py dimension*.jsonl

Only a recorded and replayed wrapper pass can count as a supplied win.
A crystal rescue attempt means a witnessed cap clearance after the bed
attempt stalled or fired. The harness may have stopped that attempt early.
Server 'taken' includes absorption. bad_respawn_point identifies the damage
type, not an individual click or attacker. No save files or game APIs are used.
"""
import argparse
import json
import math
from pathlib import Path

from dragon_report import compact, number, replay


def damage(data):
    """Use bounded solo server receipts. Hurt-log ticks are body age, not world age."""
    if not isinstance(data, dict) or data.get("available") is not True:
        return {"verified": False, "reason": "missing_server_receipts"}
    start, end = data.get("afterSetupTick"), data.get("stoppedTick")
    if (data.get("method") != "paired_drains" or data.get("scope") != "setup_to_stop"
            or type(start) is not int or type(end) is not int or not 0 <= start <= end):
        return {"verified": False, "reason": "unbounded_server_receipts"}
    records = data.get("records")
    totals = {}
    try:
        if not isinstance(records, list) or len(records) > 64:
            raise ValueError
        for hit in records:
            kind, taken = hit["source"], number(hit["taken"])
            if type(hit["t"]) is not int or not isinstance(kind, str) or not kind or taken < 0:
                raise ValueError
            totals[kind] = totals.get(kind, 0) + taken
        claimed = data["takenByType"]
        if (set(claimed) != set(totals)
                or any(not math.isclose(number(claimed[k]), v) for k, v in totals.items())):
            raise ValueError
    except (ValueError, KeyError, TypeError):
        return {"verified": False, "reason": "invalid_server_receipts"}
    truncated = len(records) == 64 or data.get("possiblyTruncated") is not False
    return dict(verified=True, lowerBoundOnly=truncated, receipts=len(records),
                bedDamageTaken=totals.get("minecraft:bad_respawn_point", None if truncated else 0),
                totalTaken=sum(totals.values()) if records or not truncated else None,
                takenByType=totals)


def analyze(rows):
    proof = replay(rows)
    if not proof["milestones"]["scopedWrapper"] or not proof["milestones"]["completeRecords"]:
        raise ValueError("Mixed, duplicate or unscoped supplied trial records")
    cycle = proof["suite"] == "cycle"
    events = {r["event"]: r for r in rows}
    result = events.get("result", {})
    campaign = result.get("campaign", {})
    samples = [r for r in rows if r["event"] == "sample"]
    if not samples:
        raise ValueError("Missing sample stream")
    times = [number(r["seconds"]) for r in samples]
    if times[0] < 0 or any(a >= b for a, b in zip(times, times[1:])):
        raise ValueError("Non-monotone sample stream")
    # A death can reset native counters on the final sample. Keep one
    # coherent highest-progress report, never sum repeated snapshots.
    reports = [r.get("dragonCycle") or {} for r in samples] + [campaign.get("dragonCycle") or {}]

    def progress(r):
        fields = ("confirmed", "uses", "placed")
        if any(type(r.get(k, 0)) is not int or r.get(k, 0) < 0 for k in fields):
            raise ValueError("Invalid native counters")
        return (*[r.get(k, 0) for k in fields], bool(r))

    best = max(reversed(reports), key=progress)
    caps = [(number(r["seconds"]), r["crystal"]) for r in rows if r["event"] == "cleared_cap"]
    terminal = result.get("terminalAt")
    milestones = [t for t, r in zip(times, reports) if r.get("uses") or r.get("failures")]
    if terminal is not None:
        milestones.append(number(terminal))
    after = [identifier for t, identifier in caps if milestones and t >= min(milestones)]
    won = proof["corroboratedSuppliedWin"]
    failure = result.get("cycleFailure")
    dead = (proof["playerDeathScreen"] or campaign.get("phase") == "death"
            or any(r.get("hp") is not None and number(r["hp"]) <= 0 for r in samples))
    if dead or failure or campaign.get("creativeSeen") or "failure" in events:
        won = None
    if not cycle and (best.get("uses") or best.get("confirmed") or best.get("placed")
                      or rows[0].get("inventory", {}).get("white_bed")):
        raise ValueError("Bed evidence in ordinary End trial")
    if won in ("zero_cycle", "one_cycle"):
        route = won
    elif not cycle:
        route = "ordinary_fallback"
    elif after:
        route = "crystal_rescue_attempt"
    elif caps or result.get("clearedCaps"):
        route = "crystal_clearance"
    elif proof["verifierOutcome"] == "normal_fallback":
        route = "ordinary_fallback"
    else:
        route = "unresolved_cycle"
    phase = ("mixed" if best.get("beforePerch") and best.get("firstPerch") else
             "inbound" if best.get("beforePerch") else "perched" if best.get("firstPerch") else None)
    state = ("supplied_win" if won else "failed" if dead or failure or "failure" in events
             or result.get("ok") is False else "unverified")
    trace = proof["tracking"] or {}
    return dict(diagnosticOnly=True, supplied=True, creditsEligible=False, suite=proof["suite"],
                state=state, route=route, corroboratedOutcome=won, verifierOutcome=proof["verifierOutcome"],
                recordedOutcome=proof["recordedOutcome"], legacyVerdict=proof["legacyVerdict"],
                nativeHitWindow=phase, lastSeconds=times[-1], stoppedEarly=result.get("stoppedEarly", False),
                failure=failure or ("death" if dead else campaign.get("phase") if state == "failed" else None),
                native={k: best.get(k) for k in ("status", "placed", "uses", "confirmed", "beforePerch",
                                                 "firstPerch", "bossDamage", "failures")},
                elevatedFailure=(best.get("elevated") or {}).get("failure"),
                witness=dict(lethal=trace.get("lethalObservation"), gaps=len(trace["gaps"]) if trace else None,
                             perch=trace.get("perch")),
                clearedCaps=[identifier for _, identifier in caps], capsAfterAttempt=after,
                serverDamage=damage(proof["serverDamage"]), missingEvidence=proof["unverified"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", type=Path, nargs="+")
    args = parser.parse_args()
    for path in args.logs:
        try:
            with path.open() as stream:
                summary = analyze([json.loads(line) for line in stream])
            print(json.dumps(compact(dict(file=str(path), **summary)), allow_nan=False))
        except (OSError, ValueError, KeyError, TypeError, AttributeError, IndexError) as exc:
            parser.error(f"{path}: {exc}")


if __name__ == "__main__":
    main()
