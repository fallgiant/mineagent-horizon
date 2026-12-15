"""Offline only. No client, socket or world access."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import archer_lab as a


def evidence():
    x, y, z = a.ORIGIN
    return [dict(tick=100+t, position=[x-min(18, t/4), y, z], health=16.64,
                 active=True, respawns=0, bothBeyond16=t >= 50,
                 phase="evading_mobs" if t < 80 else "replanning")
            for t in range(5, 161, 5)]


class Archer(unittest.TestCase):
    def test_server_data(self):
        for path, raw, value in (("Pos", "[-30.5d, 124.0d, 0.5d]", list(a.ORIGIN)),
                                 ("Health", "16.64f", 16.64)):
            with patch.object(a.field, "cmd", return_value=dict(
                    ok=True, chat=["CourseQA2 has the following entity data: "+raw])) as cmd:
                self.assertEqual(a.read_data(path), value)
                cmd.assert_called_once_with("data get entity @s "+path)
        for line in ("Test passed", "Skeleton has the following entity data: 20.0f",
                     "CourseQA2 has the following entity data: NaN",
                     "CourseQA2 has the following entity data: 17f unknown"):
            with patch.object(a.field, "cmd", return_value=dict(ok=True, chat=[line])):
                with self.assertRaises(RuntimeError):
                    a.read_data("Health")

    def test_empty_distance_receipt_requires_positive_near_pair(self):
        blank = dict(ok=True, chat=[])
        pair = dict(ok=True, chat=["Test passed. Count: 2"])
        with patch.object(a.field, "cmd", side_effect=[blank, pair]) as cmd:
            self.assertFalse(a.both_beyond())
            self.assertEqual([c.args[0] for c in cmd.call_args_list],
                             [f"execute if entity {a.SELECTOR}{r}]" for r in ("16..", "..16")])
        for near in (blank, dict(ok=True, chat=["Test passed. Count: 1"])):
            with patch.object(a.field, "cmd", side_effect=[blank, near]):
                with self.assertRaisesRegex(RuntimeError, "distance=..16"):
                    a.both_beyond()

    def test_separation_requires_both_positive(self):
        for line, expected in (("Test failed", False), ("Test passed. Count: 1", False),
                               ("Test passed. Count: 2", True)):
            with patch.object(a.field, "cmd", return_value=dict(ok=True, chat=[line])):
                self.assertIs(a.both_beyond(), expected)
        for bad in (dict(ok=False, chat=["Test passed. Count: 2"]),
                    dict(ok=True, chat=["Test passed. Count: 3"]), {}, None):
            with patch.object(a.field, "cmd", return_value=bad):
                with self.assertRaisesRegex(RuntimeError, "distance=16"):
                    a.both_beyond()

    def test_missing_player_reply_identifies_tick_and_command(self):
        with patch.object(a.mq, "call", return_value={}), \
                patch.object(a.field, "cmd", return_value=dict(ok=True, chat=[])):
            with self.assertRaisesRegex(RuntimeError, "tick 169.*data get entity @s Pos"):
                a.sample(169)

    def test_sustained_retreat(self):
        self.assertEqual(a.verify(100, evidence()), dict(
            peakAway=18, holdTicks=110, clearTicks=50, minHealth=16.64))

    def test_missing_or_invalid_evidence(self):
        rows = evidence()
        for bad in ([], rows[:20], rows[6:], rows[:10]+rows[16:],
                    [dict(r, phase="exploring") for r in rows],
                    [dict(r, bothBeyond16=False) for r in rows],
                    [dict(r, bothBeyond16=r["tick"] >= 205) for r in rows],
                    [dict(r, position=a.ORIGIN) for r in rows]):
            with self.assertRaises(RuntimeError):
                a.verify(100, bad)

    def test_reentry_or_damage_cannot_be_hidden_by_final_recovery(self):
        for change in (dict(health=11.99), dict(active=False), dict(respawns=1),
                       dict(bothBeyond16=False), dict(tick=200),
                       dict(position=a.ORIGIN), dict(position=[-48, 123, .5])):
            rows = evidence()
            rows[20].update(change)
            with self.assertRaises(RuntimeError):
                a.verify(100, rows)
        rows = evidence()
        for n, row in enumerate(rows[18:23]):
            row["position"][0] += min(n, 4-n)*2
        with self.assertRaisesRegex(RuntimeError, "Turned back"):
            a.verify(100, rows)

    def test_client_failure_always_disposes_copy_and_socket(self):
        with tempfile.TemporaryDirectory() as home:
            cache = Path(home)
            (cache/"horizon-resources.json").touch()
            old = a.mq.RUN
            client = Mock()
            with patch.multiple(a.lab, CACHE=cache, RESOURCES=cache, private_display=Mock(),
                                build=Mock(), copy_world=Mock(), launch=Mock(return_value=client),
                                wait_course=Mock(), shutdown=Mock()), \
                    patch.object(a.field, "INSTANCE", a.NAME), patch.object(a.mq, "INSTANCE", a.NAME), \
                    patch.object(a.field_lab, "session", return_value="epoch"), \
                    patch.object(a, "trial", side_effect=RuntimeError("no proof")):
                with self.assertRaisesRegex(RuntimeError, "no proof"):
                    a.run("version", lambda: False)
                a.lab.shutdown.assert_called_once_with(client, a.NAME)
            self.assertEqual(old, a.mq.RUN)
            self.assertFalse(list(cache.glob("archer-*")))


if __name__ == "__main__":
    unittest.main()
