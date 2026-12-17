"""Offline evidence tests for paired post-craft shaft trials."""
import math
import unittest

import shaft_rejoin_lab as m


def sample(wet=False):
    x, y, z = m.BASE

    def row(t, pos, strategy=None, legs=0):
        return dict(tick=t, pos=pos, ground=True, hp=20, wet=False, cursor=t,
                    pick=int(t > 0), strategy=strategy, legs=legs)

    side = [x+3, y, z]
    rows = [row(0, m.BASE), row(1, side)]
    if wet:
        rows += [row(2, side, "cut_return_step"), row(3, [x+4, y+1, z], "cut_return_step")]
    else:
        rows += [row(2, side, "rejoin_lake_probe"), row(3, m.BASE, "deep_lake_probe", 1),
                 row(4, [x-4, y-4, z], "deep_lake_probe", 1)]
    gain = dict(item="minecraft:diamond_pickaxe", requestedGain=1, verifiedGain=1)
    events = [dict(id=1, type="crafting_completed", data=dict(cleanupComplete=True, completed=[gain]))]
    events.extend(dict(id=i, type="mission_step_started") for i in range(2, 5))
    return rows, "e", dict(epoch="e", cursor=4, truncated=False, events=events), wet


class ShaftRejoinTest(unittest.TestCase):
    def test_layout(self):
        dry, wet = list(m.layout(False)), list(m.layout(True))
        self.assertEqual(wet, dry+[(tuple(m.CAP), tuple(m.CAP), "water")])
        for a, b, _ in wet:
            self.assertLessEqual(math.prod(t-s+1 for s, t in zip(a, b)), 32768)
        self.assertEqual(m.POLICY["goal"], "credits")
        self.assertFalse(set(m.POLICY) & {"target", "destination", "strategy", "trail", "lakeSearchLegs"})
        self.assertNotIn("diamond_pickaxe", m.BAG)
        self.assertEqual(m.BAG["diamond"], 2)
        self.assertEqual(dry[4], (tuple(m.ORE), tuple(m.ORE), "diamond_ore"))

    def test_outcomes(self):
        self.assertEqual(m.verify(*sample())["returned"], 3)
        self.assertTrue(m.verify(*sample(True))["refused"])
        for wet in (False, True):
            with self.assertRaises(RuntimeError):
                m.verify(*sample(wet)[:-1], not wet)

    def test_missing_return_or_progress(self):
        for index, patch in ((1, dict(pos=m.BASE)), (2, dict(strategy=None)),
                             (2, dict(legs=1)), (3, dict(ground=False)), (4, dict(pos=m.BASE)),
                             (4, dict(legs=0)), (4, dict(ground=False))):
            args = sample()
            args[0][index].update(patch)
            with self.assertRaises(RuntimeError):
                m.verify(*args)

    def test_blocked_exit_requires_actual_ascent(self):
        for patch in (dict(strategy="rejoin_lake_probe"), dict(legs=1), dict(pos=m.BASE),
                      dict(pos=[m.X, m.Y-1, m.Z]), dict(ground=False)):
            args = sample(True)
            args[0][-1].update(patch)
            with self.assertRaises(RuntimeError):
                m.verify(*args)

    def test_hazard_or_missed_receipt(self):
        for wet in (False, True):
            for patch in (dict(hp=19), dict(wet=True), dict(pick=0), dict(cursor=0)):
                args = sample(wet)
                args[0][2].update(patch)
                with self.assertRaises(RuntimeError):
                    m.verify(*args)
            for patch in (dict(truncated=True), dict(epoch="new"), dict(events=[])):
                args = sample(wet)
                args[2].update(patch)
                with self.assertRaises(RuntimeError):
                    m.verify(*args)
            for field in ("cleanup", "gain", "hurt"):
                args = sample(wet)
                events = args[2]["events"]
                if field == "cleanup":
                    events[0]["data"]["cleanupComplete"] = False
                elif field == "gain":
                    events[0]["data"]["completed"][0]["verifiedGain"] = 0
                else:
                    events[1]["type"] = "player_hurt"
                with self.assertRaises(RuntimeError):
                    m.verify(*args)


if __name__ == "__main__":
    unittest.main()
