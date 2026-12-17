"""Supply, terrain and event proof checks. No live game connection."""
from copy import deepcopy
import unittest
from unittest.mock import patch

import canopy_lab as lab
from canopy_lab import X, Y, Z


def evidence(case):
    cells = {(x, Y-1, z): "dirt" for x in range(X-2, X+4) for z in range(Z-3, Z+3)}
    cells.update({p: lab.LOG+"[axis=y]" for p in lab.trunk(case)})
    cells[X+1, Y, Z] = cells[X, Y, Z-1] = "leaf_litter[facing=west,segment_amount=2]"
    if case == "blocked":
        del cells[lab.PIT]
        cells[X+2, Y-6, Z] = "glass"
    if case == "rooted":
        cells[X, Y+5, Z] = lab.LEAF+"[distance=1,persistent=false,waterlogged=false]"
    initial = deepcopy(cells)
    rows = []

    def row(y, dx=0, dz=0, move=None, ground=True, running=True):
        rows.append(dict(tick=7+len(rows)*5, cursor=2+int(bool(rows)), hp=20, air=300, ground=ground,
                         wet=False, pos=[X+dx, Y+y, Z+dz], running=running,
                         strategy="leave_canopy" if running else None, move=dict(kind=move)))
    row(lab.height(case), running=False)
    if case == "rooted":
        for y in (6, 5, 4):
            row(y, move="downward")
            del cells[X, Y+y-1, Z]
    row(3, move="fall")
    direction = (0, -1) if case == "blocked" else (1, 0)
    row(2, *direction, ground=False)
    row(0, *direction)
    for _ in range(2):
        row(0, *direction, running=False)
    page = dict(epoch="e", cursor=3, events=[dict(type="campaign_started", id=3)], truncated=False)
    return initial, cells, rows, page


class Canopy(unittest.TestCase):
    def test_all_cases(self):
        for case in lab.CASES:
            initial, cells, rows, page = evidence(case)
            self.assertEqual(lab.terrain(case, initial, False), [])
            proof = lab.verify(case, rows, "e", page, cells)
            self.assertEqual(len(proof["logCuts"]), 2 if case == "rooted" else 0)
            self.assertEqual(proof["landing"], rows[-1]["pos"])
            self.assertGreaterEqual(proof["holdTicks"], 8)

    def test_blocked_route_rejects_wrong_side_even_if_bot_recovers(self):
        _, cells, rows, page = evidence("blocked")
        rows[-4]["pos"] = [X+1, Y+2, Z]
        with self.assertRaisesRegex(RuntimeError, "blocked runout"):
            lab.verify("blocked", rows, "e", page, cells)

    def test_canopy_integrity(self):
        initial, cells, rows, page = evidence("rooted")
        initial[X, Y+5, Z] = lab.LEAF+"[persistent=true,waterlogged=false]"
        with self.assertRaises(RuntimeError):
            lab.terrain("rooted", initial, False)
        for p, name in [((X, Y, Z), "air"), ((X, Y+3, Z), lab.LOG+"[axis=y]"),
                        ((X+1, Y-1, Z), "air"), ((X-1, Y, Z), lab.LOG+"[axis=x]")]:
            with self.subTest(p=p), self.assertRaises(RuntimeError):
                lab.verify("rooted", rows, "e", page, {**cells, p: name})

    def test_damage_delay_intervention_wrong_controller(self):
        _, cells, original, page = evidence("rooted")
        for i, changes in [(0, dict(ground=False)), (1, dict(hp=19)), (2, dict(wet=True)),
                           (3, dict(tick=150)), (-1, dict(ground=False)), (-1, dict(running=True)),
                           (-1, dict(cursor=1)), (-1, dict(tick=original[-2]["tick"]))]:
            with self.subTest(i=i, changes=changes), self.assertRaises(RuntimeError):
                rows = deepcopy(original)
                rows[i].update(changes)
                lab.verify("rooted", rows, "e", page, cells)
        for key in ("strategy", "move"):
            with self.assertRaises(RuntimeError):
                lab.verify("rooted", [{**r, key: None} for r in original], "e", page, cells)

    def test_native_history_cannot_be_truncated_or_spliced(self):
        _, cells, rows, page = evidence("drop")
        for changes in [dict(epoch="other"), dict(cursor=4), dict(truncated=True),
                        dict(events=[dict(type="disconnected", id=3)]),
                        dict(cursor=4, events=page["events"]+[dict(type="block_placed", id=4)])]:
            with self.subTest(changes=changes), self.assertRaises(RuntimeError):
                lab.verify("drop", rows, "e", {**page, **changes}, cells)

    def test_no_game_commands_after_handoff(self):
        _, cells, rows, page = evidence("blocked")
        calls = []

        def call(tool, **opts):
            calls.append(tool)
            return {"agent.campaign_start": dict(active=True), "agent.campaign_cancel": dict(active=False),
                    "agent.wait": page}[tool]

        with patch.object(lab, "setup"), patch.object(lab, "sample", side_effect=rows), \
             patch.object(lab, "observe", return_value=cells), patch.object(lab.mq, "call", side_effect=call), \
             patch.object(lab.mq, "ctl", return_value=dict(last=7, events=[])) as ctl, \
             patch.object(lab.field, "cmd", side_effect=AssertionError("post-handoff command")), \
             patch.object(lab.time, "sleep"):
            lab.trial(None, "e", lambda: False, "blocked")
        self.assertEqual(calls, ["agent.campaign_start", "agent.campaign_cancel", "agent.wait"])
        self.assertTrue(all(c.args[0] in ("input-log", "events") for c in ctl.call_args_list))


if __name__ == "__main__":
    unittest.main()
