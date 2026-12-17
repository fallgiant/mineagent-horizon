"""Regression fixtures for observed campaign oscillation."""
import json
import unittest

import oscillation


def route(pattern="AB", repeats=3):
    return [dict(event="campaign", seconds=i*4, dimension="overworld", respawns=0,
                 steps=i+5, attempts=i+32, inventory={"iron_ingot": 6}, strategy=name,
                 position=[55+2*(i % 2), 38-2*(i % 2), -70])
            for i, name in enumerate(pattern*repeats)]


def cycles(rows):
    return oscillation.analyze(map(json.dumps, rows))["cycles"]


class Oscillation(unittest.TestCase):
    def test_counters_and_polling_do_not_hide_flips_or_inflate_duration(self):
        rows = route("AB", 6)
        samples = [p for row in rows for p in (row, dict(row, seconds=row["seconds"]+1))]
        hit, = cycles(samples)
        self.assertEqual(hit["first"]["steps"], 5)
        self.assertEqual(hit["last"]["steps"], 16)
        self.assertEqual(hit["last"]["attempts"], 43)
        self.assertEqual(hit["flips"], 11)
        self.assertEqual(hit["seconds"], 44)
        self.assertEqual(hit["low"], [55, 36, -70])
        self.assertEqual(hit["high"], [57, 38, -70])

    def test_multiple_strategies_and_unrelated_prefix(self):
        for pattern in ("ABC", "ABAC"):
            rows = route(pattern)
            hit, = cycles([dict(rows[0], strategy="X"), *rows])
            self.assertEqual(hit["pattern"], list(pattern))

    def test_distinct_inventory_epochs_are_separate(self):
        rows = route("AB", 6)
        for row in rows[6:]:
            row["inventory"]["iron_ingot"] += 1
        self.assertEqual([hit["seconds"] for hit in cycles(rows)], [20, 20])

    def test_short_or_stationary_single_strategy_is_not_a_cycle(self):
        self.assertFalse(cycles(route("A", 50)))
        self.assertFalse(cycles(route("AB", 2)))
        self.assertFalse(cycles([dict(r, seconds=i) for i, r in enumerate(route())]))

    def test_movement_between_matching_endpoints_counts(self):
        for axis in range(3):
            rows = route()
            detour = dict(rows[2], seconds=9, position=rows[2]["position"].copy())
            detour["position"][axis] += 16
            rows.insert(3, detour)
            self.assertFalse(cycles(rows))

    def test_boundaries_split_evidence(self):
        for change in (dict(respawns=1), dict(strategy=None), dict(instance="other"),
                       dict(inventory={}), dict(dimension="nether")):
            rows = route()
            rows[2].update(change)
            self.assertFalse(cycles(rows), change)
        rows = route()
        for r in rows[3:]:
            r["seconds"] += 30
        self.assertFalse(cycles(rows))
        self.assertFalse(cycles([*route()[:3], {"event":"death"}, *route()[3:]]))

    def test_invalid_samples_are_not_clean_results(self):
        for rows in ([], [{"event":"campaign"}], [dict(route()[0], inventory=None)],
                     [dict(route()[0], seconds=float("nan"))], route()[::-1]):
            with self.assertRaises(ValueError):
                cycles(rows)


if __name__ == "__main__":
    unittest.main()
