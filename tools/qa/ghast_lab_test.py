"""Offline proof and control boundary checks. No Horizon process or sockets."""
import unittest
from unittest.mock import patch

import ghast_lab as g


def fixture():
    rows = []
    for n in range(33):
        shot = 3 <= n <= 20
        rows.append(dict(tick=n, cursor=10+int(n>0), pos=g.ORIGIN.copy(),
                         hp=20 if n <= 20 else 18, ghast=9, shooter=[22.5, g.Y+3, .5],
                         projectile=17 if shot else None,
                         ball=[22.5-n, g.Y+3-.1*n, .5] if shot else None,
                         yaw=-90 if shot else 90, using=5<=n<=20, blocking=10<=n<=20,
                         held="stone_axe" if n<4 else "iron_pickaxe"))
    return rows, [dict(id=11, type="campaign_started")]


def proof(rows, events, **overrides):
    return g.verify(rows, events, **dict(dict(blocked=True, no_death=True, server_hp=18), **overrides))


class GhastProof(unittest.TestCase):
    def test_full_flight_and_sparser_accelerated_flight(self):
        rows, events = fixture()
        for samples in [rows, rows[::2], rows[::4]]:
            result = proof(samples, events)
            self.assertEqual(result["shot"], 17)
            self.assertGreaterEqual(result["postShotTicks"], 12)
            self.assertEqual(result["minimumHp"], 18)

    def test_no_shot_wrong_shooter_or_spliced_trajectory(self):
        for case in ("missing", "switch", "disappear", "shooter", "static", "distant", "gap"):
            rows, events = fixture()
            if case == "missing":
                for r in rows:
                    r.update(projectile=None, ball=None)
            if case == "switch":
                rows[12]["projectile"] = 40
            if case == "disappear":
                rows[7].update(projectile=None, ball=None)
            if case == "shooter":
                rows[8]["ghast"] = 4
            if case == "static":
                for r in rows[3:21]:
                    r["ball"] = rows[3]["ball"]
            if case == "distant":
                for r in rows[3:21]:
                    r["ball"][2] += 6
            if case == "gap":
                del rows[6:12]
            with self.subTest(case=case), self.assertRaises(RuntimeError):
                proof(rows, events)

    def test_guard_requires_continued_active_block_in_correct_direction(self):
        for change in (dict(using=False), dict(blocking=False), dict(yaw=90), dict(held="stone_axe")):
            rows, events = fixture()
            for r in rows[15:21]:
                r.update(change)
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                proof(rows, events)

    def test_interrupted_guard_and_late_handoff_do_not_count(self):
        rows, events = fixture()
        rows[19]["blocking"] = False
        with self.assertRaises(RuntimeError):
            proof(rows, events)
        rows, events = fixture()
        for r in rows[1:9]:
            r["cursor"] = 10
        with self.assertRaises(RuntimeError):
            proof(rows, events)

    def test_no_partial_credit_for_a_miss_death_or_teleport(self):
        for change in [dict(blocked=False), dict(blocked=None), dict(no_death=False), dict(server_hp=0)]:
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                proof(*fixture(), **change)
        for change in (dict(pos=[.5, g.Y-3, .5]), dict(cursor=9), dict(hp=0)):
            rows, events = fixture()
            rows[24].update(change)
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                proof(rows, events)
        rows, events = fixture()
        with self.assertRaises(RuntimeError):
            proof(rows[:-1], events)

    def test_native_event_integrity(self):
        for kind in ("campaign_ended", "danger_died", "world_left", "stopped", "campaign_started"):
            rows, events = fixture()
            rows[-1]["cursor"] = 12
            with self.subTest(kind=kind), self.assertRaises(RuntimeError):
                proof(rows, events+[dict(id=12, type=kind)])
        with self.assertRaises(RuntimeError):
            proof(fixture()[0], [])

    def test_server_health_receipt(self):
        prefix = "CourseQA2 has the following entity data: "
        self.assertEqual(g.health([prefix+"18.25f"]), 18.25)
        for message in ([], ["Other"+prefix+"20f"], [prefix+"0f"], [prefix+"NaN"], ["Test passed"]):
            with self.subTest(message=message), self.assertRaises(RuntimeError):
                g.health(message)

    def test_play_disallows_commands_and_rejects_outside_input(self):
        trial = object.__new__(g.Ghast)
        trial.playing = True
        with self.assertRaises(RuntimeError):
            trial.server("difficulty")
        for stream, fields in (("events", dict(event="death")), ("events", dict(event="teleport")),
                               ("events", dict(event="dimension")),
                               ("input-log", dict(origin="user", kind="key")),
                               ("input-log", dict(origin="game", kind="command"))):
            with patch.object(g.mq, "ctl", return_value=dict(last=1, events=[dict(seq=1, **fields)])):
                with self.subTest(fields=fields), self.assertRaises(RuntimeError):
                    g.audit({stream: 0}, [], itinerary=())

    def test_handoff_then_only_observation_until_teardown(self):
        trial = object.__new__(g.Ghast)
        trial.epoch, trial.proc, trial.cancelled = "test", object(), lambda: False
        trial.playing = False
        rows, events = fixture()
        calls = []

        def native(tool, **args):
            calls.append(tool)
            if tool == "agent.campaign_start":
                self.assertEqual(args, g.POLICY)
                self.assertTrue(trial.playing)
                return dict(active=True)
            if tool == "agent.campaign_status":
                return dict(active=True, creativeSeen=False, respawns=0)
            if tool == "agent.campaign_cancel":
                return dict(active=False)
            self.fail(tool)

        def server(text):
            self.assertFalse(trial.playing)
            self.assertEqual(calls[-1], "agent.campaign_cancel")
            if text == "data get entity @s Health":
                return ["CourseQA2 has the following entity data: 18.0f"]
            self.assertIn(text, ("execute if score @s gh_block matches 1..",
                                 "execute if score @s gh_deaths matches 0"))
            return ["Test passed"]

        with patch.object(trial, "prepare", return_value=dict(rate=100, multiplier=5)), \
                patch.object(g.mq, "ctl", return_value=dict(last=0, events=[])), \
                patch.object(g.mq, "call", side_effect=native), patch.object(g, "emit"), \
                patch.object(g, "observe", side_effect=rows), patch.object(g.lab, "owns_control", return_value=True), \
                patch.object(trial, "server", side_effect=server), \
                patch.object(g, "extend", side_effect=lambda log,*args: log.extend(events)):
            result = trial.execute()
        self.assertEqual(result["speed"]["rate"], 100)
        self.assertEqual(calls, ["agent.campaign_start", "agent.campaign_status", "agent.campaign_cancel"])


if __name__ == "__main__":
    unittest.main()
