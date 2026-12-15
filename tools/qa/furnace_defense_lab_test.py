"""Offline checks. Never open a socket or launch a game."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import furnace_defense_lab as f


def evidence():
    active = dict(id="job-5", state="running", tool="furnace.smelt")
    menu = dict(menuType="minecraft:furnace", carried=dict(empty=True),
                slots=[dict(slot=0, item="minecraft:raw_iron", count=1)])
    before = dict(game=dict(health=20, screen="container", job=active),
                  menu=menu, lit=True, tick=100, host="container",
                  hit=dict(ok=True, chat=["Applied 6.0 damage to CourseQA2"]))
    result = dict(failure="workshop_interrupted_by_damage", closedScreen=True,
                  cleanupComplete=False, closeAttempts=1)
    job = dict(active, state="failed", result=result)
    rows = [dict(tick=tick, host="playing", screen=None, hp=14, dead=False,
                 active=True, respawns=0, job=None) for tick in range(105, 176, 5)]
    return before, job, rows


class Defense(unittest.TestCase):
    def test_receipt_can_confirm_between_poll_close(self):
        before, job, rows = evidence()
        self.assertEqual(f.verify(before, job, rows)["survivedTicks"], 70)
        rows.insert(0, dict(rows[0], tick=101, host="container", screen="container",
                            job=before["game"]["job"]))
        self.assertEqual(f.verify(before, job, rows)["closeTicks"], 5)

    def test_unloaded_or_wrong_screen(self):
        before, job, rows = evidence()
        for change in (dict(hit=dict(ok=True, chat=[])), dict(lit=False), dict(host="playing"), dict(game=dict(before["game"], screen=None)),
                       dict(menu=dict(before["menu"], menuType="inventory")),
                       dict(menu=dict(before["menu"], slots=[dict(slot=0, empty=True)]))):
            with self.assertRaises(RuntimeError):
                f.verify(dict(before, **change), job, rows)

    def test_missing_or_unrelated_job_evidence(self):
        before, job, rows = evidence()
        for change in (dict(state="completed"), dict(id="job-4"), dict(tool="station.open")):
            with self.assertRaises(RuntimeError):
                f.verify(before, dict(job, **change), rows)
        for change in (dict(closedScreen=False), dict(closeAttempts=0), dict(closeAttempts=4),
                       dict(failure="cancelled"), dict(cleanupComplete=True)):
            with self.assertRaises(RuntimeError):
                f.verify(before, dict(job, result=dict(job["result"], **change)), rows)

    def test_no_damage_no_closure_late_closure_or_short_trace(self):
        before, job, rows = evidence()
        for invalid in ([], rows[:9], rows[4:], rows[:2]+rows[8:],
                        [dict(r, hp=20) for r in rows],
                        [dict(r, host="container") for r in rows],
                        [dict(r, screen="container") if i < 6 else r for i, r in enumerate(rows)]):
            with self.assertRaises(RuntimeError):
                f.verify(before, job, invalid)

    def test_death_respawn_reopening_and_time_discontinuities(self):
        before, job, rows = evidence()
        for change in (dict(host="dead"), dict(dead=True), dict(respawns=1), dict(active=False),
                       dict(screen="container"), dict(host="container"), dict(job=before["game"]["job"]),
                       dict(hp=0), dict(tick=rows[1]["tick"])):
            with self.assertRaises(RuntimeError):
                f.verify(before, job, rows[:2]+[dict(rows[2], **change)]+rows[3:])

    def test_failure_still_disposes_client_and_restores_socket_root(self):
        with tempfile.TemporaryDirectory() as home:
            cache = Path(home)
            (cache/"horizon-resources.json").touch()
            old = f.mq.RUN
            client = Mock()
            with patch.multiple(f.lab, CACHE=cache, RESOURCES=cache, private_display=Mock(),
                                build=Mock(), copy_world=Mock(), launch=Mock(return_value=client),
                                wait_course=Mock(), shutdown=Mock()), \
                    patch.object(f.field, "INSTANCE", f.NAME), patch.object(f.mq, "INSTANCE", f.NAME), \
                    patch.object(f.field_lab, "session", return_value="epoch"), \
                    patch.object(f, "trial", side_effect=RuntimeError("no proof")):
                with self.assertRaisesRegex(RuntimeError, "no proof"):
                    f.run("version", lambda: False)
                f.lab.shutdown.assert_called_once_with(client, f.NAME)
            self.assertEqual(old, f.mq.RUN)
            self.assertFalse(list(cache.glob("defense-*")))


if __name__ == "__main__":
    unittest.main()
