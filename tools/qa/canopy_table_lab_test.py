"""Offline evidence checks for the S20 crafting handoff."""
import unittest
from unittest.mock import patch

import canopy_table_lab as lab
from canopy_table_lab import X, Y, Z


def proof(case="rooted"):
    cells = {p: "oak_leaves[distance=7,persistent=false,waterlogged=false]" for p in lab.CROWN}
    cells.update({p: "stone" for p in lab.STONE})
    cells[X, Y-1, Z] = "dirt"
    cells[X, Y, Z] = "oak_log[axis=y]"
    failure = dict(id="job-1", result=dict(failure="no_station_placement", cleanupComplete=True,
                                           current=dict(item=lab.PICK)))
    events = [dict(id=1, type="campaign_started"), dict(id=2, type="job_started", data=dict(id="job-1", tool="crafting.craft")),
              dict(id=3, type="job_failed", data=failure)]
    rows = [dict(pos=lab.START, tick=i*20, cursor=3 if i else 0, ground=True, wet=False, hp=20,
                 items=lab.KIT, strategy=None, move=None) for i in range(6)]
    if case == "rooted":
        rows[1].update(strategy="leave_canopy", move="downward", phase="job_failed",
                       job="job-1", dest=list(lab.SUPPORT))
        rows[2].update(pos=[X, Y+2, Z])
        rows[3].update(pos=[X, Y+1, Z])
        rows[4].update(pos=[X+1, Y, Z])
        rows[5].update(pos=[X+3, Y, Z], cursor=4, items=dict(wooden_pickaxe=1, cobblestone=1))
        p = X+4, Y, Z
        del cells[p]
        events.append(dict(id=4, type="block_mined", data=dict(pos=list(p))))
    else:
        cells[X, Y+1, Z] = "oak_log[axis=y]"
        cells[lab.SUPPORT] = "oak_planks"
        events.append(dict(id=4, type="job_failed", data=dict(failure, id="job-2")))
        rows[-1].update(cursor=4)
    return case, rows, "epoch", dict(cursor=4, events=events, epoch="epoch", truncated=False), cells


class Replay(unittest.TestCase):
    def test_both(self):
        self.assertEqual(lab.verify(*proof())["mineEvent"], 4)
        self.assertEqual(lab.verify(*proof("planks"))["refusals"], 2)

    def test_no_substitution(self):
        for key, value in (("dest", [X, Y, Z]), ("phase", "done"), ("job", "job-2"),
                           ("move", "fall"), ("cursor", 1)):
            args = proof()
            args[1][1][key] = value
            with self.assertRaises(RuntimeError):
                lab.verify(*args)

    def test_independent_receipts(self):
        for missing in ("stone", "failed", "support", "crown", "items", "ground", "epoch", "cursor"):
            _, rows, _, page, cells = args = proof()
            if missing == "stone":
                cells[X+4, Y, Z] = "stone"
            if missing == "failed":
                page["events"][2]["data"]["result"]["failure"] = "out_of_range"
            if missing == "support":
                cells[lab.SUPPORT] = "oak_log[axis=y]"
            if missing == "crown":
                del cells[next(iter(lab.CROWN))]
            if missing == "items":
                rows[-1]["items"].clear()
            if missing == "ground":
                rows[-1]["ground"] = False
            if missing == "epoch":
                page["epoch"] = "other"
            if missing == "cursor":
                page["events"][1]["id"] = 5
            with self.assertRaises(RuntimeError, msg=missing):
                lab.verify(*args)

    def test_refusal_requires_unchanged_support_and_observed_interval(self):
        for change in ("cut", "brief", "attempt", "hurt"):
            _, rows, _, _, cells = args = proof("planks")
            if change == "cut":
                del cells[lab.SUPPORT]
            if change == "brief":
                rows.pop()
            if change == "attempt":
                rows[2]["move"] = "downward"
            if change == "hurt":
                rows[1]["hp"] = 19
            with self.assertRaises(RuntimeError, msg=change):
                lab.verify(*args)

    def test_no_commands_after_start(self):
        _, rows, epoch, page, cells = proof()
        for row in rows:
            row["screen"] = "playing"
        def call(tool, **args):
            return {"agent.campaign_start": dict(active=True), "agent.campaign_cancel": dict(active=False),
                    "agent.wait": page}[tool]
        with patch.object(lab, "setup"), patch.object(lab, "sample", side_effect=rows), \
                patch.object(lab, "terrain", return_value=cells), patch.object(lab.time, "sleep"), \
                patch.object(lab.mq, "call", side_effect=call), patch.object(lab.mq, "ctl",
                side_effect=lambda k, *args: {"events": [], "last": 0} if k in ("events", "input-log")
                else self.fail(k)):
            self.assertEqual(lab.trial(None, epoch, lambda: False, "rooted")["cobblestone"], 1)


if __name__ == "__main__":
    unittest.main()
