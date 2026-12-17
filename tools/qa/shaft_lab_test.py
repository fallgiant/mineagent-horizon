"""Offline positive and negative evidence tests for disposable shaft trials."""
from copy import deepcopy
import unittest
from unittest.mock import patch

import shaft_lab as lab
from shaft_lab import X, Y, Z


def evidence(case):
    cells = lab.envelope(case)
    rows = []

    def add(depth, x=.5, strategy=None, kind=None, running=True):
        rows.append(dict(tick=10+len(rows)*8, running=running, cursor=6+int(bool(rows)),
                         pos=[X+x, Y-depth, Z+.5], ground=True, hp=20, wet=False, air=300,
                         strategy=strategy, move=dict(kind=kind), handles=strategy == "shaft_up"))

    add(0, x=.87, running=False)
    if case == "return":
        for depth in range(lab.DEPTH):
            add(depth, strategy="shaft_down", kind="downward")
            cells[lab.col(depth+1)] = "dirt"
        for depth in range(lab.DEPTH, 0, -1):
            add(depth, strategy="shaft_up", kind="pillar")
        add(0)
        add(0, running=False)
    else:
        for depth in range(4):
            add(depth, x=.5+depth, strategy="stone_stair", kind="descend")
        add(3, x=3.5, running=False)
        del cells[X+1, Y-1, Z]
    page = dict(epoch="session", cursor=7, truncated=False, events=[dict(id=7, type="campaign_started")])
    return rows, page, cells


class Shaft(unittest.TestCase):
    def test_autonomous_roundtrip(self):
        rows, page, cells = evidence("return")
        proof = lab.verify("return", rows, "session", page, cells)
        self.assertEqual(proof["column"], ["dirt"]*8+["stone"])
        self.assertLess(proof["centeredTick"], proof["bottomTick"])
        self.assertLessEqual(proof["bottomTick"], proof["pillarTick"])
        self.assertNotIn("stick", lab.KIT)
        self.assertNotIn("waypoints", lab.POLICY)

    def test_refuses_hidden_hazards_and_reaches_other_ground(self):
        for case, hazard in (("pit", "air"), ("lava", "lava")):
            rows, page, cells = evidence(case)
            proof = lab.verify(case, rows, "session", page, cells)
            self.assertEqual(proof["column"][:3], ["stone", "stone", hazard])
            self.assertIsNone(proof["pillarTick"])
            with self.assertRaises(RuntimeError):
                lab.verify(case, rows, "session", page, {**cells, lab.col(2): "air"})
            rows[1]["move"]["kind"] = "downward"
            with self.assertRaises(RuntimeError):
                lab.verify(case, rows, "session", page, cells)

    def test_rejects_unverified_materials(self):
        rows, page, cells = evidence("return")
        for p, value in [(lab.col(8), "stone"), (lab.col(1), "air"),
                         (lab.col(9), "lava"), ((X+1, Y-3, Z), "air")]:
            with self.subTest(p=p), self.assertRaises(RuntimeError):
                lab.verify("return", rows, "session", page, {**cells, p: value})

    def test_rejects_unsafe_or_partial_run(self):
        original, page, cells = evidence("return")
        for i, change in [(0, dict(pos=[X+.5, Y, Z+.5])), (2, dict(pos=[X+.9, Y-1, Z+.5])),
                          (4, dict(hp=19)), (5, dict(wet=True)), (6, dict(air=297)),
                          (8, dict(tick=800)), (9, dict(ground=False)), (-1, dict(ground=False)),
                          (11, dict(running=False)), (-1, dict(cursor=5)), (-1, dict(running=True))]:
            with self.subTest(i=i, change=change), self.assertRaises(RuntimeError):
                rows = deepcopy(original)
                rows[i].update(change)
                lab.verify("return", rows, "session", page, cells)

    def test_trajectory_alone_is_not_campaign_proof(self):
        rows, page, cells = evidence("return")
        for key in ("strategy", "move", "handles"):
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                lab.verify("return", [{**r, key: None} for r in rows], "session", page, cells)
        for change in [dict(epoch="other"), dict(cursor=8), dict(truncated=True),
                       dict(events=[dict(id=7, type="player_died")]),
                       dict(events=page["events"]+[dict(id=8, type="navigation_started")], cursor=8)]:
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                lab.verify("return", rows, "session", {**page, **change}, cells)

    def test_campaign_has_no_external_navigation(self):
        for case in lab.CASES:
            rows, page, cells = evidence(case)
            calls = []

            def call(tool, **args):
                calls.append((tool, args))
                return {"agent.campaign_start": dict(active=True), "agent.campaign_cancel": dict(active=False),
                        "agent.wait": page}[tool]

            with patch.object(lab, "setup"), patch.object(lab, "sample", side_effect=rows), \
                 patch.object(lab, "observe", return_value=cells), patch.object(lab.mq, "call", side_effect=call), \
                 patch.object(lab.mq, "ctl", return_value=dict(last=7, events=[])) as ctl, \
                 patch.object(lab.field, "cmd", side_effect=AssertionError("post-handoff command")), \
                 patch.object(lab.time, "sleep"):
                lab.trial(None, "session", lambda: False, case)
            self.assertEqual([k for k, _ in calls], ["agent.campaign_start", "agent.campaign_cancel", "agent.wait"])
            self.assertEqual(calls[0][1], lab.POLICY)
            self.assertTrue(all(c.args[0] in ("input-log", "events") for c in ctl.call_args_list))


if __name__ == "__main__":
    unittest.main()
