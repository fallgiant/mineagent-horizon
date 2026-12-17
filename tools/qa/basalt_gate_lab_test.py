import unittest
from collections import Counter
from unittest.mock import patch

import basalt_gate_lab as b


class BasaltTests(unittest.TestCase):
    def setUp(self):
        self.rows = [dict(tick=t, seconds=t/20, dim=b.NETHER, pos=[x, 32, z],
                          hp=20, ground=True, unsafe=False)
                     for t, x, z in [(0, .5, .5), (4, .25, -.4), (8, -.5, -.5),
                                     (12, -.5, -.5), (16, -.5, -.5)]]

    def test_geometry(self):
        self.assertEqual(Counter(b.EXPECTED.values()),
                         {b.BASALT: 42, "obsidian": 14, b.PORTAL: 6, b.LAVA: 1539})
        self.assertTrue(all(v == b.LAVA for (x, y, z), v in b.EXPECTED.items() if y <= 30))
        self.assertEqual(b.EXPECTED[-2, 39, -2], b.BASALT)
        self.assertEqual(b.EXPECTED[-1, 31, 1], b.LAVA)
        self.assertEqual(len(b.KIT), 28)

    def test_crop_audit(self):
        cells = [[*p, "minecraft:"+v] for p, v in b.EXPECTED.items()]
        with patch.object(b.mq, "ctl", return_value={"blocks": cells}):
            b.inspect()
            for p in ((0, 32, 0), (-2, 35, 0), (-2, 33, -2), (1, 30, -4)):
                row = next(r for r in cells if tuple(r[:3]) == p)
                initial, row[3] = row[3], "minecraft:cobblestone"
                with self.assertRaises(RuntimeError):
                    b.inspect()
                row[3] = initial

    def test_only_setup_may_wait_for_missing_aperture(self):
        cells = [[*p, v] for p, v in b.EXPECTED.items()]
        pending = {"blocks": [c for c in cells if c[3] != b.PORTAL]}
        partial = {"blocks": pending["blocks"] + [next(c for c in cells if c[3] == b.PORTAL)]}
        with patch.object(b, "ticks") as wait, patch.object(b.mq, "ctl") as read:
            read.side_effect = [pending, partial, {"blocks": cells}]
            b.inspect(awaiting_portal=True)
            self.assertEqual(wait.call_count, 2)
            for initial, count, reply in [(False, 1, pending), (True, 4, pending),
                                          (True, 1, {"blocks": pending["blocks"][1:]}),
                                          (True, 1, {"blocks": cells+[[0, 32, 0, "stone"]]})]:
                read.reset_mock()
                read.side_effect = [reply]*count
                with self.assertRaises(RuntimeError):
                    b.inspect(awaiting_portal=initial)
                self.assertEqual(read.call_count, count)

    def test_sustained_staging(self):
        self.assertEqual(b.verify(self.rows)["exitTicks"], 8)
        self.assertEqual(b.verify(self.rows)["settledTicks"], 8)
        with self.assertRaises(RuntimeError):
            b.verify(self.rows[:-1])
        for pos in ([.5, 32, .5], [-.5, 32, -.15], [-3.5, 32, .5], [-2.5, 32, 1.5]):
            with self.assertRaises(RuntimeError):
                b.verify(self.rows[:2]+[dict(r, pos=pos) for r in self.rows[2:]])

    def test_failed_intermediate_observations(self):
        for change in [dict(dim=b.OVER), dict(hp=19), dict(pos=[-.5, 32, 1.5]),
                       dict(unsafe=True), dict(tick=20), dict(ground=False)]:
            with self.assertRaises(RuntimeError):
                b.verify(self.rows[:2]+[dict(self.rows[2], **change)]+self.rows[3:])

    def test_no_assistance_audit(self):
        for stream, event in [("events", dict(event="user-input")), ("events", dict(event="teleport")),
                              ("events", dict(event="dimension")),
                              ("input-log", dict(origin="game", kind="command"))]:
            with patch.object(b.mq, "ctl", return_value=dict(last=1, events=[dict(event, seq=1)])):
                with self.assertRaises(RuntimeError):
                    b.audit({stream: 0}, [], itinerary=())


if __name__ == "__main__":
    unittest.main()
