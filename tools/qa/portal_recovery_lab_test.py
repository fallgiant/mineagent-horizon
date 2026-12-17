"""Offline tests for the complete-frame regression. No game controls."""
import unittest
from unittest.mock import patch

import portal_recovery_lab as d


def evidence(turn=0):
    start = dict(tick=10, cursor=2, hp=20, dim=d.stair.OVER, pos=list(d.ORIGIN),
                 screen="playing", obsidian=0, flint_and_steel=1)
    lit = dict(start, tick=20, cursor=3)
    last = dict(lit, tick=115, cursor=4, dim=d.stair.NETHER, pos=[-3, 53, 1])
    changes = [{"event":"dimension", "from":d.stair.OVER, "to":d.stair.NETHER, "tick":111}]
    cells, aperture = d.geometry(turn)
    cells.update({p:"nether_portal" for p in aperture})
    observed = dict(d.stair.gate(cells), tick=20, cursor=3)
    events = [dict(id=3,type="mission_started"), dict(id=4,type="mission_ended")]
    return [start, lit, last], observed, changes, events, turn


class Recovery(unittest.TestCase):
    def test_scaffold_and_uneven_roof_match_recorded_stall(self):
        cells, aperture = d.geometry(0)
        self.assertIn((-23,-39,5), aperture)
        self.assertEqual({p for p,v in cells.items() if v=="cobblestone"},
                         {(-24,-40,5),(-21,-40,5),(-23,-40,6),(-22,-40,6),(-21,-40,6),
                          (-23,-39,6),(-22,-39,6),(-23,-38,6)})
        self.assertEqual({p for p,v in cells.items() if v=="air"},
                         {(-23,-36,6),(-22,-36,6),(-23,-35,6)})
        self.assertTrue(set(d.KIT).isdisjoint({"diamond_pickaxe","diamond","obsidian","fire_charge"}))

    def test_all_four_axes(self):
        for turn in range(4):
            rows, lit, changes, events, _ = evidence(turn)
            result = d.verify(rows,lit,changes,events,turn)
            self.assertEqual((result["ignitionTicks"],result["entryTicks"]),(10,105))
            self.assertEqual(len(lit["frame"]), 10)
            self.assertEqual(len(lit["portal"]), 6)

    def test_damaged_or_replaced_gate_cannot_pass(self):
        for bad in ("missing","shifted","unseen","late","other"):
            rows, lit, changes, events, _ = evidence()
            if bad=="missing":
                lit["portal"].pop()
            elif bad=="shifted":
                lit["frame"] = [(x+1,y,z) for x,y,z in lit["frame"]]
            elif bad=="unseen":
                lit["cursor"] = 4
            elif bad=="late":
                changes[0]["tick"] = 20
            else:
                lit = evidence(1)[1]
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                d.verify(rows,lit,changes,events,0)

    def test_unproven_transit_or_resource_detours_fail(self):
        for bad in ("wrongPose","noEvent","duplicate","history","death","mine","craft","obsidian","noTool","screen"):
            rows,lit,changes,events,_ = evidence()
            if bad=="wrongPose":
                rows[0]["pos"] = [0,0,0]
            elif bad=="noEvent":
                changes.clear()
            elif bad=="duplicate":
                changes.extend(changes)
            elif bad=="history":
                events.pop()
            elif bad=="death":
                events[0]["type"] = "player_died"
            elif bad=="mine":
                events[0]["type"] = "block_mined"
            elif bad=="craft":
                events[0].update(type="mission_step_started", data={"tool":"crafting.craft"})
            elif bad=="obsidian":
                rows[0]["obsidian"] = 10
            elif bad=="noTool":
                rows[1]["flint_and_steel"] = 0
            else:
                rows[2]["screen"] = "loading"
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                d.verify(rows,lit,changes,events,0)

    def test_guard_before_launch(self):
        with patch.object(d.field,"INSTANCE","unrelated"), patch.object(d.lab,"launch") as launch:
            with self.assertRaises(RuntimeError):
                d.run("ignored",0)
            launch.assert_not_called()


if __name__ == "__main__":
    unittest.main()
