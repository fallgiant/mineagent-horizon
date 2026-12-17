import unittest
from unittest.mock import patch

import cast_interruption_lab as lab


def proof():
    x,y,z = lab.X-7, lab.Y, lab.Z-1
    frame = [(x,y+h,z+w) for w in range(4) for h in ((0,4) if w in (1,2) else (1,2,3))]
    gate = [(x,y+h,z+w) for w in (1,2) for h in (1,2,3)]
    rows = []
    for i, count in enumerate([0, 7, 7, 7, 8, 10, 10]):
        row = dict(tick=i*10, cursor=i, seconds=i/2, phase="speedcasting", pos=list(lab.ORIGIN),
                   dim=lab.stair.OVER, hp=20, obsidian=0, frame=frame[:count], donors=20-count,
                   portal=gate if i==5 else [], mobs=[], items=lab.KIT.copy(),
                   trace=dict(confirmed=count, suspended=i in (2,3), pending=False,
                              interruptions=int(i>=2), waterRecovered=True))
        if i in (1,2,3):
            row["items"].pop("bucket")
            row["items"]["lava_bucket"] = 1
        if i in (2,3):
            row["mobs"] = [dict(kind="minecraft:zombie", id=17, gap=5.)]
        if i in (1,3):
            row["intervention"] = dict(command=lab.summon(row["pos"]) if i==1 else lab.REMOVE,
                                       receipt="Summoned zombie" if i==1 else "Killed zombie",
                                       seq=i, tick=i*10+1)
        rows.append(row)
    rows[5]["pos"]=list(gate[0])
    rows[-1]["dim"] = lab.stair.NETHER
    changes = [dict(event="dimension", tick=55, **{"from":lab.stair.OVER, "to":lab.stair.NETHER})]
    events = [dict(id=i, type="sample") for i in range(1,7)]
    return dict(base=[x,y,z]), rows, changes, events


class Interrupted(unittest.TestCase):
    def test_same_frame(self):
        result = lab.verify(*proof())
        self.assertEqual(len(result["partial"]),7)
        self.assertEqual(len(result["frame"]),10)
        self.assertEqual(result["interruptionTicks"],20)

    def test_missing_evidence(self):
        for i, delta in [(0,dict(donors=0)), (1,dict(mobs=[1])), (1,dict(items=lab.KIT)),
                         (2,dict(mobs=[])), (2,dict(mobs=[dict(kind="minecraft:zombie", id=17,gap=7)])),
                         (3,dict(trace={})), (4,dict(frame=[])), (4,dict(trace={})),
                         (4,dict(items=dict(iron_pickaxe=1,obsidian=1))), (5,dict(portal=[])),
                         (5,dict(pos=list(lab.ORIGIN))), (5,dict(donors=11)), (6,dict(dim=lab.stair.OVER))]:
            with self.subTest(index=i, delta=delta), self.assertRaises(RuntimeError):
                p=proof()
                p[1][i].update(delta)
                if i==4 and "trace" in delta:
                    p[1][5]["trace"]={}
                lab.verify(*p)

    def test_no_hidden_restarts_or_relocations(self):
        for case in ("extra", "restart", "different", "gap", "mine", "command", "pending", "short"):
            with self.subTest(case=case), self.assertRaises(RuntimeError):
                p=proof()
                _, rows, changes, events=p
                if case=="extra":
                    changes.append(changes[0])
                if case=="restart":
                    rows[4]["trace"]["interruptions"]=0
                if case=="different":
                    for r in rows[5:]:
                        for key in ("frame","portal"):
                            r[key]=[(x+3,y,z) for x,y,z in r[key]]
                if case=="gap":
                    events.pop()
                if case=="mine":
                    events[2].update(type="mission_step_started",data=dict(tool="baritone.mine"))
                if case=="command":
                    rows[3]["intervention"]["command"]="give @s obsidian"
                if case=="pending":
                    rows[1]["trace"]["pending"]=True
                if case=="short":
                    rows[2]["tick"]=29
                lab.verify(*p)

    def test_bracketed_command(self):
        e=dict(seq=11,tick=100,origin="agent",kind="command",line="command <redacted>")
        for batch in ([e],[],[e,e],[dict(e,origin="user")],[dict(e,line="key w down")],[dict(e,seq=13)]):
            with self.subTest(batch=batch), patch.object(lab.stair,"audit"), patch.object(lab,"emit"), \
                    patch.object(lab,"server_line",return_value="Summoned zombie"), \
                    patch.object(lab.mq,"ctl",return_value=dict(events=batch,last=10+len(batch))):
                cursors={"input-log":10}
                row={"pos":list(lab.ORIGIN)}
                if batch==[e]:
                    lab.intervention(cursors,[],row,False)
                    self.assertEqual(cursors["input-log"],11)
                else:
                    with self.assertRaises(RuntimeError):
                        lab.intervention(cursors,[],row,False)


if __name__ == "__main__":
    unittest.main()
