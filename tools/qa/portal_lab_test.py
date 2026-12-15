"""Offline portal QA checks using archived game rows and mocked clients."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import portal_lab as lab


class PortalTests(unittest.TestCase):
    def setUp(self):
        archive = Path(__file__).resolve().parents[2]/"docs/results/light.jsonl"
        rows = [json.loads(line) for line in archive.read_text().splitlines()]
        self.rows = {r["scenario"]: r for r in rows if r["ok"] and r["scenario"] in lab.LAKES}
        self.row = self.rows["lake_light"]
        # The oldest east row predates frame and plan logging. Use matching
        # geometry and a 20-block plan from later archived east fixtures.
        for r in rows:
            if r["ok"] and r["gate"] == self.row["gate"]:
                if "frame" in r:
                    self.row.setdefault("frame", r["frame"])
                if r.get("castPlan", {}).get("blocksNeeded") == 20:
                    self.row.setdefault("castPlan", r["castPlan"])

    def batch(self, row):
        entry, = row["dimensions"]
        back = dict(entry, seq=entry["seq"]+1, to=lab.OVER, **{"from": lab.NETHER})
        return dict(events=[entry, back], last=back["seq"])

    def test_two_archived_orientations_with_mock_return_event(self):
        for case in ("lake_light", "lake_light_north"):
            row = self.rows[case]
            with patch.object(lab.mq, "ctl", return_value=self.batch(row)) as ctl:
                lab.verify_crossing(case, row, 0)
                ctl.assert_called_once_with("events", "--since", row["dimensions"][0]["seq"]-1)
                self.assertEqual(row["returnEvent"]["to"], lab.OVER)

    def test_corrupt_or_missing_evidence_is_rejected(self):
        row = self.row
        for replacement in [dict(frame=row["frame"][:-1]), dict(gate=row["gate"][:1]*6),
                            dict(gate=row["gate"][:-1]+[[1, 1, 1]]),
                            dict(entrySeconds=row["ignitionSeconds"]-1),
                            dict(dimensions=[]), dict(changes=[["completed", None, lab.OVER, [1,2,3]]]),
                            dict(changes=[["completed", None, lab.NETHER, None]]),
                            dict(initial={}), dict(castPlan=dict(lightMould=False))]:
            with self.subTest(key=list(replacement)), self.assertRaises(RuntimeError):
                lab.verify_crossing("lake_light", dict(row, **replacement), 0)
        with self.assertRaises(RuntimeError):
            lab.verify_crossing("lake_light", row, row["dimensions"][0]["seq"])

    def test_recheck_detects_gap_or_absent_return(self):
        batch = self.batch(self.row)
        entry, back = batch["events"]
        for events in ([entry], [entry, dict(back, seq=back["seq"]+1)],
                       [dict(entry, tick=0), back], [entry, dict(back, to=lab.NETHER)]):
            with patch.object(lab.mq, "ctl", return_value=dict(events=events, last=events[-1]["seq"])), \
                    self.assertRaises(RuntimeError):
                lab.verify_crossing("lake_light", self.row, 0)

    @patch("portal_lab.mq.call")
    @patch("portal_lab.field.guard", return_value={"screen": "playing"})
    @patch("portal_lab.course.owns_control", return_value=True)
    def test_ownership_and_epoch_before_writes(self, owns, guard, call):
        call.return_value = dict(instance=lab.NAME, epoch="fresh", inWorld=True)
        proc = Mock()
        self.assertEqual(lab.identity(proc), "fresh")
        with self.assertRaisesRegex(RuntimeError, "Changed"):
            lab.identity(proc, "old")
        owns.return_value = False
        with patch.object(lab.field, "reset") as reset, self.assertRaisesRegex(RuntimeError, "Lost"):
            lab.crossing(proc, "transit", {})
        reset.assert_not_called()

    @patch("portal_lab.emit")
    @patch("portal_lab.verify_crossing")
    @patch("portal_lab.field.cleanup")
    @patch("portal_lab.field.reset")
    @patch("portal_lab.mq.ctl", return_value={"last": 4})
    @patch("portal_lab.mq.call", return_value={"active": False})
    @patch("portal_lab.identity", return_value="epoch")
    def test_all_quarter_turns(self, identity, call, ctl, reset, cleanup, verify, emit):
        with patch.object(lab.chain, "bootstrap") as bootstrap, patch.object(lab.chain, "lake") as lake:
            for case, turn in lab.ROTATIONS.items():
                row = {}
                lab.crossing(Mock(), case, row)
                bootstrap.assert_called_with(row, turn)
            for case, direction in lab.LAKES.items():
                row = {}
                lab.crossing(Mock(), case, row)
                lake.assert_called_with(row, *direction, buckets=3, blocks=20)
            self.assertEqual(set(lab.ROTATIONS.values()), set(range(4)))
            self.assertEqual(len(set(lab.LAKES.values())), 4)

    def test_fresh_home_shutdown_and_restore(self):
        previous = lab.mq.RUN, lab.mq.INSTANCE, lab.field.INSTANCE
        with tempfile.TemporaryDirectory(dir=Path.home()/".cache") as tmp:
            root = Path(tmp)
            (root/"horizon-resources.json").touch()
            for exit_code, fail in ((0, False), (0, True), (9, False)):
                proc = Mock(returncode=exit_code)
                with patch.multiple(lab.course, CACHE=root/"cache", RESOURCES=root, build=Mock(return_value=root),
                                    private_display=Mock(), copy_world=Mock(), wait_course=Mock()), \
                        patch.object(lab.course, "launch", return_value=proc) as launch, \
                        patch.object(lab.course, "shutdown") as shutdown, \
                        patch.object(lab, "crossing", side_effect=RuntimeError("failed") if fail else None):
                    row = {}
                    if fail or exit_code:
                        with self.assertRaises(RuntimeError):
                            lab.run("version", "lake_light", row)
                    else:
                        lab.run("version", "lake_light", row)
                    game, _, runtime = launch.call_args.args
                    self.assertFalse(game.exists() or runtime.exists())
                    self.assertEqual(row["exitCode"], exit_code)
                    shutdown.assert_called_once_with(proc, lab.NAME)
                    self.assertEqual((lab.mq.RUN, lab.mq.INSTANCE, lab.field.INSTANCE), previous)


if __name__ == "__main__":
    unittest.main()
