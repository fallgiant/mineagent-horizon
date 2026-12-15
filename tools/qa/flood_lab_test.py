"""Synthetic flood telemetry and geometry. No game access."""
import unittest
from unittest.mock import Mock, patch

import flood_lab as lab


def trace(turns):
    def sample(i, p, phase, wet):
        x,y,z = lab.pos(p,turns)
        final = phase == "completed"
        return dict(seconds=.1+i/2, player=[x+.5,y,z+.5],phase=phase,wet=wet,
                    ground=not wet, health=20,air=290,active=not final,
                    complete=final, stage=2 if final else 0)
    return [sample(0,(0,0,0),"swimming_ashore",True),
            sample(1,(0,1,-1),"swimming_ashore",True),
            sample(2,lab.LIP,"replanning",False),
            sample(3,(-4,1,-1),"walking",False),
            sample(4,lab.END,"completed",False)]


class FloodTests(unittest.TestCase):
    def test_turns_remain_inside_disposable_arena(self):
        endpoints = set()
        for turns in range(4):
            self.assertEqual(lab.verify(trace(turns),turns)["dry"],1.1)
            cells = {}
            for text in lab.fixture(turns):
                action,*coords,block = text.split()
                start = list(map(int,coords[:3]))
                end = list(map(int,coords[3:])) if action == "fill" else start
                for p in (start,end):
                    self.assertLessEqual(abs(p[0]-lab.field.X),8)
                    self.assertLessEqual(abs(p[2]-lab.field.Z),8)
                    self.assertTrue(0 <= p[1]-lab.field.Y <= 8)
                for p in lab.PROFILE:
                    q = lab.pos(p,turns)
                    if all(min(a,b)<=c<=max(a,b) for a,b,c in zip(start,end,q)):
                        cells[p] = block
            for p,name in lab.PROFILE.items():
                expected = "water" if name == "water[level=0]" else "air" if "water" in name else name
                self.assertEqual(cells[p],expected)
            start,route = lab.stages(turns)
            self.assertTrue(start["freshWorld"])
            self.assertFalse(start["allowBreak"] or start["allowPlace"] or route["allowWater"])
            goal, = route["waypoints"]
            endpoints.add(tuple(goal.values()))
            self.assertEqual(tuple(goal.values()),lab.pos(lab.END,turns))
        self.assertEqual(len(endpoints),4)

    def test_no_pass_for_passive_drift_or_fake_completion(self):
        for i,patches in [(0,dict(wet=False)),(0,dict(phase="route")),(1,dict(air=0)),
                          (2,dict(ground=False)),(3,dict(health=19)),(3,dict(wet=True)),
                          (4,dict(active=True)),(4,dict(stage=1)),(4,dict(complete=False)),
                          (4,dict(player=trace(0)[2]["player"])),(4,dict(seconds=31))]:
            rows = trace(0)
            rows[i].update(patches)
            with self.subTest(i=i,patches=patches), self.assertRaises(RuntimeError):
                lab.verify(rows,0)
        with self.assertRaises(RuntimeError):
            lab.verify(trace(1),3)

    def test_settle_uses_only_reads_and_waits_for_tick_progress(self):
        def state(tick):
            return dict(ticks=tick, paused=False, gamemode="survival", screen="playing",
                        player=dict(position=trace(0)[-1]["player"], flying=False,
                                    on_ground=True, health=20))
        with patch.object(lab.field, "guard", side_effect=[state(10),state(17),state(22)]), \
             patch.object(lab.field, "ticks", side_effect=AssertionError("External input")), \
             patch.object(lab.time, "monotonic", side_effect=[0.,.1,.8,1.1]), \
             patch.object(lab.time, "sleep"):
            self.assertEqual(lab.settle(0)[1],12)
        with patch.object(lab.field, "guard", return_value=state(10)), \
             patch.object(lab.time, "monotonic", side_effect=[0.,8.1]), self.assertRaises(RuntimeError):
            lab.settle(0)

    def test_audit_blocks_user_input_teleports_and_death(self):
        t = lab.Flood(Mock(),None,None)
        t.control=Mock(return_value=dict(last=4,events=[dict(seq=4,origin="agent",
                                                           kind="command",line="wait 12")]))
        with self.assertRaisesRegex(RuntimeError, "External input"):
            t.audit({"input-log":3})
        for kind in ("teleport","death","user-input","world","dimension"):
            t.control=Mock(return_value=dict(last=4,events=[dict(seq=4,event=kind)]))
            with self.assertRaises(RuntimeError):
                t.audit({"events":3})

    def test_independent_server_verification_rejects_source_instead_of_flow(self):
        with patch.object(lab.field,"expect") as check:
            lab.verify_profile(2)
            check.assert_any_call(lab.BASE,"water[level=1]")
            check.assert_any_call(lab.pos((0,0,-1),2),"water[level=8]")
            check.assert_any_call(lab.pos(lab.LIP,2),"air")
            check.assert_any_call(lab.pos((0,2,0),2),"stone")


if __name__ == "__main__":
    unittest.main()
