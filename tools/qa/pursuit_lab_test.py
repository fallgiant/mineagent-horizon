import unittest
import pursuit_lab as lab


class Pursuit(unittest.TestCase):
    def test_requires_damage_during_evasion_then_retreat_without_injury(self):
        x, y, z = lab.arena.ORIGIN
        start = dict(tick=20, pos=[x,y,z], hp=lab.arena.HP, zombies={1:20, 2:20}, phase=None)
        rows = [dict(start, tick=20+i, pos=[x-i*.25,y,z], zombies={1:13,2:20},
                     phase="evading_mobs") for i in (5,10,15,20)]
        self.assertEqual(lab.score(start, rows)["hitAfterTicks"], 5)
        for bad in [dict(hp=9),dict(phase="foraging"),dict(zombies={1:13}),
                    dict(zombies={1:20,2:20}),dict(pos=[x,y,z]),dict(tick=32)]:
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                lab.score(start, [dict(r, **bad) for r in rows])
