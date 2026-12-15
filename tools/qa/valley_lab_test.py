"""Offline valley evidence checks. No game or socket access."""
import unittest

import valley_lab as v


def samples():
    rows = []
    for dx in range(18):
        rows.append(dict(tick=50+dx*5, screen="playing", pos=[v.X+dx, v.Y-min(dx, 4), v.Z],
                         strategy=v.STRATEGY if dx else None, checked=True,
                         legs=1, goal=[v.X+17, v.BANK, v.Z], health=20,
                         wet=False, ground=True, air=300, broken=0))
    return rows


class Valley(unittest.TestCase):
    def test_checked_entry_and_arrival(self):
        result = v.verify(samples())
        self.assertEqual(result["elapsedTicks"], 80)
        self.assertEqual(result["arrival"], result["destination"])

    def test_equipping_is_sampled_without_excusing_a_timing_gap(self):
        rows = samples()
        rows[0]["tick"] = 20
        setup = [dict(rows[0], screen="inventory", tick=t) for t in (30, 40, 48)]
        with self.assertRaises(RuntimeError):
            v.verify(rows)
        v.verify(rows[:1]+setup+rows[1:])
        for change in (dict(screen="container"), dict(health=19), dict(wet=True),
                       dict(pos=[v.X+1, v.Y, v.Z])):
            with self.assertRaises(RuntimeError):
                v.verify(rows[:1]+[dict(setup[0], **change)]+setup[1:]+rows[1:])
        rows[5]["screen"] = "inventory"
        with self.assertRaises(RuntimeError):
            v.verify(rows[:1]+setup+rows[1:])

    def test_cannot_credit_an_unchecked_or_generic_leg(self):
        for change in (dict(strategy="surface_forage"), dict(checked=False),
                       dict(legs=2), dict(goal=[v.X+19, v.BANK, v.Z])):
            rows = samples()
            rows[6].update(change)
            with self.assertRaises(RuntimeError):
                v.verify(rows)
        with self.assertRaises(RuntimeError):
            v.verify([dict(row, strategy=None) for row in samples()])

    def test_reject_a_missed_or_unsafe_descent(self):
        for change in (dict(health=19), dict(air=290), dict(wet=True), dict(broken=1)):
            rows = samples()
            rows[7].update(change)
            with self.assertRaises(RuntimeError):
                v.verify(rows)
        for rows in [samples()[3:], samples()[:-4], samples()[:2]+samples()[-2:],
                     samples()[:-1]+[dict(samples()[-1], ground=False)]]:
            with self.assertRaises(RuntimeError):
                v.verify(rows)


if __name__ == "__main__":
    unittest.main()
