import unittest
from unittest.mock import patch
import basalt_span_lab as b


def trace():
    points = [(.5, 32, .5, 0), (.5, 32, -.5, 0), (-.5, 32, -.5, 0)]
    points.extend((x+.5, y+1, z+.5, i) for i, (x, y, z) in enumerate(b.STAIR+b.SPAN))
    points.extend((x, 40, -1.5, 23) for x in (9.5, 10.5, 10.5, 10.5))
    return [dict(pos=[x, y, z], ground=True, hp=20, tick=i*5, dim=b.NETHER,
                 seconds=i/4, unsafe=False, supports=["cobblestone"]*n)
            for i, (x, y, z, n) in enumerate(points)]


class SpanTests(unittest.TestCase):
    before, after = {"cobblestone": 226}, {"cobblestone": 203}

    def test_geometry_and_real_edits(self):
        self.assertEqual(len(set(b.BUILT)), 23)
        self.assertEqual(b.ORIGINAL[b.STAIR[0]], b.gate.BASALT)
        self.assertEqual(b.ORIGINAL[9, 39, -2], "netherrack")
        self.assertTrue(all(b.ORIGINAL[x, 31, -2] == b.gate.LAVA for x in range(2, 9)))
        cells = dict(b.ORIGINAL)
        self.assertEqual(b.receipts(cells), [])
        for i, p in enumerate(b.BUILT):
            self.assertNotIn(p, cells)
            cells[p] = "dirt"
            self.assertEqual(len(b.receipts(cells)), i+1)
        for p in [(0, 33, 0), (10, 39, -2), (5, 31, -2), b.BUILT[5], (3, 40, -2)]:
            with self.assertRaises(RuntimeError):
                b.receipts({**cells, p: "obsidian"})

    def test_verdict(self):
        rows = trace()
        result = b.verify(rows, self.before, self.after)
        self.assertEqual(result["placed"], {"cobblestone": 23})
        self.assertEqual(result["settledTicks"], 10)
        for case in (rows[:-1], [rows[0], *rows[-3:]], [dict(r, ground=False)
                     if 3 <= r["pos"][0] < 7 else r for r in rows]):
            with self.assertRaises(RuntimeError):
                b.verify(case, self.before, self.after)
        with self.assertRaises(RuntimeError):
            b.verify(rows, self.before, {"cobblestone": 204})

    def test_unsafe_or_unobserved(self):
        for index, change in [(0, dict(supports=["dirt"])), (4, dict(hp=19)),
                              (5, dict(unsafe=True)), (6, dict(tick=49)),
                              (7, dict(dim=b.gate.OVER)), (9, dict(supports=[])),
                              (-1, dict(pos=[9.99, 40, -1.5]))]:
            rows = trace()
            rows[index].update(change)
            with self.assertRaises(RuntimeError):
                b.verify(rows, self.before, self.after)

    def test_input_veto(self):
        for stream, event in [("events", dict(event="user-input")), ("events", dict(event="teleport")),
                              ("input-log", dict(origin="game", kind="command"))]:
            with patch.object(b.mq, "ctl", return_value=dict(last=1, events=[dict(event, seq=1)])):
                with self.assertRaises(RuntimeError):
                    b.audit({stream: 0}, [], itinerary=())

    def test_handoff_commands_only_after_cancel(self):
        with patch("nether_field.INSTANCE", "mineagent-lab-4"):
            trial = b.BasaltSpan("epoch", "basalt_span", 0, None, lambda: False)
        trial.stats["hurt"] = "qa_hurt"
        trial.before = self.before
        rows, controls, commands = trace(), [], []
        current = iter(rows)
        row = None

        def guard(dim):
            nonlocal row
            self.assertEqual(dim, b.NETHER)
            row = next(current, rows[-1])
            return dict(gamemode="survival", ticks=row["tick"])

        def call(tool, **params):
            if tool == "game.get_state":
                return dict(dimension=b.NETHER, position=row["pos"], onGround=True, health=20, dead=False)
            if tool != "agent.campaign_status":
                controls.append(tool)
                if tool == "agent.campaign_start":
                    self.assertEqual(params, dict(b.POLICY, allowPlace=True, seconds=190))
            return dict(active=len(controls) == 1)

        def command(cmd, dim, verdict):
            self.assertEqual(controls, ["agent.campaign_start", "agent.campaign_cancel"])
            self.assertFalse(trial.playing)
            self.assertLess(len(cmd), 256)
            self.assertEqual(verdict, "Test passed")
            commands.append(cmd)

        trial.guard, trial.command = guard, command
        with patch.object(b.mq, "ctl", return_value={"last": 0, "events": []}), \
                patch.object(b.mq, "call", side_effect=call), patch.object(b.time, "sleep"), \
                patch.object(b, "report"), patch.object(b, "counts", return_value=self.after), \
                patch.object(b, "read_blocks", side_effect=lambda: row["supports"]):
            trial.fight(180)
        self.assertIn("qa_hurt matches 0", commands[0])
        self.assertIn("netherrack", commands[1])
        self.assertEqual(" ".join(commands).count(" cobblestone"), 23)
        self.assertEqual(" ".join(commands).count(" nether_portal"), 6)


if __name__ == "__main__":
    unittest.main()
