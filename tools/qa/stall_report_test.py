"""Offline synthetic tests for sampled retry diagnostics."""
from contextlib import redirect_stdout, redirect_stderr
import io
import json
from pathlib import Path
import tempfile
import unittest

import stall_report as report


def samples(n=11):
    return [dict(event="campaign", seconds=3*i, observedTick=60*i, screen="playing",
                 active=True, complete=False, combat="idle", onGround=True, inWater=False,
                 eyeInWater=False, usingItem=False, blocking=False, health=20,
                 phase="retrying" if i%2 else "mission", attempts=37+i//2,
                 dimension="minecraft:overworld", respawns=0, steps=15,
                 position=[124952,70,-113042], inventory={"hidden_tool":1,"other_tool":2},
                 strategy="no_dry_forage_route", seed="hidden_seed", world="hidden_world")
            for i in range(n)]


def scan(rows,**kw):
    return report.report(map(json.dumps,rows),**kw)


class Diagnostics(unittest.TestCase):
    def test_threshold_inventory_order_and_endpoints(self):
        rows = samples()
        rows[3]["inventory"] = dict(reversed(list(rows[3]["inventory"].items())))
        rows[7]["strategy"] = "no_dry_survey_route"
        got = scan(rows+[dict(event="failed",seconds=1500)])
        self.assertEqual(got["windows"],1)
        self.assertEqual(got["longest"],[dict(startSeconds=0, endSeconds=30, spanSeconds=30,
            steps=15, samples=11, attemptDelta=5, retrySamples=5,
            strategies=dict(no_dry_forage_route=10,no_dry_survey_route=1))])
        self.assertEqual(scan(rows[:-1])["windows"],0)
        self.assertEqual(scan(rows,min_attempts=6)["windows"],0)

    def test_split_on_progress_abandonment_and_gaps(self):
        for change in [dict(position=[0,0,0]), dict(inventory={}), dict(steps=16), dict(attempts=0),
                       dict(respawns=1), dict(dimension="minecraft:the_nether"),
                       dict(observedTick=0), dict(observedTick=360), dict(seconds=10),
                       dict(event="death"), dict(event="spawn"), dict(event="resume_start"),
                       dict(onGround=False),dict(inWater=True), dict(eyeInWater=True),
                       dict(combat="attack"), dict(usingItem=True), dict(blocking=True),
                       dict(phase="smelting"), dict(phase="waiting_for_safety"), dict(screen="inventory"),
                       dict(active=False), dict(complete=True), dict(health=0)]:
            rows = samples()
            rows[5].update(change)
            with self.subTest(change=change):
                self.assertEqual(scan(rows)["windows"],0)
        self.assertEqual(scan(samples()[:5]+samples()[6:])["windows"],0)

    def test_no_attempts_or_unobserved_burst_or_no_retry(self):
        for variant in ("none","burst","no_retry"):
            rows = samples()
            for i,r in enumerate(rows):
                if variant=="no_retry":
                    r["phase"]="exploring"
                else:
                    r["attempts"] = int(variant=="burst" and i>5)*100
            self.assertEqual(scan(rows)["windows"],0)

    def test_independent_lives_and_bounded_ranking(self):
        result = scan(samples()+[dict(event="death")]+samples(16)+samples(13),limit=2)
        self.assertEqual(result["windows"],3)
        self.assertEqual(result["omitted"],1)
        self.assertEqual([r["spanSeconds"] for r in result["longest"]],[45,36])

    def test_reject_bad_fields_and_thresholds(self):
        for change in (dict(observedTick=False),dict(inventory={"hidden":True}),dict(position=[]),
                       dict(seconds=float("nan")),dict(steps=3.5),dict(attempts=-1)):
            with self.assertRaises(ValueError):
                scan([dict(samples()[0],**change)])
        for kwargs in (dict(limit=0),dict(limit=101),dict(min_attempts=-1),dict(min_seconds=86401)):
            with self.assertRaises(ValueError):
                scan(samples(),**kwargs)
        for raw in ([], ["[]"], ["x"*(report.MAX_LINE+1)], ['{"event":"series"}']):
            with self.assertRaises(ValueError):
                report.report(raw)

    def test_private_read_only_cli_and_separate_inputs(self):
        def run(*args):
            out,err = io.StringIO(),io.StringIO()
            with redirect_stdout(out),redirect_stderr(err):
                try:
                    result = report.main(list(map(str,args)))
                except SystemExit as exc:
                    result = exc.code
            for leak in ("hidden", "124952", "-113042", "minecraft:", "seed", "world"):
                self.assertNotIn(leak,out.getvalue()+err.getvalue())
            return result,out.getvalue()
        with tempfile.TemporaryDirectory() as folder:
            a,b = (Path(folder)/name for name in ("hidden_log","hidden_fragment"))
            rows = samples()
            rows[2]["strategy"]="hidden_strategy"
            raw = "\n".join(map(json.dumps,rows))
            a.write_text(raw)
            b.write_text("\n".join(map(json.dumps,rows[:6])))
            result,text = run(a,b)
            self.assertEqual(result,0)
            self.assertEqual([e["windows"] for e in json.loads(text)["inputs"]],[1,0])
            self.assertEqual(run("--fail-on-stall",a)[0],1)
            self.assertEqual(run("--fail-on-stall",b,b)[0],0)
            self.assertEqual(run("--min-seconds","hidden",a),(2,""))
            self.assertEqual(run(Path(folder)/"hidden_missing"),(2,""))
            b.write_text("hidden malformed input")
            self.assertEqual(run(a,b),(2,""))
            self.assertEqual(a.read_text(),raw)


if __name__=="__main__":
    unittest.main()
