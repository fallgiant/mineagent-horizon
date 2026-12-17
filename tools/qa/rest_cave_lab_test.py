"""Offline evidence tests for matched cave nights."""
import unittest
from unittest.mock import patch

import rest_cave_lab as cave
import rest_lab_test as base

CLEAN = dict(available=True, scope="setup_to_stop", possiblyTruncated=False, records=[])


def trace(case):
    start = dict(base.START, pos=cave.ORIGIN, mob=8, at=cave.zombie(case))
    if case == "safe":
        with patch.object(base.a, "HEAD", cave.HEAD):
            rows = [dict(start, **r) for r in base.trace()]
    else:
        rows = []
        for delta in range(5, 101, 5):
            clock = start["clock"] + delta
            rows.append(dict(start, tick=start["tick"]+delta, clock=clock, dayTime=clock,
                             canSleepNow=True, sleepingHead=None, creativeSeen=False,
                             active=True, respawns=0, rest=dict(head=None, status="idle",
                             refusals=0, clicks=0, sleeps=0, mornings=0)))
    return start, rows


class Cave(unittest.TestCase):
    def test_matched_chambers(self):
        for case in cave.OFFSETS:
            start, rows = trace(case)
            self.assertGreater(abs(start["at"][0]-start["pos"][0]), 8)
            self.assertEqual(abs(start["at"][0]-cave.HEAD[0]-.5) < 8, case == "blocked")
            proof = cave.verify(case, start, rows, CLEAN)
            self.assertGreaterEqual(proof["observedTicks"], 90)

    def test_no_credits_for_sleep_at_another_bed_or_forced_dawn(self):
        start, rows = trace("safe")
        for bad in (rows[-2:], [dict(r, sleeping=base.a.HEAD) for r in rows]):
            with self.assertRaises(RuntimeError):
                cave.verify("safe", start, bad, CLEAN)

    def test_hidden_monster_rejects_even_a_refused_click(self):
        for field, value in (("clicks", 1), ("refusals", 1), ("head", cave.HEAD), ("status", "aiming")):
            start, rows = trace("blocked")
            rows[4]["rest"][field] = value
            with self.assertRaises(RuntimeError):
                cave.verify("blocked", start, rows, CLEAN)

    def test_no_substitute_monster_or_damage(self):
        for case in cave.OFFSETS:
            start, rows = trace(case)
            for change in (dict(mob=42), dict(at=cave.ORIGIN), dict(pos=[0, 124, 0])):
                with self.assertRaises(RuntimeError):
                    cave.verify(case, start, [dict(rows[0], **change), *rows[1:]], CLEAN)
            for change in (dict(records=[{"taken": 1}]), dict(possiblyTruncated=True), dict(scope="unbounded")):
                with self.assertRaises(RuntimeError):
                    cave.verify(case, start, rows, dict(CLEAN, **change))

    def test_no_early_exit_or_frozen_night(self):
        start, rows = trace("blocked")
        for bad in (rows[:12], rows[4:], [dict(r, clock=start["clock"]) for r in rows]):
            with self.assertRaises(RuntimeError):
                cave.verify("blocked", start, bad, CLEAN)
        for change in (dict(active=False), dict(canSleepNow=False), dict(uses=4), dict(respawns=1)):
            with self.assertRaises(RuntimeError):
                cave.verify("blocked", start, [dict(rows[0], **change), *rows[1:]], CLEAN)


if __name__ == "__main__":
    unittest.main()
