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
        rows.append(dict(tick=i*20, pos=pos, screen="playing", phase="gathering", job=None, items={}, day=1481, hp=20, food=20, wet=False, sleep=None))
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
    def test_no_cancellation_during_an_open_followup_craft(self):
        rows, events = trace(True)
        for change in (dict(phase="crafting"), dict(job="job-8"), dict(screen="inventory")):
            row = dict(rows[-1], **change)
            self.assertFalse(lab.settled(row,events))
        events.append(dict(type="mission_step_started", id=6, data=dict(tool="crafting.craft")))
        self.assertFalse(lab.settled(rows[-1],events))
        with self.assertRaisesRegex(RuntimeError, "Open craft"):
            lab.verify(rows,events,True)

    def test_pick_consumes_three_boards_only_with_a_full_receipt_chain(self):
        rows, events = trace(False)
        for h in (1,2):
            p = lab.at(4,h,0)
            events.append(dict(type="mission_step_started", id=len(events)+1,
                               data=dict(tool="baritone.mine", observedAt=p)))
            events.append(dict(type="block_mined",id=len(events)+1,data=dict(pos=p)))
            events.append(dict(events[4],id=len(events)+1))
        for name,n in (("crafting_table",1), ("stick",4), ("wooden_pickaxe",1)):
            events.append(dict(type="mission_step_started",id=len(events)+1,
                               data=dict(tool="crafting.craft")))
            gain = dict(item="minecraft:"+name, requestedGain=n, verifiedGain=n)
            events.append(dict(type="crafting_completed",id=len(events)+1,
                               data=dict(completed=[gain],cleanupComplete=True)))
        rows[-1]["items"] = dict(oak_planks=3, crafting_table=1, stick=2, wooden_pickaxe=1)
        self.assertEqual(lab.verify(rows,events,False)["crafted"]["oak_planks"],12)
        for item in rows[-1]["items"]:
            rows[-1]["items"][item] -= 1
            with self.assertRaises(RuntimeError):
                lab.verify(rows,events,False)
            rows[-1]["items"][item] += 1
        events[-1]["data"]["cleanupComplete"] = False
        with self.assertRaises(RuntimeError):
            lab.verify(rows,events,False)

    def test_inventory_observed_with_epoch_and_local_guards(self):
        host = dict(screen="inventory", ticks=77, world=lab.field_lab.WORLD,
                    dimension=lab.field_lab.lab.credits.OVERWORLD, gamemode="survival",
                    player=dict(health=20))
        server = dict(dimension=host["dimension"],address="local",players=["CourseQA2"],name="CourseQA2")
        bridge = dict(player="CourseQA2",instance=lab.field_lab.NAME,inWorld=True,epoch="e")
        with patch.object(lab.field_lab.lab,"owns_control",return_value=True), \
             patch.object(lab.mq,"ctl",side_effect=lambda k,**kw: host if k=="state" else dict(server=server)), \
             patch.object(lab.mq,"call",return_value=bridge):
            self.assertEqual(lab.observe(None,"e",lambda:False),(77,"inventory"))
            with self.assertRaises(RuntimeError):
                lab.observe(None,"other",lambda:False)
            server["players"].append("Guest")
            with self.assertRaises(RuntimeError):
                lab.observe(None,"e",lambda:False)
            server["players"].pop()
            host["screen"]="pause"
            with self.assertRaises(RuntimeError):
                lab.observe(None,"e",lambda:False)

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
