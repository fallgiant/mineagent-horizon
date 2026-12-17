"""Offline geometry and evidence checks for the S22 replay."""
from itertools import product
import unittest

import swamp_tree_lab as lab


def trace():
    frames = [dict(tick=i+10, position=lab.at(x, y, .5), health=20, effects=False, on_ground=ground)
              for i, (x,y,ground) in enumerate([
                  (.5,0,True),(1,0,True),(1.5,0,True),(2,0,True),(2.3,-.3,False),
                  (2.5,-.8,False),(2.5,-1.5,False),(2.5,-2.3,False),(2.5,-3,True)])]
    events = [dict(type="campaign_started", id=1),
              dict(type="block_mined", id=2, data=dict(pos=list(lab.at(0,-3,-1))))]
    for i, (item, n) in enumerate([("oak_planks",4), (lab.WOOD,1), (lab.STONE,1)], 3):
        gain = dict(item="minecraft:"+item, verifiedGain=n, requestedGain=n)
        events.append(dict(type="crafting_completed", id=i, data=dict(completed=[gain], cleanupComplete=True)))
    return frames, events


class Swamp(unittest.TestCase):
    def test_boxes_preserve_swamp_and_nonpersistent_canopy(self):
        cells = lab.fixture()
        made = {}
        for a,b,state in lab.boxes(cells):
            for p in product(*(range(x,y+1) for x,y in zip(a,b))):
                self.assertNotIn(p, made)
                made[p] = state
        self.assertEqual(cells, made)
        self.assertEqual(sum(v.startswith("oak_log") for v in made.values()), 9)
        self.assertEqual(sum(v.startswith("vine") for v in made.values()), 137)
        self.assertEqual(sum("persistent=false" in v for v in made.values()), 299)
        self.assertEqual(made[lab.at(0,-1,-1)], lab.LEGEND["K"])
        self.assertNotIn(lab.at(0,-2,-1), made)
        self.assertEqual(made[lab.at(1,-4,0)], lab.LEGEND["U"])
        self.assertEqual(made[lab.at(2,-4,0)], lab.LEGEND["C"])
        self.assertEqual([made[lab.at(2,i,0)] for i in (-1,0,1)],
                         [lab.LEGEND[c] for c in "GHI"])

    def test_both_targets(self):
        frames, events = trace()
        self.assertEqual(lab.verify(frames, events, True)["logReceipt"], 2)
        self.assertEqual(lab.verify(frames, events[:-1], False)["bankTicks"], 8)
        with self.assertRaises(RuntimeError):
            lab.verify(frames, events[:-1], True)

    def test_requires_landing_and_no_damage(self):
        for change in [dict(on_ground=False),dict(health=19),dict(tick=100),
                       dict(effects=True),dict(position=lab.at(2.5,-3.1,.5))]:
            frames, events = trace()
            frames[-1].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify(frames, events, False)

    def test_unrelated_log_or_incomplete_crafts(self):
        for mode in range(4):
            frames, events = trace()
            if mode == 0:
                events[1]["data"]["pos"] = lab.at(0,-2,-1)
            if mode == 1:
                events[3]["data"]["cleanupComplete"] = False
            if mode == 2:
                events[2]["data"]["completed"][0]["verifiedGain"] = 0
            if mode == 3:
                events[1]["id"] = 5
            with self.assertRaises(RuntimeError):
                lab.verify(frames, events, True)


if __name__ == "__main__":
    unittest.main()
