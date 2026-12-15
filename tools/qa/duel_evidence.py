"""Audit archived duel.compare JSONL without running a client.

Run python3 -B tools/qa/duel_evidence.py [archive.jsonl] for a JSON report.
Each line stays separate. Archive order is only a proxy for prior exposure.
"""
import argparse
from collections import Counter
import json
import math
from pathlib import Path
import sys

ARCHIVE = Path(__file__).resolve().parents[2] / "docs/results/paired-duels.jsonl"
A, B = "DuelQA_A", "DuelQA_B"
MODES = {"legit", "insane"}


def check(condition, message):
    if not condition:
        raise ValueError(message)


def count(value):
    check(type(value) is int and value >= 0, "invalid event count")
    return value


def binomial_lower(wins, n):
    """Lower endpoint of the equal-tail 95% Clopper-Pearson interval."""
    if not wins:
        return 0.0
    # Invert P(X >= wins) = 0.025. Work in log space near the boundaries.
    logs = [math.lgamma(n+1) - math.lgamma(i+1) - math.lgamma(n-i+1)
            for i in range(wins, n+1)]
    lo, hi = 0.0, 1.0
    for _ in range(50):
        p = (lo + hi) / 2
        a, b = math.log(p), math.log1p(-p)
        tail = math.fsum(math.exp(c + i*a + (n-i)*b) for i, c in enumerate(logs, wins))
        if tail < 0.025:
            lo = p
        else:
            hi = p
    return lo


def binary(wins, n):
    check(0 <= count(wins) <= n and n > 0, "impossible binary outcome")
    return dict(wins=wins, trials=n, rate=wins/n,
                exact95=[binomial_lower(wins, n), 1-binomial_lower(n-wins, n)])


def totals(group):
    s = group["summary"]
    check(set(s["clients"]) == set(group["paired_sweeps"]) == {A, B}, "unexpected client")
    result = Counter(bouts=count(s["bouts"]), split=count(group["split"]),
                     with_draw=count(group["with_draw"]), timeouts=count(s["timeouts"]),
                     double_ko=count(s["double_ko"]),
                     unattributed=count(s.get("unattributed_deaths", 0)))
    for side, key in ((A, "a"), (B, "b")):
        result[key] = count(s["clients"][side]["wins"])
        result[key + "_sweep"] = count(group["paired_sweeps"][side])
        check(result[key] >= 2*result[key + "_sweep"] + result["split"], "missing paired wins")
    n = result["a_sweep"] + result["b_sweep"] + result["split"] + result["with_draw"]
    check(n and 2*n == result["bouts"], "incomplete mirrored pairs")
    draws = result["timeouts"] + result["double_ko"] + result["unattributed"]
    check(result["with_draw"] <= draws <= 2*result["with_draw"]
          and result["a"] + result["b"] + draws == 2*n, "inconsistent draws")
    return result


def evidence(t):
    n = t["bouts"] // 2
    rate = t["b"] / (2*n)
    # X_i = candidate wins on both assignments divided by two, in [0, 1].
    # Hoeffding needs independent pairs, with arbitrary dependence inside a
    # pair. Different scenarios may have different expected scores.
    half = math.sqrt(math.log(40) / (2*n))
    return dict(pairs=n, candidate_wins=t["b"], baseline_wins=t["a"], candidate_rate=rate,
                pair_hoeffding95=[max(0, rate-half), min(1, rate+half)],
                candidate_sweeps=binary(t["b_sweep"], n), baseline_sweeps=t["a_sweep"],
                split=t["split"], pairs_with_draw=t["with_draw"], timeouts=t["timeouts"],
                double_ko=t["double_ko"], unattributed_deaths=t["unattributed"])


def analyze(lines):
    reports = []
    seen = {}
    archive_maps = set()
    for line, raw in enumerate(lines, 1):
        try:
            d = json.loads(raw)
            builds = d["builds"]
            check(set(builds) == {A, B} and all(isinstance(v, str) and v.strip()
                  for v in builds.values()) and builds[A] != builds[B], "invalid build identities")
            key = builds[A], builds[B]
            total = totals(d["overall"])
            n = count(d["paired_bouts"])
            check(total["bouts"] == 2*n, "pair total differs")
            maps = {name: totals(g) for name, g in d["by_scenario"].items()}
            check(all(name.strip() for name in maps) and sum(maps.values(), Counter()) == total,
                  "scenario totals disagree")
            modes = d["by_mode"]
            check(set(modes) == MODES and all(set(m) == {A, B} for m in modes.values()),
                  "expected both modes and clients")
            for side, field in ((A, "a"), (B, "b")):
                wins = [count(m[side]["wins"]) for m in modes.values()]
                check(max(wins) <= n - total[("b" if side == A else "a") + "_sweep"]
                      and min(wins) >= total[field+"_sweep"] and sum(wins) == total[field],
                      "mode wins disagree")
            for mode, opposite in (("legit", "insane"), ("insane", "legit")):
                check(modes[mode][B]["wins"] + modes[opposite][A]["wins"] <= n,
                      "two winners for the same assignment")
            prior = seen.setdefault(key, set())
            exclusions = {}
            for name in maps:
                if not prior:
                    exclusions[name] = "first comparison for this build pair"
                elif name in prior:
                    exclusions[name] = "already tested with this build pair"
                elif name in archive_maps:
                    exclusions[name] = "already tested with another build pair"
            fresh = sorted(maps.keys() - exclusions.keys())
            proxy = None
            if fresh:
                proxy = evidence(sum((maps[k] for k in fresh), Counter()))
            reports.append(dict(line=line, baseline=builds[A], candidate=builds[B],
                                overall=evidence(total),
                                by_scenario={k: evidence(v) for k, v in maps.items()},
                                by_mode={k: binary(v[B]["wins"], n) for k, v in modes.items()},
                                retrospective_only=dict(new_scenarios=fresh, excluded=exclusions,
                                                        results=proxy)))
            prior.update(maps)
            archive_maps.update(maps)
        except (ValueError, TypeError, KeyError, AttributeError, OverflowError) as exc:
            raise ValueError(f"line {line}: {exc}") from exc
    check(reports, "empty archive")
    return dict(verified_holdouts=[], comparisons=reports, limitations=[
        "No preregistration or independent opponent evidence. Builds stay on fixed bot clients.",
        "Retrospective subset requires earlier same-build comparison and archive-new scenarios.",
        "Scenarios describe fixtures. Separate map IDs and mode-by-scenario counts are unavailable.",
        "Every timeout, double KO and unattributed death counts as a non-win.",
        "Pair bounds assume independent mirrored pairs. Exact binomial intervals additionally "
        "assume equal probabilities across pairs. Each mode appears once per pair.",
        "Intervals are pointwise. Selection, repeated comparisons and shared sessions can bias inference."
    ])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", nargs="?", type=Path, default=ARCHIVE)
    try:
        with parser.parse_args().archive.open() as records:
            print(json.dumps(analyze(records), indent=2))
    except (OSError, ValueError) as exc:
        sys.exit(f"Duel evidence unavailable: {exc}")
