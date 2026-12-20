"""Synthetic receipts only. No launches, saves or live control."""
import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from cycle_report import analyze, comparison, damage, main
from dragon_report_test import wrapper


def fixture(mode="one_cycle"):
    rows = wrapper(mode)
    rows[1].update(seconds=3, hp=17)
    return rows


def server(*hits):
    totals = {}
    records = []
    for kind, taken in hits:
        records.append(dict(t=len(records), source=kind, taken=taken))
        totals[kind] = totals.get(kind, 0) + taken
    return dict(available=True, method="paired_drains", scope="setup_to_stop",
                afterSetupTick=181858, stoppedTick=183857, possiblyTruncated=False,
                records=records, takenByType=totals)


class CycleSummary(unittest.TestCase):
    def test_wins_need_a_recorded_and_replayed_wrapper_verdict(self):
        for outcome in ("zero_cycle", "one_cycle", "supplied_end_win"):
            rows = fixture(outcome)
            r = analyze(rows)
            self.assertEqual(r["corroboratedOutcome"], outcome)
            self.assertEqual(r["route"], outcome if outcome != "supplied_end_win" else "ordinary_fallback")
            self.assertFalse(r["creditsEligible"])
            self.assertEqual(analyze(rows[:-1])["state"], "unverified")
            rows[-1]["passed"] = False
            self.assertIsNone(analyze(rows)["corroboratedOutcome"])

    def test_legacy_end_pass_is_visible_but_not_corroborated(self):
        rows = fixture("supplied_end_win")
        rows.pop(-2)
        result = analyze(rows)
        self.assertTrue(result["legacyVerdict"])
        self.assertEqual(result["recordedOutcome"], "supplied_end_win")
        self.assertEqual(result["state"], "unverified")
        self.assertIsNone(result["corroboratedOutcome"])

    def test_failed_attempt_preserves_native_progress_through_death(self):
        rows = fixture()
        rows[1].update(dragonCycle=dict(uses=2, confirmed=2, placed=2, firstPerch=1, beforePerch=1))
        rows.insert(2, dict(rows[1], seconds=4, hp=0, screen="dead", dragonCycle={}))
        rows[3].update(ok=False, campaign=dict(phase="death"))
        result = analyze(rows)
        self.assertEqual(result["failure"], "death")
        self.assertEqual(result["native"]["confirmed"], 2)
        self.assertEqual(result["route"], "unresolved_cycle")
        self.assertFalse(result["serverDamage"]["verified"])

    def test_cap_must_follow_attempt_to_be_a_rescue(self):
        rows = fixture()
        rows[2].update(stoppedEarly=True, ok=False, cycleFailure="budget", terminalAt=2, clearedCaps=[221])
        rows.insert(1, dict(rows[1], event="cleared_cap", seconds=2.5, crystal=221))
        result = analyze(rows)
        self.assertEqual(result["route"], "crystal_rescue_attempt")
        self.assertEqual(result["capsAfterAttempt"], [221])
        self.assertTrue(result["stoppedEarly"])
        self.assertEqual(result["state"], "failed")
        rows[1]["seconds"] = 1
        self.assertEqual(analyze(rows)["route"], "crystal_clearance")

    def test_incomplete_staging_retains_real_zero_counts(self):
        rows = fixture()[:2]
        rows[1].update(screen="playing", dragonCycle=dict(uses=0, confirmed=0, status="staging"))
        r = analyze(rows)
        self.assertEqual(r["state"], "unverified")
        self.assertEqual(r["native"]["status"], "staging")
        self.assertIsNone(r["nativeHitWindow"])

    def test_reject_repeated_or_mixed_records(self):
        for key, value in (("epoch", "other"), ("creditsEligible", True), ("supplied", False)):
            rows = fixture()
            rows[2][key] = value
            with self.assertRaises(ValueError):
                analyze(rows)
        rows = fixture()
        with self.assertRaises(ValueError):
            analyze(rows + rows)

    def test_bed_damage_uses_only_bounded_server_receipts(self):
        data = server(("minecraft:bad_respawn_point", 1.37), ("minecraft:mob_attack", 5))
        self.assertEqual(damage(data)["bedDamageTaken"], 1.37)
        self.assertEqual(damage(data)["totalTaken"], 6.37)
        for change in (dict(method=None), dict(scope="unbounded_host_buffer"),
                       dict(takenByType={}), dict(stoppedTick=3), dict(records=[])):
            self.assertFalse(damage(dict(data, **change))["verified"])
        data["records"][0]["taken"] = -2
        self.assertFalse(damage(data)["verified"])

    def test_full_buffer_cannot_establish_zero_damage(self):
        self.assertEqual(damage(server())["bedDamageTaken"], 0)
        partial = damage(server(*[("minecraft:mob_attack", .5)]*64))
        self.assertTrue(partial["lowerBoundOnly"])
        self.assertIsNone(partial["bedDamageTaken"])
        self.assertEqual(partial["totalTaken"], 32)

    def test_contradictory_death_or_unknown_witness_never_counts(self):
        rows = fixture("zero_cycle")
        rows[1]["screen"] = "dead"
        self.assertIsNone(analyze(rows)["corroboratedOutcome"])
        rows = fixture()
        rows[3]["trace"][-1]["hp"] = None
        self.assertIsNone(analyze(rows)["corroboratedOutcome"])


def supplied(mixed=False):
    from end_fallback import measure
    from end_mixed_test import mixed_rows
    rows = mixed_rows()
    result = rows[-4]
    rows[-1]["serverDamage"] = server(("minecraft:bad_respawn_point", 2))
    result.update(seconds=5.1)
    report = dict(beforePerch=1, firstPerch=0, bossDamage=40, bossBefore=200, bossAfter=160,
                  useTick=6, arrivalTick=1, approachTick=2, descentTick=3, perchTick=None)
    result["campaign"]["dragonCycle"].update(report)
    for row in rows:
        if row["event"] == "sample":
            row["gameTick"] = row["observations"]["clientTick"]
            row["dragonCycle"].update(report)
    if mixed:
        rows.extend([dict(event="mixed_metrics", **measure(rows, mixed=True)),
                     dict(event="mixed_audit", outcome="supplied_mixed_win", warmStart=False,
                          dragonKilled=True, seenCredits=True),
                     dict(event="verdict", outcome="supplied_mixed_win", passed=True,
                          requireMixed=True, ironKit=True, version="test")])
    else:
        del rows[0]["mixedFight"]
        del rows[-2]
        result.update(ok=False, stoppedEarly=True, cycleFailure="budget")
        result["campaign"].update(complete=False, creditsSeen=False, phase="endgame")
        rows[-4].update(screen="playing")
    return [dict(r, supplied=True, creditsEligible=False, epoch="session",
                 instance="mineagent-lab-3", suite="cycle") for r in rows]


def early_fallback(*, crystal_first=False):
    rows = supplied()
    rows[-3].update(cycleFailure="crystal_clearance" if crystal_first else "bow_fallback", terminalAt=4.05)
    rows[-3]["campaign"]["dragonCycle"].update(status="post_hit_unsafe", failures=1)
    if crystal_first:
        # The crystal and the first arrow loss coincide. Arena ordering
        # gives the observed cap priority within the same sample.
        rows[5]["seconds"] = 2.05
        rows[4]["crystals"] = {}
        rows.insert(3, rows.pop(5))
    for r in rows:
        if r["event"] == "sample":
            terminal = r["seconds"] >= 4.05
            r["dragonCycle"].update(arrowsSpent=192-r["arrows"], terminal=terminal,
                                    failures=int(terminal), status="post_hit_unsafe" if terminal else "placed")
    return rows


class Comparison(unittest.TestCase):
    def test_disqualification_and_native_terminal_are_independent(self):
        for crystal, reason in [(False, "bow_fallback"), (True, "crystal_clearance")]:
            result = comparison(early_fallback(crystal_first=crystal))
            self.assertIsNone(result["outcome"])
            self.assertFalse(result["creditsEligible"])
            self.assertEqual(result["disqualification"], reason)
            self.assertEqual(result["firstWindow"]["cause"], "post_hit_unsafe")
            self.assertEqual(result["firstWindow"]["nativeDamage"], 40)
            self.assertEqual(result["firstWindow"]["confirmed"], 1)

    def test_disqualification_requires_a_replayable_first_reason_and_complete_receipts(self):
        for case in ("native", "order", "loss", "cap", "time", "stock", "spent", "missing", "win"):
            rows = early_fallback()
            result = rows[-3]
            if case == "native": result["cycleFailure"] = "post_hit_unsafe"
            if case == "order": result["cycleFailure"] = "crystal_clearance"
            if case == "loss": del rows[3]
            if case == "cap": del rows[5]
            if case == "time": result["terminalAt"] = 3.05
            if case == "stock": rows[4]["arrows"] += 1
            if case == "spent": rows[4]["dragonCycle"]["arrowsSpent"] = True
            if case == "missing": del result["terminalAt"]
            if case == "win": result["ok"] = True
            with self.subTest(case=case), self.assertRaises((KeyError, ValueError, RuntimeError)):
                comparison(rows)

    def test_native_hits_are_not_summed_across_polling_or_confused_with_fallback(self):
        r = comparison(supplied())
        self.assertIsNone(r["outcome"])
        self.assertFalse(r["creditsEligible"])
        self.assertEqual(r["timing"]["firstTerminalSampleTick"], 21)
        self.assertEqual(r["timing"]["gameTicks"], 93)
        self.assertEqual(r["firstWindow"]["observedHits"], [dict(hit=1, useTick=6, hpLost=40)])
        self.assertEqual(r["firstWindow"]["cause"], "budget")
        self.assertGreater(r["bossWitness"]["observedLoss"], r["firstWindow"]["nativeDamage"])
        self.assertEqual(r["player"]["bedDamageTaken"], 2)

    def test_mixed_win_needs_recomputed_metrics_and_persisted_evidence(self):
        self.assertEqual(comparison(supplied(True))["outcome"], "supplied_mixed_win")
        for index, change in [(-1, dict(passed=False)), (-2, dict(seenCredits=False)),
                              (-3, dict(afterClearDamage=500)), (3, dict(lost=6))]:
            rows = supplied(True)
            rows[index].update(change)
            with self.assertRaises((ValueError, RuntimeError)):
                comparison(rows)

    def test_skipped_first_hit_never_infers_a_tick_or_damage_split(self):
        rows = supplied()
        for r in rows:
            if r["event"] == "sample":
                r.update(beds=3)
                c = r["dragonCycle"]
            elif r["event"] == "result":
                c = r["campaign"]["dragonCycle"]
            else:
                continue
            c.update(placed=3, uses=2, confirmed=2, firstPerch=1, bossDamage=75)
        first = comparison(rows)["firstWindow"]
        self.assertEqual((first["unfired"], first["unconfirmed"], first["missingHitDetails"]), (1, 0, 1))
        self.assertEqual(first["observedHits"], [dict(hit=2, useTick=6, hpLost=40)])

    def test_accelerated_clocks_separate_wall_seconds_and_recorded_ticks(self):
        from end_arena import timing
        rows = supplied()
        rows[0]["speed"] = dict(rate=100, multiplier=5)
        for row in rows:
            if row["event"] == "sample":
                row["gameTick"] *= 5
        rows[-3]["timing"] = timing(rows[1], rows[-4])
        t = comparison(rows)["timing"]
        self.assertEqual((t["effectiveTPS"], t["gameSeconds"], t["wallSeconds"]), (100, 23.25, 5.1))
        rows[-3]["timing"]["gameTicks"] -= 1
        with self.assertRaises(RuntimeError):
            comparison(rows)

    def test_unconfirmed_use_is_not_credited_even_if_witness_hp_falls(self):
        rows = supplied()
        for row in rows:
            if row["event"] == "sample":
                c = row["dragonCycle"]
            elif row["event"] == "result":
                c = row["campaign"]["dragonCycle"]
            else:
                continue
            c.update(confirmed=0, beforePerch=0, bossAfter=None, bossDamage=0)
        first = comparison(rows)["firstWindow"]
        self.assertEqual(first["observedHits"], [])
        self.assertEqual((first["nativeDamage"], first["unconfirmed"], first["unfired"]), (0, 1, 0))

    def test_invalid_scope_damage_clocks_receipts_or_counters_fail_closed(self):
        for case in ["scope", "restore", "trace", "tick", "clock", "hp", "stock", "damage", "hit", "duplicate"]:
            rows = supplied()
            if case == "scope": rows[1]["epoch"] = "other"
            if case == "restore": rows.pop()
            if case == "trace": rows[-2]["trace"] = []
            if case == "tick": rows[2]["gameTick"] = 0
            if case == "clock": rows[-3]["timing"] = dict(gameTicks=42)
            if case == "hp": rows[1]["dragonCycle"]["bossAfter"] = float("nan")
            if case == "stock": rows[-4]["beds"] = 6
            if case == "damage": del rows[-1]["serverDamage"]
            if case == "hit": rows[1]["dragonCycle"]["confirmed"] = True
            if case == "duplicate": rows.append(rows[-1])
            with self.subTest(case=case), self.assertRaises((KeyError, ValueError, RuntimeError)):
                comparison(rows)

    def test_independent_errors_never_echo_paths_or_raw_values(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "private-name"
            rows = supplied()
            for row in rows:
                row["epoch"] = "private-key"
            rows[-3]["cycleFailure"] = rows[-3]["campaign"]["dragonCycle"]["status"] = "private-token"
            rows[-4]["dragonCycle"]["status"] = "private-token"
            path.write_text("".join(json.dumps(r) + "\n" for r in rows))
            output = io.StringIO()
            with patch("sys.argv", ["report", str(path)+".missing", str(path)]), contextlib.redirect_stdout(output):
                self.assertEqual(main(), 1)
            self.assertNotIn("private", output.getvalue())
            failed, parsed = map(json.loads, output.getvalue().splitlines())
            self.assertEqual(failed["error"], "invalid_or_incomplete_evidence")
            self.assertEqual(parsed["firstWindow"]["cause"], "other")


if __name__ == "__main__":
    unittest.main()
