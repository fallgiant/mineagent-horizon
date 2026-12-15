"""Synthetic receipts only. No launches, saves or live control."""
import unittest

from cycle_report import analyze, damage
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


if __name__ == "__main__":
    unittest.main()
