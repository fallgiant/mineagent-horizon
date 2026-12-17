"""Offline checks only. No worlds, control sockets or builds."""
import unittest
from unittest.mock import patch

import gravel_egress_lab as g


def samples():
    path = [[g.X+.5,y,g.Z+.5] for y in range(39,64)]
    path.extend([[g.X+.5-i,63,g.Z+.5] for i in range(1,6)])
    return [dict(pos=p, hp=20, tick=20*i, ground=True, air=300, wet=False,
                 legs=int(i>=25), stalls=0, seeking=i>0) for i,p in enumerate(path)]


class Replay(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cells = g.fixture()

    def test_complete_translated_crop(self):
        c = self.cells
        self.assertEqual([c.get((g.X,y,g.Z)) for y in range(37,44)],
                         ["stone","gravel",None,None,None,None,"stone"])
        self.assertEqual(c[g.X-5,37,g.Z-6],g.LICHEN)
        self.assertEqual(list(c.values()).count("water"),82)
        self.assertEqual(list(c.values()).count("gravel"),146)
        self.assertEqual(list(c.values()).count("grass_block"),289)
        self.assertEqual(c[g.X,62,g.Z],"grass_block")

    def test_commands_restore_material_support_and_water(self):
        world = {(x,y,z):"stone" for x in range(g.X-8,g.X+9)
                 for z in range(g.Z-8,g.Z+9) for y in range(30,62)}
        touched = set()
        for a,b,n in g.layout(self.cells):
            for y in range(a[1],b[1]+1):
                for x in range(a[0],b[0]+1):
                    for z in range(a[2],b[2]+1):
                        p = (x,y,z)
                        self.assertNotIn(p,touched)
                        touched.add(p)
                        if n=="air":
                            del world[p]
                        else:
                            if n in ("gravel","short_grass","bush","dandelion"):
                                self.assertIn((x,y-1,z),world)
                            if n==g.LICHEN:
                                self.assertIn((x,y+1,z),world)
                            world[p]=n
        self.assertEqual(world,self.cells)

    def test_must_return_dry_with_remaining_scout_budget(self):
        self.assertEqual(g.verify(samples(),self.cells,self.cells)["exitTicks"],480)
        for i,change in [(2,dict(hp=19)), (1,dict(air=299)), (4,dict(wet=True)),
                         (5,dict(stalls=8)), (15,dict(legs=48)), (7,dict(tick=33)),
                         (-1,dict(seeking=False)), (-1,dict(ground=False))]:
            rows = samples()
            rows[i].update(change)
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                g.verify(rows,self.cells,self.cells)
        for rows in (samples()[:24], samples()[:27], samples()[:3]+samples()[22:]):
            with self.assertRaises(RuntimeError):
                g.verify(rows,self.cells,self.cells)
        for p in ((g.X,39,g.Z),(g.X-5,37,g.Z-6)):
            with self.assertRaisesRegex(RuntimeError,"aquifer"):
                g.verify(samples(),self.cells,{**self.cells,p:"water"})

    def test_hands_off_until_surface_and_cancel(self):
        control = []
        def call(name,**kw):
            if name=="agent.campaign_start":
                self.assertEqual(kw,g.GOAL)
                self.assertFalse(control)
            else:
                self.assertEqual(name,"agent.campaign_cancel")
                self.assertEqual(control,["agent.campaign_start"])
            control.append(name)
            return dict(active=len(control)==1)
        def receipt(*args):
            self.assertEqual(control,["agent.campaign_start","agent.campaign_cancel"])
        with patch.object(g,"setup",return_value=self.cells), patch.object(g,"audit") as audit, \
             patch.object(g,"sample",side_effect=samples()), patch.object(g.time,"sleep"), \
             patch.object(g.mq,"ctl",return_value={"last":23}), patch.object(g.mq,"call",side_effect=call), \
             patch.object(g,"observe",return_value=self.cells), patch.object(g.field_lab,"session"), \
             patch.object(g,"require_test",side_effect=receipt), patch.object(g.field,"server_items",side_effect=receipt):
            result = g.trial(None,"session",lambda:False)
            self.assertGreaterEqual(audit.call_count,4)
            self.assertEqual(result["lakeLegs"],1)


if __name__=="__main__":
    unittest.main()
