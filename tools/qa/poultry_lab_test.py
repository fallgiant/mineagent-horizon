"""Offline checks for the guarded first-furnace replay."""
import unittest
from unittest.mock import patch

import poultry_lab as lab


def trace(case):
    events = []

    def add(kind, **data):
        events.append(dict(id=len(events)+1, type=kind, data=data))

    add("campaign_started")
    birds = {7: "a", 8: "b"} if case == "flock" else {9: "c"}
    count = {"flock": 3, "packed": 2}.get(case, 1)
    if case in ("flock", "packed"):
        for index, bird in enumerate(birds, 1):
            add("mission_ended", next=dict(batchChicken=index))
            add("combat_technique", attack=True, targetId=bird)
    if case == "packed":
        add("poultry_collected", before=1, chickenLoad=2, animal="c", tick=8)
    load = dict(cursor=len(events), raw=count)
    if case in ("flock", "blocked"):
        add("mission_step_started", tool=lab.field.CRAFT, arguments=dict(item="minecraft:furnace", count=1))
    add("mission_step_started", tool=lab.field.SMELT, arguments=dict(
        input=lab.RAW, output=lab.COOKED, count=count, privateFurnace=True, cleanupAfter=True,
        fuel="minecraft:oak_planks"))
    add("furnace_completed", requestedOutput=count, collectedOutput=count, input=lab.RAW,
        output=lab.COOKED, phase="cleaned", placedByHelper=True, ownedStations=[])
    return case, birds, events, load


class PoultryProof(unittest.TestCase):
    def test_funded_batch_and_control(self):
        for case, expected in [("flock", 3), ("blocked", 1), ("packed", 2), ("scarce", 1)]:
            result = lab.verify(*trace(case))
            self.assertEqual(result["cooked"], expected)
            self.assertEqual(result["kills"], expected-1)

    def test_packed_requires_two_inputs_before_single_load(self):
        for change in ("one", "single", "late", "no_attack", "no_pickup", "missing", "fuel", "craft", "retry"):
            with self.subTest(change=change):
                args = trace("packed")
                events, load = args[2:]
                if change == "one":
                    events[-2]["data"]["arguments"]["count"] = 1
                    events[-1]["data"].update(requestedOutput=1, collectedOutput=1)
                elif change == "single":
                    events[-1]["data"]["collectedOutput"] = 1
                elif change == "late":
                    load["cursor"] = events[-2]["id"]
                elif change == "no_attack":
                    events[2]["data"]["attack"] = False
                elif change == "no_pickup":
                    load["raw"] = 1
                elif change == "missing":
                    load.clear()
                elif change == "fuel":
                    events[-2]["data"]["arguments"]["fuel"] = "minecraft:coal"
                elif change == "craft":
                    events.insert(3, trace("blocked")[2][1])
                elif change == "retry":
                    events.insert(2, events[1])
                with self.assertRaises(RuntimeError):
                    lab.verify(*args)

    def test_native_receipt_requires_target_delta_and_preload_order(self):
        for change in ("missing", "extra", "wrong_bird", "before", "raw", "late", "premature"):
            with self.subTest(change=change):
                args = trace("packed")
                events = args[2]
                receipt = events[3]
                if change == "missing":
                    events.remove(receipt)
                elif change == "extra":
                    events.insert(3, receipt)
                elif change == "wrong_bird":
                    receipt["data"]["animal"] = "unrelated"
                elif change == "before":
                    receipt["data"]["before"] = 0
                elif change == "raw":
                    receipt["data"]["chickenLoad"] = 1
                elif change == "late":
                    events[3], events[4] = events[4], events[3]
                elif change == "premature":
                    events[2], events[3] = events[3], events[2]
                with self.assertRaises(RuntimeError):
                    lab.verify(*args)

    def test_scarce_rejects_any_batch_or_attack(self):
        self.assertEqual(lab.kit("packed"), dict(lab.kit("scarce"), oak_planks=3))
        self.assertEqual(lab.kit("scarce")["oak_planks"], 1)
        for event in trace("packed")[2][1:3]:
            args = trace("scarce")
            args[2].insert(1, event)
            with self.assertRaises(RuntimeError):
                lab.verify(*args)

    def test_packed_server_receipts_after_cancellation(self):
        for case, n in (("packed", 2), ("scarce", 1)):
            _, birds, events, load = trace(case)
            calls = []
            def call(tool, **kw):
                calls.append(tool)
                if tool == "agent.campaign_start":
                    self.assertEqual(kw, lab.GOAL)
                    return dict(active=True)
                if tool == "agent.campaign_status":
                    return dict(active=True, creativeSeen=False, respawns=0)
                if tool == "game.get_state":
                    # The first QA poll sees the post-cook inventory. Only
                    # the ordered native stack receipt proves a prior pickup.
                    return dict(cursor=len(events), inventory=[])
                if tool == "agent.wait":
                    return dict(events=events, epoch="trial", truncated=False)
                self.assertEqual(tool, "agent.campaign_cancel")
                return dict(active=False)

            def after(*args):
                self.assertEqual(calls[-1], "agent.campaign_cancel")

            with patch.object(lab, "setup", return_value=birds), patch.object(lab, "audit") as audit,                  patch.object(lab.mq, "ctl", return_value=dict(last=0)), patch.object(lab, "emit"),                  patch.object(lab.mq, "call", side_effect=call), patch.object(lab.time, "sleep"),                  patch.object(lab.field_lab, "session"), patch.object(lab, "verify_control") as survivor,                  patch.object(lab.field, "server_items", side_effect=after) as items,                  patch.object(lab, "require_test", side_effect=after) as score,                  patch.object(lab, "sample", side_effect=[dict(cursor=0, tick=1), dict(cursor=len(events), tick=9)]):
                result = lab.trial(None, "trial", lambda: False, case)
                self.assertIsNone(result["furnaceCraft"])
                self.assertEqual(result["cooked"], n)
                self.assertEqual(audit.call_count, 2)
                self.assertEqual(survivor.called, case == "scarce")
                for key, count in (("pb_drops", n-1), ("pb_kills", n-1), ("pb_place", 1),
                                   ("pb_break", 1), ("pb_craft", 0)):
                    score.assert_any_call(f"if score @s {key} matches {count}")
                items.assert_any_call("cooked_chicken", n)
                items.assert_any_call("chicken", 0)
                items.assert_any_call("oak_planks", n-1)
                items.assert_any_call("furnace", 1)

    def test_reject_unrelated_bird_missing_pickup_or_duplicates(self):
        for change in ("target", "repeat", "handoff", "late", "partial", "unseen"):
            with self.subTest(change=change):
                args = trace("flock")
                events, load = args[2:]
                if change == "target":
                    events[2]["data"]["targetId"] = 99
                if change == "repeat":
                    events[4]["data"]["targetId"] = 7
                if change == "handoff":
                    events[3]["data"]["next"] = {}
                if change == "late":
                    events[4], events[5] = events[5], events[4]
                if change == "partial":
                    load["raw"] = 2
                if change == "unseen":
                    load["cursor"] = events[-2]["id"]
                with self.assertRaises(RuntimeError):
                    lab.verify(*args)

    def test_reject_attacking_or_breaking_control(self):
        for t in ("combat_technique", "block_mined", "campaign_started", "world_left", "job_failed"):
            args = trace("blocked")
            args[2].insert(1, dict(type=t, id=1, data=dict(attack=True, targetId=9)))
            with self.assertRaises(RuntimeError):
                lab.verify(*args)

    def test_reject_multiple_jobs_and_stranded_furnace(self):
        for k, v in [("ownedStations", [1]), ("collectedOutput", 2), ("phase", "failed"),
                     ("placedByHelper", False), ("output", "minecraft:cooked_beef")]:
            args = trace("flock")
            args[2][-1]["data"][k] = v
            with self.assertRaises(RuntimeError):
                lab.verify(*args)
        args = trace("flock")
        args[2].append(args[2][-2])
        with self.assertRaises(RuntimeError):
            lab.verify(*args)

    def test_control_requires_exactly_one_survivor(self):
        for message in ("Test passed", "Test passed. Count: 2", "Test failed"):
            with patch.object(lab.field, "cmd", return_value=dict(chat=[message])), self.assertRaises(RuntimeError):
                lab.verify_control()
        with patch.object(lab.field, "cmd", return_value=dict(chat=["Test passed. Count: 1"])):
            lab.verify_control()

    def test_event_pagination_and_gaps(self):
        events = trace("flock")[2]
        pages = [dict(epoch="a", truncated=False, events=part) for part in (events[:3], events[3:])]
        loaded = []
        with patch.object(lab.mq, "call", side_effect=pages):
            self.assertEqual(lab.extend(loaded, "a", 0, len(events)), len(events))
        self.assertEqual(loaded, events)
        for page in [dict(pages[0], epoch="b"), dict(pages[0], truncated=True), pages[1]]:
            with patch.object(lab.mq, "call", return_value=page), self.assertRaises(RuntimeError):
                lab.extend([], "a", 0, len(events))


if __name__ == "__main__":
    unittest.main()
