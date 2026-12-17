"""Run from tools/qa with python3 -B -m unittest fleet_progress_test."""
import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import fleet_progress as fp


def event(name, time, **extra):
    return dict(event=name, seconds=time, **extra)


def campaign(t, steps, attempts, **extra):
    return dict(event="campaign", seconds=t, steps=steps, attempts=attempts, **extra)


def encode(*rows):
    return b"".join((json.dumps(r)+"\n").encode() for r in rows)


START = [event("launch", 0), event("creating", 1, seed="92827736"),
         event("spawn", 5, playerFile="confidential.dat")]
END = [event("credits", 38, ok=True), event("shutdown", 39, exitCode=0)]


class Progress(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.lab = Path(root.name).resolve()
        self.path = self.lab/"private.jsonl"
        lab = patch.object(fp, "LAB", self.lab)
        lab.start()
        self.addCleanup(lab.stop)

    def read(self, *rows, tail=b""):
        self.path.write_bytes(encode(*rows)+tail)
        return list(fp.report([self.path]))

    def test_stream_keeps_world_clocks_separate_and_counts_same_step_retries(self):
        a, b = self.read(*START, campaign(6, 1, 1, inventory={"minecraft:oak_log":1}),
                         campaign(9, 2, 2, phase="retrying", strategy="no_dry_forage_route"),
                         campaign(29, 2, 7, phase="mission", planSnapshot={"stage":"food"}),
                         event("shutdown", 30, exitCode=0), event("failed", 30, reason="KeyboardInterrupt: SIGTERM"),
                         *START, campaign(7, 1, 1, inventory={"stone_pickaxe":1}))
        self.assertEqual((a["origin"], a["result"], a["failure"]), ("fresh", "failed", "terminated"))
        self.assertEqual((a["stage"], a["activeSeconds"], a["attempts"]), ("food",24,7))
        self.assertEqual((a["bottleneck"], a["longestSeconds"], a["retries"]), ("no_dry_forage_route",20,5))
        self.assertEqual(b["milestones"], {"stone":2})
        self.assertEqual(b["result"], "open")

    def test_milestones_use_simultaneous_stock_and_observed_dimensions(self):
        r, = self.read(*START, campaign(8, 2, 3, inventory={"bucket":2, "iron_ingot":1, "shield":1}),
                       campaign(9, 2, 5, inventory={"water_bucket":1,"bucket":1,"flint_and_steel":1}),
                       campaign(10, 3, 6, inventory={"obsidian":10}),
                       event("dimension",12,dimension="minecraft:the_nether"),
                       campaign(14, 4, 7, inventory={"blaze_rod":7,"ender_pearl":3}),
                       campaign(16, 5, 8, inventory={"ender_pearl":12}, planSnapshot={"stage":"stronghold"}),
                       event("dimension",20,dimension="minecraft:the_end"))
        self.assertEqual(r["milestones"], dict(buckets=3, iron=3, shield=3, water=4, ignition=4, castKit=4,
                         obsidian=5, frameStock=5, nether=7, rods=9, pearls=9, strongholdSearch=11, end=15))
        self.assertEqual(r["peak"],dict(rods=7,pearls=12,obsidian=10))

    def test_portal_preparation_does_not_imply_nether_entry(self):
        for resources, stage in [(["obsidian","lava"], "obsidian_search"), (["lava"], "lava_search"),
                                 (["water"], "water_search"), (["private"], "eyes")]:
            r, = self.read(*START, campaign(9, 1, 1, previousPlanSnapshot={"stage":"eyes"},
                                           lastNext=dict(kind="scout", lookFor=resources)))
            self.assertEqual(r["stage"], stage)
        r, = self.read(*START, campaign(11, 1, 1, phase="speedcasting", lastNext={"kind":"speedcast"}))
        self.assertEqual((r["stage"], r["phase"]), ("speedcast", "speedcasting"))
        self.assertEqual(r["milestones"], {"castAttempt":6})

    def test_death_and_new_step_reset_only_current_plateau(self):
        d, = self.read(*START, campaign(6,1,1,phase="retrying",strategy="no_dry_survey_route"),
                       campaign(46,1,14),event("death",47),campaign(53,1,17),
                       campaign(57,2,18),campaign(64,2,20,phase="exploring",strategy="approach_bank"))
        self.assertEqual((d["deaths"],d["longestSeconds"],d["retries"]), (1,40,13))
        self.assertEqual((d["currentAction"], d["plateauSeconds"],d["currentRetries"]), ("approach_bank",7,2))

    @staticmethod
    def shore(i, z, x=0):
        return campaign(6+3*i, 18, 90+i, dimension="minecraft:overworld",
                        position=[212345+x, 63, 623456+z], inventory={"minecraft:bucket": 2},
                        phase="exploring", strategy="change_bearing", planSnapshot={"stage":"armor"},
                        next={"kind":"scout", "lookFor":["iron_ore", "deepslate_iron_ore"]})

    def test_repeated_narrow_island_with_stationary_retries_and_angled_middle_steps(self):
        rows = [self.shore(i, z, int(z==3)) for i,z in enumerate(
            [0,6,6,6,4,3,0,0,2,3,6,6,4,3,0])]
        for i in [2, 3, 7, 11]:
            rows[i].update(phase="retrying", strategy="no_dry_survey_route")
        d, = self.read(*START, *rows)
        self.assertEqual(d["shortRoute"], dict(seconds=42, roundTrips=2, blocks=6,
                         retries=14, stage="armor", lastReturnSeconds=43))
        self.assertEqual((d["result"], d["plateauSeconds"]), ("open", 42))
        for flags in [[], ["--json"]]:
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.assertEqual(fp.main(flags+[str(self.path)]), 0)
            self.assertNotIn("212345", out.getvalue())
            self.assertNotIn("623456", out.getvalue())
            self.assertIn("shortRoute" if flags else "armor=42/2/6blocks@43s", out.getvalue())

    def test_no_loop_from_travel_standing_single_return_or_wide_detours(self):
        for seq in [range(20), [0]*8, [0,6,0,6], [0,1,0,1,0], [0,13,0,13,0]]:
            rows = [self.shore(i, z) for i,z in enumerate(seq)]
            d, = self.read(*START, *rows)
            self.assertNotIn("shortRoute", d)
        rows = [self.shore(i,z,x) for i,(z,x) in enumerate(
            [(0,0),(0,6),(6,6),(6,0),(0,0),(0,6),(6,6),(6,0),(0,0)])]
        self.assertNotIn("shortRoute", self.read(*START, *rows)[0])

    def test_real_progress_and_incomplete_evidence_break_the_loop(self):
        for change in [dict(inventory={"minecraft:iron_ingot":1}), dict(steps=19),
                       dict(phase="smelting"), dict(position=None), dict(attempts=0),
                       dict(dimension="minecraft:the_nether"), dict(planSnapshot={"stage":"food"}),
                       dict(next={"kind":"scout", "lookFor":["lava"]})]:
            rows = [self.shore(i,z) for i,z in enumerate([0,6,0,6,0])]
            rows[2].update(change)
            self.assertNotIn("shortRoute", self.read(*START, *rows)[0], change)
        rows = [self.shore(i,z) for i,z in enumerate([0,6,0,6,0])]
        for boundary in ["death", "dimension"]:
            d, = self.read(*START, *rows[:2], event(boundary,10), *rows[2:])
            self.assertNotIn("shortRoute", d)
        for row in rows[2:]:
            row["seconds"] += 20
        self.assertNotIn("shortRoute", self.read(*START, *rows)[0])

    def test_supplied_and_resumes_never_verify(self):
        with patch.object(fp, "verified") as verify:
            test, = self.read(dict(event="start", supplied=True), dict(event="verdict", supplied=True,passed=True))
            resume, = self.read(event("resume_launch",0),event("resume_start",1),
                                event("resumed_credits",3),event("shutdown",4,exitCode=0))
            verify.assert_not_called()
        self.assertEqual((test["origin"],test["result"]),("supplied","supplied-pass"))
        self.assertEqual((resume["origin"],resume["result"]),("resume","unverified-credits"))

    def test_credits_marker_and_summary_alone_cannot_verify(self):
        r, = self.read(*START,*END,dict(verifiedConsecutiveCredits=3,seeds=["92827736"]))
        self.assertEqual(r["result"],"unverified-credits")
        with patch.object(fp,"verified",return_value=True) as verify:
            failed, = self.read(*START,*END,event("failed",40))
            invalid, = self.read(*START,*END,tail=b'{"event":')
            self.assertEqual(failed["result"],"failed")
            self.assertEqual(invalid["result"],"unverified-credits")
            verify.assert_not_called()

    def test_verified_win_requires_exact_managed_audit(self):
        import credits_streak as streak
        home = self.lab/next(iter(streak.credits.ISOLATED))/"run-abcdefgh"
        home.mkdir(parents=True)
        start = [dict(START[0],directory=str(home)),*START[1:]]
        (home/"config.json").write_text(json.dumps(dict(inherited=None, series="streak-local", ordinal=1,
            instance=home.parent.name, seconds=14400, version="testing", agent_display=True, fast_start=True,
            seed=None, recovery=True, resume=None)))
        (home/"audit.jsonl").write_bytes(encode(*start,*END))
        with patch.object(streak,"verify",return_value="92827736") as check:
            success, = self.read(*start,*END)
            altered, = self.read(*start,campaign(15,3,4),*END)
            check.assert_called_once()
            self.assertEqual(success["result"],"verified-win")
            self.assertEqual(altered["result"],"unverified-credits")
        self.assertEqual(self.read(*start,*END)[0]["result"],"unverified-credits")

    def test_multiple_manifests_partial_tail_and_privacy(self):
        manifests=[]
        for i in (1,9):
            folder=self.lab/f"overnight-secret{i}"
            folder.mkdir()
            child=folder/"series-1.jsonl"
            child.write_bytes(encode(dict(event="series",evidence="hidden"),*START,
                campaign(23,3,4,phase="confidential",strategy="confidential",planSnapshot=dict(stage="confidential")))+b'{"event"')
            manifest=self.lab/f"overnight-{i}.jsonl"
            manifest.write_bytes(encode(dict(series=1,transcript=str(child))))
            manifests.append(str(manifest))
        for flags in [[],["--json"]]:
            stream=io.StringIO()
            with contextlib.redirect_stdout(stream):
                self.assertEqual(fp.main(flags+manifests),0)
            text=stream.getvalue()
            for key in (str(self.lab),"hidden","secret","confidential","92827736"):
                self.assertNotIn(key,text)
            self.assertIn("O9.1/1",text)
            if flags:
                self.assertTrue(json.loads(text)[0]["partialTail"])

    def test_invalid_missing_and_symlinked_transcripts_fail_closed(self):
        self.assertEqual(self.read()[0]["result"],"empty")
        for bad in [b'not-json\n',b'{"event":"launch","event":"spawn"}\n',b'[]\n']:
            self.assertEqual(self.read(tail=bad)[0]["result"],"invalid")
        folder=self.lab/"overnight-x"
        folder.mkdir()
        link=folder/"series-1.jsonl"
        link.symlink_to(self.path)
        for path in (link,folder/"missing",self.lab/"series-1.jsonl"):
            self.assertEqual(self.read(dict(series=1,transcript=str(path)))[0]["result"],"invalid")


if __name__ == "__main__":
    unittest.main()
