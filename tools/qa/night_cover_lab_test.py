"""Offline evidence checks, no game controls."""
import ast
import inspect
import unittest
from unittest.mock import patch

import night_cover_lab as qa


def evidence():
    page = dict(epoch="e", cursor=101, truncated=False, events=[dict(id=101,type="campaign_started")])
    start = dict(tick=0, pos=qa.START, ground=True, food=16, hp=10.2, cursor=100,
                 column=qa.INITIAL, cobble=48, day=None, phase=None)
    rows = [start]

    def add(t, phase, depth, col, ground=True):
        day = (22420+t)%24000
        rows.append(dict(start, tick=t, phase="cover_"+phase, day=day, cursor=101, sleep=12000<=day<23460,
                         pos=[qa.X+.5,qa.Y-depth,qa.Z+.5], column=col, ground=ground,
                         cobble=47 if phase=="waiting" else 48))

    add(10,"digging",0,qa.INITIAL)
    add(32,"digging",1,["air","dirt","dirt"])
    add(56,"digging",2,["air","air","dirt"])
    add(80,"sealing",3,["air"]*3)
    for t in range(90,1781,10):
        add(t,"waiting",3,qa.SEALED)
    add(1785,"opening",3,qa.SEALED)
    add(1805,"climbing",3,["air"]*3)
    add(1820,"climbing",1.75,["air","air","dirt"],False)
    add(1840,"climbing",1,["air","dirt","dirt"])
    add(1850,"returned",0,["cobblestone","dirt","dirt"])
    return rows, "e", page


class NightCover(unittest.TestCase):
    def test_real_wait_needs_roof_dawn_and_return(self):
        proof = qa.verify(*evidence())
        self.assertEqual(proof["sealedTicks"],1690)
        self.assertEqual(proof["arrivalDay"],270)

    def test_no_interrupted_or_unsafe_successes(self):
        for i, fault in [(0,dict(food=20)),(0,dict(column=qa.SEALED)),(5,dict(ground=False)),
                         (9,dict(cobble=48)),(10,dict(day=100)),(15,dict(hp=8)),
                         (42,dict(column=["air"]*3)),(60,dict(phase="evading")),
                         (90,dict(pos=qa.START)),(-5,dict(sleep=True)),(-3,dict(phase="jump")),
                         (-1,dict(column=["air"]*3)),(-1,dict(ground=False)),(-1,dict(phase="aborted"))]:
            rows, epoch, page = evidence()
            rows[i].update(fault)
            with self.subTest(i=i, fault=fault), self.assertRaises(RuntimeError):
                qa.verify(rows,epoch,page)

    def test_missing_or_alternate_history_fails(self):
        for fault in ("gap","skip","truncated","world","nav","restart"):
            rows, epoch, page = evidence()
            if fault == "gap":
                del rows[10:21]
            elif fault == "skip":
                del rows[6:-6]
            elif fault == "truncated":
                page["truncated"] = True
            elif fault == "world":
                page["epoch"]="other"
            else:
                action = "navigation_started" if fault=="nav" else "campaign_started"
                page["cursor"] += 1
                page["events"].append(dict(id=102,type=action))
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                qa.verify(rows,epoch,page)

    def test_every_wall_and_floor_cell_stays_intact(self):
        blocks = [[qa.X+x,qa.Y-d,qa.Z+z,"stone" if d==4 else qa.INITIAL[d-1]]
                  for x in (-1,0,1) for z in (-1,0,1) for d in range(1,5)]
        with patch.object(qa.mq,"ctl",return_value={"blocks":blocks}):
            self.assertEqual(qa.column(),qa.INITIAL)
            for block in blocks:
                x,y,z,state=block
                if (x,z)==(qa.X,qa.Z) and y>qa.Y-4:
                    continue
                block[3]="lava"
                with self.assertRaises(RuntimeError):
                    qa.column()
                block[3]=state

    def test_no_commands_or_manual_navigation_after_handoff(self):
        for fn in (qa.trial,qa.sample,qa.column):
            calls = [n for n in ast.walk(ast.parse(inspect.getsource(fn))) if isinstance(n,ast.Call)]
            self.assertFalse(any(ast.unparse(n.func).startswith("field.") for n in calls))
            self.assertTrue(all(n.args[0].value in {"agent.campaign_start","agent.campaign_cancel",
                                "agent.campaign_status","agent.wait","game.get_state"}
                                for n in calls if ast.unparse(n.func)=="mq.call"))


if __name__=="__main__":
    unittest.main()
