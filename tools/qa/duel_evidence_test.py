"""Offline tests for the paired duel audit."""
import json
import math
import unittest

import duel_evidence as audit
from duel_evidence import A, B


def fixture(names, candidate="new"):
    # Two pairs per scenario, one B sweep plus one timeout and an A win.
    def group(n):
        return dict(summary=dict(bouts=4*n, clients={A: dict(wins=n), B: dict(wins=2*n)},
                                 timeouts=n, double_ko=0), paired_sweeps={A: 0, B: n},
                    split=0, with_draw=n)
    n = len(names)
    return dict(builds={A: "baseline", B: candidate}, paired_bouts=2*n, overall=group(n),
                by_scenario={k: group(1) for k in names},
                by_mode=dict(legit={A: dict(wins=n), B: dict(wins=n)},
                             insane={A: dict(wins=0), B: dict(wins=n)}))


class TestEvidence(unittest.TestCase):
    def test_exact_binomial_boundaries_and_interior(self):
        self.assertAlmostEqual(audit.binary(0, 8)["exact95"][1], 1-0.025**(1/8))
        self.assertAlmostEqual(audit.binary(8, 8)["exact95"][0], 0.025**(1/8))
        lo, hi = audit.binary(5, 10)["exact95"]
        self.assertAlmostEqual(lo, 0.1870860284)
        self.assertAlmostEqual(hi, 0.8129139716)

    def test_denominator_and_clustering(self):
        row = audit.analyze([json.dumps(fixture(list("abcdefghi")))])["comparisons"][0]
        self.assertEqual(row["overall"]["candidate_rate"], 0.5)
        self.assertEqual(row["overall"]["timeouts"], 9)
        self.assertEqual(row["overall"]["pairs"], 18)
        self.assertAlmostEqual(row["overall"]["pair_hoeffding95"][0], 0.5-math.sqrt(math.log(40)/36))
        self.assertEqual(row["by_mode"]["legit"]["trials"], 18)
        self.assertEqual(row["by_scenario"]["a"]["pair_hoeffding95"], [0, 1])

    def test_repeated_or_previously_seen_scenarios_excluded(self):
        report = audit.analyze(map(json.dumps, [fixture(["a"]), fixture(["b"], "other"),
                                                 fixture(["a", "b", "c"]), fixture(["c"])]))
        self.assertEqual(report["verified_holdouts"], [])
        a, b, c, d = [r["retrospective_only"] for r in report["comparisons"]]
        for record in (a, b, d):
            self.assertIsNone(record["results"])
        self.assertEqual(c["new_scenarios"], ["c"])
        self.assertEqual(c["results"]["pairs"], 2)
        self.assertEqual(set(c["excluded"]), {"a", "b"})
        self.assertNotIn("by_mode", c)

    def test_corrupt_input_fails_with_line_number(self):
        good = json.dumps(fixture(["a"]))
        for path, value in [
                ("paired_bouts", True), ("overall.split", -1), ("overall.with_draw", 0),
                ("overall.summary.timeouts", 0), ("by_scenario", {}),
                ("by_mode.legit.DuelQA_B.wins", 0), ("builds.DuelQA_A", "new")]:
            bad = fixture(["a"])
            target = bad
            *keys, k = path.split(".")
            for key in keys:
                target = target[key]
            target[k] = value
            with self.subTest(path=path), self.assertRaisesRegex(ValueError, "line 2"):
                audit.analyze([good, json.dumps(bad)])
        with self.assertRaisesRegex(ValueError, "line 2"):
            audit.analyze([good, "{"])
        with self.assertRaisesRegex(ValueError, "empty archive"):
            audit.analyze([])

    def test_archived_comparison(self):
        with audit.ARCHIVE.open() as f:
            comparisons = audit.analyze(f)["comparisons"]
        r = next(c for c in comparisons if c["candidate"].endswith("73703f82e97f")
                 and c["overall"]["pairs"] == 36)
        self.assertEqual(r["overall"]["candidate_wins"], 46)
        self.assertEqual(r["by_mode"]["legit"]["wins"], 21)
        self.assertEqual(r["by_mode"]["insane"]["wins"], 25)
        self.assertEqual(r["retrospective_only"]["results"]["candidate_wins"], 15)
        self.assertEqual(r["retrospective_only"]["results"]["timeouts"], 3)


if __name__ == "__main__":
    unittest.main()
