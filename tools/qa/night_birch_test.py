"""Offline verifier regressions for the two-log overnight survival kit."""
import unittest
from unittest.mock import Mock, patch

import night_cover_lab as qa
import rest_lab as rest
from rest_lab_test import START, CANCELLED, crafted_trace, completion


def trace():
    rows = crafted_trace()[:-1]
    for r in rows:
        r.update(uses=7, current=qa.POLICY, cursor=9)
        r["bedSupply"]["crafts"] = 2
        if r["clock"] < 24000:
            r["clock"] += 3100
            r["dayTime"] += 3100
    return dict(START, clock=21108, cursor=7), rows


def events():
    jobs = []
    for item, n in (("birch_planks",8), ("white_bed",1)):
        job = completion()
        job["id"] += len(jobs)
        job["data"].update(ownedStations=[], completed=[dict(item="minecraft:"+item,
                                                             verifiedGain=n, requestedGain=n)])
        jobs.append(job)
    return dict(epoch="e", truncated=False, events=jobs)


def state(morning):
    kit = dict(qa.BIRCH)
    if morning:
        kit.pop("birch_log")
        kit.update(white_wool=2, birch_planks=5)
    inv = [dict(slot=i, item="minecraft:"+name, count=n) for i,(name,n) in enumerate(kit.items())]
    inv += [dict(slot=i, item="minecraft:"+name, count=1) for i,name in qa.EQUIPPED.items()]
    return dict(inventory=inv, health=20, food=20, dead=False, creative=False, inWorld=True)


class Birch(unittest.TestCase):
    def test_no_extra_controls_between_start_and_wake(self):
        start, rows = trace()
        with patch.object(rest.field_lab, "session"), patch.object(rest, "sample", side_effect=[start]+rows), \
                patch.object(rest, "emit"), patch.object(rest.time, "sleep"), \
                patch.object(qa.mq, "call", side_effect=[dict(active=True)]+rows+[CANCELLED, events()]) as call, \
                patch.object(qa.mq, "ctl", return_value=dict(last=0, events=[])):
            proof = rest.observe(Mock(), "e", lambda: False, True, qa.POLICY, qa.BIRCH, birch=True)
            self.assertEqual([r["verifiedGain"] for r in proof["recipe"]], [8, 1])
            self.assertEqual([c.args[0] for c in call.call_args_list],
                             ["agent.campaign_start"]+["agent.campaign_status"]*len(rows)
                             +["agent.campaign_cancel","agent.wait"])

    def test_requires_both_receipts_in_order(self):
        for fault in ("wrong_order", "missing_wood", "no_table_pickup", "partial"):
            page = events()
            a,b = page["events"]
            if fault == "wrong_order":
                a["data"], b["data"] = b["data"], a["data"]
            if fault == "missing_wood": a["type"] = "other"
            if fault == "no_table_pickup": b["data"]["ownedStations"] = ["table"]
            if fault == "partial": a["data"]["completed"][0]["verifiedGain"] = 4
            with patch.object(qa.mq,"call",return_value=page), self.subTest(fault=fault), self.assertRaises(RuntimeError):
                rest.craft_history("e",7,9,birch=True)

    def test_reject_missing_craft_or_click(self):
        for fault in ("uses", "crafts"):
            start, rows = trace()
            for row in rows:
                if fault == "uses": row["uses"] -= 1
                else: row["bedSupply"]["crafts"] -= 1
            with self.assertRaises(RuntimeError):
                rest.verify(start, rows, True, birch=True)

    def test_gear_and_remaining_supplies(self):
        for morning in (False, True):
            s = state(morning)
            qa.gear(s, morning)
            with self.assertRaises(RuntimeError):
                qa.gear(s, not morning)
            for i in range(len(s["inventory"])):
                damaged = state(morning)
                damaged["inventory"].pop(i)
                with self.assertRaises(RuntimeError):
                    qa.gear(damaged, morning)
