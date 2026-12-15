"""Offline bed receipts, audit and shutdown simulations."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import rest_lab as a


START = dict(clock=18008, sleeping=None, uses=3, tick=60)
CANCELLED = dict(active=False, phase="cancelled")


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

    def test_clock_read_just_before_wake_requires_next_server_sample(self):
        rows = trace()
        rows[-2]["clock"] = START["clock"]+105
        self.assertEqual(a.verify(START, rows)["morningClock"], 24005)
        for bad in (rows[:-1], rows[:-1]+[dict(rows[-1], tick=185)],
                    rows[:-1]+[dict(rows[-1], clock=18118)]):
            with self.assertRaises(RuntimeError):
                a.verify(START, bad)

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
                patch.object(a.mq, "call", side_effect=[dict(active=True)]+rows+[CANCELLED]) as call, \
                patch.object(a.mq, "ctl", return_value=dict(last=0, events=[])) as ctl, \
                patch.object(a.time, "sleep"):
            a.trial(Mock(), "epoch", lambda: False)
            self.assertEqual([c.args[0] for c in call.call_args_list],
                             ["agent.campaign_start"]+["agent.campaign_status"]*len(rows)+["agent.campaign_cancel"])
            self.assertEqual([c.args[0] for c in ctl.call_args_list], ["input-log", "events"]*2)

    def test_wake_cancel_precedes_logging_session_and_audit(self):
        rows = trace()[:-1]
        order = []
        replies = iter([dict(active=True)]+rows+[CANCELLED])

        def request(tool, **kwargs):
            order.append(tool)
            return next(replies)

        with patch.object(a.field_lab, "session", side_effect=lambda *args: order.append("session")), \
                patch.object(a, "setup"), patch.object(a, "sample", side_effect=[START]+rows), \
                patch.object(a, "emit", side_effect=lambda event, **kwargs: order.append(event)), \
                patch.object(a.mq, "call", side_effect=request), patch.object(a.time, "sleep"), \
                patch.object(a.mq, "ctl", return_value=dict(last=0)), \
                patch.object(a, "audit", side_effect=lambda cursors: order.append("audit")):
            proof = a.trial(Mock(), "epoch", lambda: False)
            self.assertTrue(proof["cancelledAtWake"])
            self.assertEqual(order[-5:], ["agent.campaign_status", "agent.campaign_cancel",
                                          "sample", "session", "audit"])

    def test_cancellation_does_not_replace_wake_or_audit_evidence(self):
        for receipt, fault in [(dict(active=True), None), (dict(active=False, phase="failed"), None),
                               (CANCELLED, "audit"), (CANCELLED, "clock")]:
            rows = trace()[:-1]
            if fault == "clock":
                rows[-1]["dayTime"] = 800
            with self.subTest(receipt=receipt, fault=fault), patch.object(a.field_lab, "session"), \
                    patch.object(a, "setup"), patch.object(a, "sample", side_effect=[START]+rows), \
                    patch.object(a, "emit"), patch.object(a.time, "sleep"), \
                    patch.object(a.mq, "call", side_effect=[dict(active=True)]+rows+[receipt]) as call, \
                    patch.object(a.mq, "ctl", return_value=dict(last=0, events=[])), \
                    patch.object(a, "audit", side_effect=RuntimeError("gap") if fault=="audit" else None):
                with self.assertRaises(RuntimeError):
                    a.trial(Mock(), "epoch", lambda: False)
                self.assertEqual(call.call_args.args[0], "agent.campaign_cancel")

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


def crafted_trace():
    rows = trace()
    for r in rows:
        r.update(cursor=8, uses=6, bedSupply=dict(crafts=1, clicks=1, placements=1,
                                               ownedHead=a.HEAD, status="placed"))
    return rows


def completion():
    return dict(id=8, type="crafting_completed", data=dict(
        phase="completed", failure=None, cleanupComplete=True, ownedTable=None,
        completed=[dict(item="minecraft:red_bed", requestedGain=1, verifiedGain=1)]))


class CraftBed(unittest.TestCase):
    def test_only_ingredients_and_table_supplied(self):
        with patch.multiple(a.field, reset=Mock(), cmd=Mock(), expect=Mock(), ticks=Mock(),
                            supply=Mock(), server_items=Mock()):
            a.setup(True)
            a.field.supply.assert_called_once_with(red_wool=3, oak_planks=17)
            a.field.server_items.assert_called_once_with("red_bed", 0)
            self.assertFalse(any("_bed" in c.args[0] for c in a.field.cmd.call_args_list))
            a.field.expect.assert_any_call(a.TABLE, "crafting_table")
            for p in (a.HEAD, a.FOOT):
                a.field.expect.assert_any_call(p, "air")

    def test_no_sleep_credit_without_owned_site_and_clicks(self):
        start = dict(START, cursor=7)
        self.assertEqual(a.verify(start, crafted_trace(), True)["head"], a.HEAD)
        for fault in ("crafts", "clicks", "placements", "ownedHead", "status", "uses", "cursor"):
            rows = crafted_trace()
            if fault in ("uses", "cursor"):
                rows[5][fault] -= 1
            else:
                rows[5]["bedSupply"][fault] = 0
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                a.verify(start, rows, True)
        with self.assertRaises(RuntimeError):
            a.verify(start, crafted_trace())

    def test_verified_gain_and_fresh_history_required(self):
        for fault in (None, "gap", "wrong_epoch", "truncated", "empty", "failed", "wrong_item",
                      "no_gain", "duplicate", "unclean"):
            event = completion()
            page = dict(epoch="epoch", truncated=False, events=[event])
            if fault=="gap": event["id"] = 7
            if fault=="wrong_epoch": page["epoch"] = "old"
            if fault=="truncated": page["truncated"] = True
            if fault=="empty": page["events"] = []
            if fault=="failed": event["type"] = "crafting_failed"
            if fault=="wrong_item": event["data"]["completed"][0]["item"] = "minecraft:yellow_bed"
            if fault=="no_gain": event["data"]["completed"][0]["verifiedGain"] = 0
            if fault=="duplicate": page["events"].append(dict(completion(), id=9))
            if fault=="unclean": event["data"]["cleanupComplete"] = False
            with patch.object(a.mq, "call", return_value=page), self.subTest(fault=fault):
                if fault is None:
                    self.assertEqual(a.craft_history("epoch", 7, 8)["eventId"], 8)
                else:
                    with self.assertRaises(RuntimeError):
                        a.craft_history("epoch", 7, 9 if fault=="duplicate" else 8)

    def test_read_only_through_dawn_and_receipt(self):
        rows = crafted_trace()[:-1]
        events = dict(epoch="epoch", truncated=False, events=[completion()])
        with patch.object(a.field_lab, "session"), patch.object(a, "setup"), \
                patch.object(a, "sample", side_effect=[dict(START,cursor=7)]+rows), \
                patch.object(a, "emit"), patch.object(a.time, "sleep"), \
                patch.object(a.mq, "call", side_effect=[dict(active=True)]+rows+[CANCELLED, events]) as call, \
                patch.object(a.mq, "ctl", return_value=dict(last=0, events=[])) as ctl:
            result = a.trial(Mock(), "epoch", lambda: False, True)
            self.assertTrue(result["craft"])
            self.assertEqual(result["recipe"]["verifiedGain"], 1)
            self.assertEqual([c.args[0] for c in call.call_args_list],
                             ["agent.campaign_start"]+["agent.campaign_status"]*len(rows)+["agent.campaign_cancel", "agent.wait"])
            self.assertEqual([c.args[0] for c in ctl.call_args_list], ["input-log", "events"]*3)

    def test_poststop_world_and_materials(self):
        with patch.multiple(a.field, expect=Mock(), inventory=Mock(), server_items=Mock()), \
                patch.object(a, "emit"):
            a.check_bed()
            for pos, part in ((a.HEAD,"head"), (a.FOOT,"foot")):
                a.field.expect.assert_any_call(pos, f"red_bed[facing=east,occupied=false,part={part}]")
            a.field.expect.assert_any_call(a.TABLE, "crafting_table")
            a.field.inventory.assert_called_once_with({"oak_planks":14})
            a.field.server_items.assert_any_call("red_wool",0)
            a.field.server_items.assert_any_call("red_bed",0)
            a.field.server_items.assert_any_call("oak_planks",14)


if __name__ == "__main__":
    unittest.main()
