"""Offline bed receipts, audit and shutdown simulations."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import rest_lab as a


START = dict(clock=18008, sleeping=None, uses=3, tick=60)


def trace():
    rows = []
    for t in range(5, 111, 5):
        asleep = t < 105
        head = a.HEAD if asleep else None
        clock = START["clock"]+t if asleep else 24000+t-105
        rest = dict(status="sleeping" if asleep else "morning", head=a.HEAD,
                    clicks=1, sleeps=1, mornings=int(not asleep), refusals=0)
        rows.append(dict(tick=START["tick"]+t, clock=clock, sleeping=head,
                         dayTime=clock % 24000, canSleepNow=asleep, sleepingHead=head,
                         rest=rest, uses=4, active=True, respawns=0, creativeSeen=False))
    return rows


class Rest(unittest.TestCase):
    def test_sleep_receipts(self):
        result = a.verify(START, trace())
        self.assertEqual(result["observedTicks"], 95)
        self.assertEqual(result["morningClock"], 24005)

    def test_no_false_wake(self):
        for patch_row in (dict(sleeping=None), dict(sleepingHead=None), dict(sleeping=a.FOOT),
                          dict(uses=3), dict(canSleepNow=None), dict(dayTime=None),
                          dict(creativeSeen=True), dict(respawns=1), dict(active=False)):
            with self.subTest(change=patch_row), self.assertRaises(RuntimeError):
                a.verify(START, [dict(r, **patch_row) for r in trace()])
        for rows in ([], trace()[:-2], trace()[:3]+trace()[-2:], trace()[8:],
                     [dict(r, clock=r["clock"]+100) for r in trace()]):
            with self.assertRaises(RuntimeError):
                a.verify(START, rows)

    def test_ordinary_bed_click_required(self):
        for field in ("clicks", "mornings", "sleeps", "refusals"):
            rows = trace()
            for row in rows:
                row["rest"][field] = 2
            with self.assertRaises(RuntimeError):
                a.verify(START, rows)

    def test_audit_rejects_assistance_and_dropped_records(self):
        for stream, event in (("input-log", dict(origin="agent", kind="command")),
                              ("input-log", dict(origin="game", kind="command")),
                              ("input-log", dict(origin="user", kind="key")),
                              ("events", dict(event="user-input")),
                              ("events", dict(event="dimension")),
                              ("events", dict(event="death"))):
            with patch.object(a.mq, "ctl", return_value=dict(last=1, events=[dict(seq=1, **event)])):
                with self.assertRaises(RuntimeError):
                    a.audit({stream: 0})
        with patch.object(a.mq, "ctl", return_value=dict(last=2, events=[])):
            with self.assertRaises(RuntimeError):
                a.audit({"input-log": 0})

    def test_no_commands_during_handoff(self):
        rows = trace()[:-1]
        with patch.object(a.field_lab, "session"), patch.object(a, "setup"), \
                patch.object(a, "sample", side_effect=[START]+rows), patch.object(a, "emit"), \
                patch.object(a.mq, "call", side_effect=[dict(active=True)]+rows) as call, \
                patch.object(a.mq, "ctl", return_value=dict(last=0, events=[])) as ctl, \
                patch.object(a.time, "sleep"):
            a.trial(Mock(), "epoch", lambda: False)
            self.assertEqual([c.args[0] for c in call.call_args_list],
                             ["agent.campaign_start"]+["agent.campaign_status"]*len(rows))
            self.assertEqual([c.args[0] for c in ctl.call_args_list], ["input-log", "events"]*2)

    def test_shutdown_required(self):
        with tempfile.TemporaryDirectory() as tmp:
            cache = Path(tmp)
            (cache/"horizon-resources.json").touch()
            old = a.mq.RUN
            client = Mock(returncode=3)
            with patch.multiple(a.lab, CACHE=cache, RESOURCES=cache, private_display=Mock(),
                                build=Mock(), copy_world=Mock(), launch=Mock(return_value=client),
                                wait_course=Mock(), shutdown=Mock()), \
                    patch.object(a.field, "INSTANCE", a.NAME), patch.object(a.mq, "INSTANCE", a.NAME), \
                    patch.object(a.field_lab, "session", return_value="epoch"), \
                    patch.object(a.mq, "call"), patch.object(a, "trial", return_value={}):
                with self.assertRaisesRegex(RuntimeError, "Unclean shutdown"):
                    a.run("version", lambda: False)
                a.lab.shutdown.assert_called_once_with(client, a.NAME)
            self.assertEqual(old, a.mq.RUN)
            self.assertFalse(list(cache.glob("rest-*")))


if __name__ == "__main__":
    unittest.main()
