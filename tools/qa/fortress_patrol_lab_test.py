"""Offline scoring for the autonomous mixed-patrol fortress approach."""
import unittest
from unittest.mock import patch

import fortress_patrol_lab as lab


def sample(sign, lane=16):
    mobs = [dict(id=i, type="minecraft:"+kind, pos=[sign*x+.5, lab.Y, z+.5])
            for i, (kind, x, z) in enumerate(lab.PATROL)]
    rows = []
    for x in range(-22, 17):
        z = min(lane, 2*(x+22))
        rows.append(dict(tick=5*(x+22), ground=True, health=20, combat=False,
                         pos=[sign*x+.5, lab.Y, z+.5], mobs=mobs,
                         kind="fortress", action="baritone.goto"))
    return rows


class Patrol(unittest.TestCase):
    def test_mirrored_passage(self):
        for sign in (1, -1):
            rows = sample(sign)
            verdict = lab.verify(rows, sign)
            self.assertGreater(verdict["closestPiglin"], 12)
            self.assertEqual(verdict["patrolLayout"], "zombified_positive_z_flank")
            self.assertEqual(verdict["mirror"], sign < 0)
            a, y, z, b, y2, z2 = map(int, lab.deck(sign).split())
            self.assertEqual((y, y2), (lab.Y-1, lab.Y-1))
            self.assertEqual((a, b), (15, 25) if sign == 1 else (-25, -15))
            self.assertEqual((z, z2), (-20, 20))
            self.assertTrue(lab.reached(rows[-1], sign))
            self.assertFalse(lab.reached(rows[-1], -sign))
            self.assertFalse(lab.reached(dict(rows[-1], ground=False), sign))

    def test_flank_initial_separation_does_not_accept_a_vacated_center(self):
        _, x, z = lab.PATROL[-1]
        self.assertGreater(z, 9)
        self.assertTrue(all((x-a)**2+(z-b)**2 >= 100 for _, a, b in lab.PATROL[:2]))
        rows = sample(1, 12)
        for row in rows:
            if abs(row["pos"][0]-.5) < 3:
                row["mobs"] = [dict(e, pos=[4, lab.Y, 12+i]) if i < 2 else e
                               for i, e in enumerate(row["mobs"])]
        with self.assertRaises(RuntimeError):
            lab.verify(rows, 1)

    def test_reject_straight_dash_wrong_goal_or_early_stop(self):
        rows = sample(1)
        for trial in (sample(1, 0), rows[:25], [dict(r, action=None) for r in rows],
                      [dict(r, kind="pearls") for r in rows], [dict(r, mobs=[]) for r in rows]):
            with self.assertRaises(RuntimeError):
                lab.verify(trial, 1)

    def test_missing_patrol_contact_or_unsafe_route(self):
        for changes in (dict(mobs=[]), dict(health=19), dict(tick=500), dict(combat=True),
                        dict(pos=[.5, 112, .5])):
            rows = sample(1)
            rows[22].update(changes)
            with self.assertRaises(RuntimeError):
                lab.verify(rows, 1)
        rows = sample(-1)
        rows[22]["mobs"] = [dict(e, pos=[2, lab.Y, 14]) for e in rows[22]["mobs"]]
        with self.assertRaises(RuntimeError):
            lab.verify(rows, -1)

    def test_no_hints_no_gold_no_loot(self):
        self.assertTrue(lab.POLICY["freshWorld"])
        self.assertEqual(lab.POLICY["goal"], "credits")
        self.assertFalse({"x", "z", "target", "stages", "heading", "destination"} & lab.POLICY.keys())
        for item in lab.KIT.values():
            self.assertFalse(any(k in item for k in ("gold", "eye", "blaze", "ender")))

    def test_no_commands_during_play(self):
        runner = object.__new__(lab.Patrol)
        runner.playing = True
        with patch.object(lab.mq, "ctl") as ctl:
            with self.assertRaises(RuntimeError):
                runner.command("say bad")
            ctl.assert_not_called()


if __name__ == "__main__":
    unittest.main()
