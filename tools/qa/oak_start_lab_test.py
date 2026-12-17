"""Offline evidence tests for the S23 spawn and tall grass replay."""
import unittest
from unittest.mock import patch
from itertools import product

import oak_start_lab as lab


def trace(contact):
    rows = []
    for i in range(11):
        # Synthetic smooth approach with enough elapsed ticks for each move.
        pos = tuple(a+(b-a)*i/10 for a,b in zip(lab.start(contact),lab.start(True)))
        rows.append(dict(tick=i*20, pos=pos, items={}, day=1481, hp=20, food=20, wet=False, sleep=None))
    rows[-1]["items"] = {"oak_planks":4}
    pos = lab.at(4,0,0)
    gain = dict(item="minecraft:oak_planks", requestedGain=4, verifiedGain=4)
    events = [dict(type="campaign_started", id=1),
              dict(type="mission_ended", id=2, data=dict(phase="prepare_rest")),
              dict(type="mission_step_started", id=3, data=dict(tool="baritone.mine",observedAt=pos)),
              dict(type="block_mined", id=4, data=dict(pos=pos)),
              dict(type="crafting_completed", id=5, data=dict(completed=[gain], cleanupComplete=True))]
    return rows, events


class OakStart(unittest.TestCase):
    def test_approach_excludes_external_crowns_without_changing_logged_crop(self):
        barrier=set()
        for a,b,state in lab.approach_screen():
            points=set(product(*(range(x,y+1) for x,y in zip(a,b))))
            self.assertTrue(0<len(points)<=32768)
            self.assertTrue(all(y>5 or abs(x)>10 or abs(z)>10 for x,y,z in points))
            if state=="stone":
                barrier.update(points)
        for y in range(34):
            for x in range(-48,19):
                for z in (-40,18):
                    self.assertIn((x,y,z),barrier)
            for z in range(-40,19):
                for x in (-48,18):
                    self.assertIn((x,y,z),barrier)
        with patch.object(lab.field,"cmd"), patch.object(lab.field,"ticks"), patch.object(lab.mq,"ctl",return_value={"blocks":[]}):
            with self.assertRaisesRegex(RuntimeError,"Incomplete visual barrier"):
                lab.isolate_approach()

    def test_competing_acquisition_is_not_crop_evidence(self):
        rows,events=trace(False)
        events.insert(1,dict(type="block_mined",id=2,data=dict(pos=lab.at(-34,0,-41))))
        with self.assertRaisesRegex(RuntimeError,"Off-fixture acquisition"):
            lab.verify(rows,events,False)

    def test_both_conditions(self):
        for contact in (False,True):
            rows,events = trace(contact)
            self.assertEqual(lab.verify(rows,events,contact)["restHandoffs"],[2])
            events.pop(1)
            self.assertEqual(lab.verify(rows,events,contact)["plankReceipt"],5)

    def test_preserved_collision_and_branch_axes(self):
        cells = lab.fixture()
        self.assertEqual(cells[lab.at(0,0,0)], "tall_grass[half=lower]")
        self.assertEqual(cells[lab.at(0,1,0)], "tall_grass[half=upper]")
        self.assertEqual([list(cells.values()).count(f"oak_log[axis={i}]") for i in "xyz"],[3,6,4])
        rebuilt = {}
        for a,b,state in lab.boxes(cells):
            for p in product(*(range(x,y+1) for x,y in zip(a,b))):
                self.assertNotIn(p, rebuilt)
                rebuilt[p] = state
        self.assertEqual(rebuilt, cells)

    def test_no_repeated_rest_or_duplicate_attempts(self):
        for idx in (1,2):
            rows,events = trace(True)
            events[2:2] = [events[idx]]*3
            with self.assertRaises(RuntimeError):
                lab.verify(rows,events,True)

    def test_empty_start_safety_and_observed_gain(self):
        for change in (dict(hp=18),dict(items={"oak_log":1}),dict(wet=True),dict(day=13000)):
            rows,events = trace(False)
            rows[0].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify(rows,events,False)
        for mode in range(3):
            rows,events = trace(True)
            if mode == 0:
                events[3]["data"]["pos"]=lab.at(0,0,0)
            if mode == 1:
                events[-1]["data"]["completed"][0]["verifiedGain"]=0
            if mode == 2:
                rows[-1]["items"]={}
            with self.assertRaises(RuntimeError):
                lab.verify(rows,events,True)


if __name__ == "__main__":
    unittest.main()
