"""Synthetic offline native telemetry. No agent imports or game controls."""
from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import tempfile
import unittest

import lava_report as lab


def campaign(seconds,x=0,items=None,mode="casting"):
    return dict(event="campaign", seconds=seconds, position=[x,70,0],
                inventory=items or {}, phase="exploring",
                strategy={"casting":"surface_forage","conventional":"survey_bank",
                          "water":"approach_bank","deep":"deep_lake_probe"}[mode],
                lastNext={"lookFor":{"casting":["lava"],"water":["water"],
                                     "conventional":["lava","obsidian"],"deep":["lava"]}[mode]})


def survey(t,reason,totals,x=0,**updates):
    scanned = reason not in lab.SKIPS
    trace = dict(sequence=sum(totals.values()),tick=t*20,outcome=reason,totals=totals,
                 origin=[x,64,0],scanned=scanned)
    if scanned:
        trace.update(mode="cast",seeds=0,visibleSeeds=0,nearestVisible=None,
                     largestOpenPool=0,horizonBudgetStop=False,readDenied=False,
                     candidateLimit=False,reads=3500,unknown=0)
    trace.update(updates)
    return dict(event="lava_survey",seconds=t,trace=trace)


START = dict(event="spawn",seconds=0)


class Report(unittest.TestCase):
    def test_legacy_regions_intervals_and_optional_native(self):
        rows = [START,campaign(2,-1),campaign(7,-1,{"minecraft:bucket":1}),
                campaign(10,64,mode="conventional"),campaign(15,64,mode="water"),
                campaign(325,-1,{"minecraft:water_bucket":1},mode="deep"),
                campaign(329,-1,{"minecraft:obsidian":10},mode="water")]
        result = lab.analyze(rows)
        self.assertIsNone(result["native"])
        self.assertEqual(result["searchSeconds"],dict(casting=8,conventional=5,deepProbe=4))
        self.assertEqual(result["excludedCampaignGapSeconds"],310)
        self.assertEqual(result["sameBlockSearchSeconds"],14)
        self.assertEqual(result["revisitedRegionSearchSeconds"],4)
        self.assertEqual(result["travelRegions"],dict(distinct=2,surface=2,entries=3,
                                                       revisits=1,returnsAfter300s=1))
        self.assertEqual(result["milestones"][-2]["sincePrevious"],4)
        self.assertEqual(result["milestones"][-1]["firstObserved"],"ten_obsidian")

    def test_missed_poll_recovered_from_counters_without_inventing_geometry(self):
        a = survey(4,"no_sampled_source",dict(no_sampled_source=1),horizonBudgetStop=True)
        b = survey(6,"throttled",dict(no_sampled_source=1,no_bank=1,throttled=1))
        c = survey(8,"no_dry_route",dict(no_sampled_source=1,no_bank=1,throttled=1,no_dry_route=1),
                   128, seeds=4,visibleSeeds=2,nearestVisible=18.7351,largestOpenPool=19)
        result = lab.analyze([START,campaign(1),a,a,b,c])["native"]
        self.assertEqual((result["decisions"],result["receipts"],result["withoutDetails"]),(4,3,1))
        self.assertEqual(result["sampled"]["regions"]["distinct"],2)
        self.assertEqual(result["sampled"]["scans"],2)
        self.assertEqual(result["sampled"]["nearestVisibleBlocks"],18.74)
        self.assertEqual(result["sampled"]["limits"]["horizonBudgetStop"],1)
        self.assertEqual(result["skipped"],dict(throttled=1))
        self.assertEqual(result["rejected"],dict(no_sampled_source=1,no_bank=1,no_dry_route=1))

    def test_native_resets_and_all_approved_outcomes(self):
        rows=[START,campaign(1)]
        for t,k in enumerate(sorted(lab.CAUSES|lab.ACCEPTED|lab.SKIPS),2):
            rows.append(survey(t,k,{k:1}))
        result=lab.analyze(rows)["native"]
        self.assertEqual(result["resets"],len(rows)-3)
        self.assertEqual(set(result["accepted"]),lab.ACCEPTED)
        self.assertEqual(set(result["rejected"]),lab.CAUSES)
        self.assertEqual(set(result["skipped"]),lab.SKIPS)

    def test_invalid_and_mixed_inputs_fail_closed(self):
        for bad in [START,campaign(-1),survey(2,"no_bank",dict(no_bank=1),sequence=2),
                    survey(2,"no_bank",dict(no_bank=1),visibleSeeds=1),
                    survey(2,"unknown",dict(unknown=1)),
                    survey(2,"no_bank",dict(no_bank=1),readDenied=None)]:
            with self.subTest(bad=bad),self.assertRaises(ValueError):
                lab.analyze([START,campaign(1),bad])

    def test_cli_suppresses_sensitive_values_and_errors(self):
        with tempfile.TemporaryDirectory() as tmp:
            path=Path(tmp)/"sensitive-world-name.jsonl"
            rows=[dict(event="creating",world=path.stem,seed=92929292),
                  dict(event="resume_start",seconds=20),campaign(23,9283754),
                  survey(25,"no_bank",dict(no_bank=1),-2830234)]
            path.write_text("".join(json.dumps(r)+"\n" for r in rows))
            output=io.StringIO()
            with redirect_stdout(output):
                self.assertEqual(lab.main([path,path.with_suffix(".gone")]),1)
            data=output.getvalue()
            for field in (path.stem,"92929292","9283754","2830234","origin","position"):
                self.assertNotIn(field,data)
            ok,bad=map(json.loads,data.splitlines())
            self.assertTrue(ok["resumed"])
            self.assertEqual(ok["observedThrough"],5)
            self.assertIn("error",bad)


if __name__=="__main__":
    unittest.main()
