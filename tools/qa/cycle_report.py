"""Offline End diagnostics. Run python3 -B tools/qa/cycle_report.py dimension*.jsonl

The CLI compares first bed windows in input order, never by filename.
Observed HP loss/healing span the whole fight and include other weapons.
They skip gaps over eight ticks and are not native bed damage receipts.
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

from dragon_report import compact, number, replay, summarize_boss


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


def require(condition):
    if not condition:
        raise ValueError("Incomplete or contradictory trial evidence")


def count(n):
    require(type(n) is int and n >= 0)
    return n


def fallback_win(rows):
    """Recompute the live fallback verdict, then require its independent saved audit."""
    from dimension_lab import verify_fallback
    mixed = rows[0].get("mixedFight") is True
    key = "mixed" if mixed else "fallback"
    tag = "requireMixed" if mixed else "requireFallback"
    metrics, audit, verdict = rows[-3:]
    expected = "supplied_" + key + "_win"
    require([r["event"] for r in rows[-3:]] == [key+"_metrics", key+"_audit", "verdict"]
            and verdict[tag] is True and verdict["passed"] is True and verdict["version"]
            and verdict["ironKit"] is True and audit["dragonKilled"] is True
            and audit["seenCredits"] is True and audit["warmStart"] is (not mixed)
            and audit["outcome"] == verdict["outcome"] == expected)
    scope = {"event", "epoch", "instance", "suite", "supplied", "creditsEligible"}
    measured = {k: v for k, v in metrics.items() if k not in scope}
    require(verify_fallback(rows[:-3], rows[0]["epoch"], measured, mixed=mixed) == expected)
    return expected


def verify_cycle_stop(rows, result):
    """Replay the first disqualification separately from the native bed stop."""
    from types import SimpleNamespace
    from end_arena import CycleStop

    # Recorder closure can truncate a trial but never selects its reason.
    stop = CycleStop(SimpleNamespace(closed=False))
    arrows = count(rows[0]["inventory"].get("arrow", 0))
    spent = pending_loss = releases = 0
    cleared = set()
    pending_time = None
    for row in rows:
        event = row["event"]
        if event not in ("cycle_ammo_loss", "cleared_cap", "sample"):
            continue
        when = number(row["seconds"])
        require(pending_time is None or when == pending_time)
        pending_time = when
        if event == "cleared_cap":
            crystal = count(row["crystal"])
            require(crystal not in cleared)
            cleared.add(crystal)
        elif event == "cycle_ammo_loss":
            require(not pending_loss)
            pending_loss = count(row["lost"])
            spent += pending_loss
            require(pending_loss and count(row["arrowsSpent"]) == spent)
        else:
            stock = count(row["arrows"])
            require(max(0, arrows - stock) == pending_loss)
            arrows, pending_loss, pending_time = stock, 0, None
            c = row["dragonCycle"]
            require(count(c.get("arrowsSpent", 0)) == spent)
            requests = count(c.get("hybrid", {}).get("releaseRequests", 0))
            require(requests >= releases)
            releases = requests
            require(not count(c["failures"]) or c["terminal"] is True)
            # The live observer retracts a cap if the crystal reappears.
            cleared.difference_update(int(k) for k in row["crystals"])
            stop.update(when, cleared, c)
    native = result["campaign"]["dragonCycle"]
    require(pending_time is None and count(native.get("arrowsSpent", 0)) == spent
            and count(native.get("hybrid", {}).get("releaseRequests", 0)) == releases
            and sorted(cleared) == sorted(count(k) for k in result["clearedCaps"])
            and stop.reason == result["cycleFailure"] and not result["ok"]
            and stop.terminal_at is not None and number(result["terminalAt"]) == stop.terminal_at)


def comparison(rows):
    """One supplied trial. Never manufacture a hit or win across samples."""
    from dimension_lab import OVERWORLD, verify_speed
    from end_arena import timing
    proof = replay(rows)
    require(proof["milestones"]["scopedWrapper"] and proof["suite"] == "cycle")
    events = [r["event"] for r in rows]
    repeated = {"sample", "cycle_ammo_loss", "inventory_gain", "cleared_cap"}
    unique = [k for k in events if k not in repeated]
    require(len(unique) == len(set(unique)))
    result, = [r for r in rows if r["event"] == "result"]
    witness, = [r["trace"] for r in rows if r["event"] == "cycle_trace"]
    restored, = [r for r in rows if r["event"] == "restored"]
    samples = [r for r in rows if r["event"] == "sample"]
    header = rows[0]
    require(restored["dimension"] == OVERWORLD and len(samples) >= 2
            and events.index("result") < events.index("cycle_trace") < events.index("restored")
            and events.index("result") == max(i for i, k in enumerate(events) if k == "sample") + 1
            and type(result["ok"]) is bool and "failure" not in events)
    if "speed" in header or "timing" in result:
        verify_speed(rows, str(count(header["speed"]["rate"])))
    clock = timing(samples[0], samples[-1])
    require(result.get("timing", clock) == clock)
    wall = number(result["seconds"])
    require(wall >= samples[-1]["seconds"])
    native = result["campaign"]["dragonCycle"]
    fields = ("placed", "uses", "confirmed", "beforePerch", "firstPerch")
    previous = [0]*len(fields)
    first_terminal = None
    last_tick = elapsed = -1
    last_hit = 0
    receipts = {}
    for row in samples:
        tick = count(row["gameTick"])
        require(row["dimension"] == "minecraft:the_end" and tick >= last_tick
                and number(row["seconds"]) > elapsed and row["seconds"] >= 0)
        last_tick, elapsed = tick, row["seconds"]
        c = row["dragonCycle"]
        counts = [count(c[k]) for k in fields]
        placed, uses, confirmed, inbound, perch = counts
        require(all(a <= b for a, b in zip(previous, counts))
                and placed >= uses >= confirmed == inbound + perch)
        previous = counts
        require(type(c["terminal"]) is bool and (first_terminal is None or c["terminal"]))
        if c["terminal"] and first_terminal is None:
            first_terminal = tick
        if confirmed and uses == confirmed:
            before, after = number(c["bossBefore"]), number(c["bossAfter"])
            require(0 <= after < before <= 200 and 0 < count(c["useTick"]) <= tick)
            loss = before - after
            if confirmed not in receipts:
                require(c["useTick"] > last_hit)
                last_hit = c["useTick"]
            receipt = dict(hit=confirmed, useTick=c["useTick"], hpLost=loss)
            require(receipts.setdefault(confirmed, receipt) == receipt)
    require(all(count(native[k]) == n for k, n in zip(fields, previous)))
    supplied = count(header["inventory"]["white_bed"])
    remaining = count(samples[-1]["beds"])
    total = number(native["bossDamage"])
    known = sum(r["hpLost"] for r in receipts.values())
    require(placed <= supplied and remaining <= supplied - placed and total >= 0
            and math.isclose(number(samples[-1]["dragonCycle"]["bossDamage"]), total, abs_tol=0.001)
            and (total > 0) == (confirmed > 0)
            and (known <= total or math.isclose(known, total, abs_tol=0.001))
            and (len(receipts) < confirmed or math.isclose(known, total, abs_tol=0.001)))
    require(witness and proof["tracking"]["distinctBossIds"] == 1
            and any(r["hp"] is not None for r in witness))
    for r in witness:
        count(r["tick"])
        if r["hp"] is not None:
            require(0 <= number(r["hp"]) <= 200 and type(r["boss"]) is int)
    observed = summarize_boss(witness, ticks=True)
    server = damage(restored.get("serverDamage"))
    require(server["verified"])
    reason = native["status"]
    failure = result.get("cycleFailure", reason)
    # Older same-status failures did not persist a stop timestamp.
    # Never use that compatibility path for an independent disqualification.
    disqualified = failure in ("bow_fallback", "crystal_clearance")
    require(disqualified or failure == reason)
    if "terminalAt" in result or disqualified:
        verify_cycle_stop(rows, result)
    require(isinstance(reason, str) and reason
            and reason == samples[-1]["dragonCycle"]["status"]
            and type(native["terminal"]) is bool and type(result.get("stoppedEarly", False)) is bool
            and (native["terminal"] is True) == (first_terminal is not None))
    outcome = proof["corroboratedSuppliedWin"]
    if result["ok"]:
        require(not result.get("stoppedEarly") and "cycleFailure" not in result
                and proof["milestones"]["noDeathScreen"] and proof["milestones"]["campaignCredits"]
                and result["campaign"]["creativeSeen"] is False and result["campaign"]["respawns"] == 0)
    if result["ok"] and not outcome:
        outcome = fallback_win(rows)
    require(bool(outcome) == result["ok"] and (outcome or first_terminal is not None)
            and (outcome or "verdict" not in events))
    milestones = {k: None if native[k] is None else count(native[k])
                  for k in ("arrivalTick", "approachTick", "descentTick", "perchTick")}
    require(all(t is None or t <= last_tick for t in milestones.values()))
    first_pair = next((b["start"] for b in observed["bedSightings"]
                       if first_terminal is None or b["start"] <= first_terminal), None)
    causes = {"budget", "blocked_corner_shift", "blocked", "window_closed", "exposure",
              "corner_alignment", "no_verified_hit", "lost_bed_receipt", "landing_timeout",
              "no_covered_route", "unsafe", "post_hit_unsafe", "approach_timeout", "changed_bed"}
    return dict(diagnosticOnly=True, supplied=True, creditsEligible=False,
                outcome=outcome, stoppedEarly=result.get("stoppedEarly") is True,
                disqualification=failure if disqualified else None,
                style="mixed" if header.get("mixedFight") is True else
                      "elevated" if header.get("elevatedRequested") is True else "ground",
                timing=dict(**clock, wallSeconds=wall, requestedTPS=header.get("speed", {}).get("rate"),
                            firstTerminalSampleTick=first_terminal,
                            firstBedSeenTick=first_pair, **milestones),
                firstWindow=dict(cause=reason if reason in causes else "other", stock=supplied,
                                 placed=placed, uses=uses, confirmed=confirmed, inbound=inbound, perch=perch,
                                 unfired=placed-uses, unconfirmed=uses-confirmed, nativeDamage=total,
                                 observedHits=list(receipts.values()), missingHitDetails=confirmed-len(receipts)),
                lastBedCount=remaining,
                bossWitness=dict(observedLoss=observed["observedLoss"], observedHealing=observed["observedHealing"],
                                 gaps=len(proof["tracking"]["gaps"])),
                player={k: server[k] for k in ("lowerBoundOnly", "bedDamageTaken", "totalTaken")})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", type=Path, nargs="+")
    failed = False
    for trial, path in enumerate(parser.parse_args().logs, 1):
        try:
            with path.open() as stream:
                rows = [json.loads(line) for line in stream]
            if rows[0].get("bedCycle") is True:
                summary = comparison(rows)
            else:
                ordinary = analyze(rows)
                summary = {k: ordinary[k] for k in ("diagnosticOnly", "supplied", "creditsEligible",
                           "state", "route", "corroboratedOutcome", "lastSeconds")}
            line = json.dumps(compact(dict(trial=trial, **summary)), allow_nan=False)
        except (OSError, ValueError, KeyError, TypeError, AttributeError, IndexError, RuntimeError,
                OverflowError, ZeroDivisionError, AssertionError):
            failed = True
            line = json.dumps(dict(trial=trial, error="invalid_or_incomplete_evidence"))
        print(line)
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
