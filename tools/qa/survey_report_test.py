"""Read-only campaign log analyses using synthetic observations only."""
import json
from pathlib import Path
import tempfile
import unittest

import survey_report as lab


def route(xs, **defaults):
    return [dict(dict(event="campaign", seconds=n*5, position=[x,64,0], instance="lab",
                      phase="exploring", dimension="minecraft:overworld", respawns=0,
                      lastNext=dict(kind="scout", lookFor=["minecraft:oak_log"]),
                      inventory={}, steps=0), **defaults) for n,x in enumerate(xs)]


def run_log(rows, tail=""):
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp)/"log.jsonl"
        original = "".join(json.dumps(r)+"\n" for r in rows)+tail
        path.write_text(original)
        result = lab.report(path)
        assert original == path.read_text()
        return result


class Survey(unittest.TestCase):
    def test_out_and_back_after_departing_records_negative_cells(self):
        rows = route([-1,-17,-33,-49,-65,-49,-33,-17,-1])
        r, = run_log(rows)["surveys"]
        self.assertEqual(r["cells"],5)
        self.assertEqual(r["sampledXZ"],128)
        self.assertEqual(r["displacementXZ"],0)
        self.assertEqual(r["farthestFromStartXZ"],64)
        self.assertEqual(r["revisitedCells"],2)
        self.assertEqual(r["longestReturn"],dict(start=0,end=40,corner=(-16,64,0),sampledXZ=128))
        self.assertEqual(r["chordsBetweenRevisitedCellsXZ"],16)
        self.assertEqual(r["stationary"],[])

    def test_jitter_never_counts_as_departure_and_terrain_is_observed(self):
        rows = route([0,-1,0,-1,0], strategy="no_dry_survey_route")
        rows[1]["inWater"] = False
        rows[3]["inWater"] = True
        r, = run_log(rows)["surveys"]
        self.assertEqual(r["revisitedCells"],0)
        self.assertEqual(r["terrain"]["inWater"],dict(positive=1,observed=2))
        self.assertNotIn("onGround",r["terrain"])
        self.assertEqual(r["stationary"][0]["reportedStrategies"],{"no_dry_survey_route":5})
        for key,value in (("steps",1),("inventory",{"stone":1}),("inventory",None)):
            altered = [r.copy() for r in rows]
            altered[2][key]=value
            self.assertFalse(run_log(altered)["surveys"][0]["stationary"])

    def test_vertical_travel_is_not_stalling_or_surface_revisit(self):
        rows = route([0]*6)
        for i,r in enumerate(rows):
            r["position"][1] -= i*4
        report, = run_log(rows)["surveys"]
        self.assertIsNone(report["displacementRatio"])
        self.assertEqual(report["terrain"]["descent"],20)
        self.assertFalse(report["stationary"])
        rows = route([0,16,32,48,32,16,0])
        for r in rows[4:]:
            r["position"][1] -= 16
        self.assertEqual(run_log(rows)["surveys"][0]["revisitedCells"],0)

    def test_death_dimension_and_gaps_never_join_paths(self):
        for mode in ("respawns","death","dimension","instance","gap","jump"):
            rows = route([0,10,20,30])
            if mode=="death":
                rows.insert(2,dict(event="death"))
            for row in rows[-2:]:
                if mode=="gap":
                    row["seconds"] += 20
                elif mode=="jump":
                    row["position"][2] += 500
                elif mode!="death":
                    row[mode]=1 if mode=="respawns" else "other"
            result = run_log(rows)
            self.assertEqual([s["sampledXZ"] for s in result["segments"]],[10,10],mode)
            self.assertEqual(len(result["surveys"]),2)

    def test_stale_hint_cannot_attribute_combat_or_a_different_goal(self):
        rows = route(range(8))
        rows[2]["phase"]="evading_mobs"
        rows[3].update(phase="smelting",next=dict(kind="smelt"))
        rows[4]["phase"]="replanning"
        rows[5].update(phase="mission",next=dict(kind="scout",lookFor=["oak_log"]))
        rows[-1].update(inventory={"minecraft:oak_log":2}, steps=1)
        a,b=run_log(rows)["surveys"]
        self.assertEqual((a["samples"],b["samples"]),(2,3))
        self.assertEqual(b["progress"]["exactIdStock"],dict(start=0,maximum=2,end=2))
        self.assertEqual(b["progress"]["steps"],[0,1])

    def test_incomplete_and_invalid_logs_do_not_create_receipts(self):
        self.assertTrue(run_log(route([0,1]),'{"partial":')["partialLastLine"])
        for rows in ([],route([1,2],seconds=1),route([1,float("nan")]),
                     route([1,2])+[dict(event="launch")],route([0],position=[True,0,0])):
            with self.assertRaises(ValueError):
                run_log(rows)
        with self.assertRaises(ValueError):
            run_log(route([1,2]),'invalid\n')


if __name__=="__main__":
    unittest.main()
