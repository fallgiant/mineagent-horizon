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
    count = 3 if case == "flock" else 1
    if case == "flock":
        for index, bird in enumerate(birds, 1):
            add("mission_ended", next=dict(batchChicken=index))
            add("combat_technique", attack=True, targetId=bird)
    load = dict(cursor=len(events), raw=count)
    add("mission_step_started", tool=lab.field.CRAFT, arguments=dict(item="minecraft:furnace", count=1))
    add("mission_step_started", tool=lab.field.SMELT, arguments=dict(
        input=lab.RAW, output=lab.COOKED, count=count, privateFurnace=True, cleanupAfter=True))
    add("furnace_completed", requestedOutput=count, collectedOutput=count, input=lab.RAW,
        output=lab.COOKED, phase="cleaned", placedByHelper=True, ownedStations=[])
    return case, birds, events, load


class PoultryProof(unittest.TestCase):
    def test_funded_batch_and_control(self):
        for case, expected in [("flock", 3), ("blocked", 1)]:
            result = lab.verify(*trace(case))
            self.assertEqual(result["cooked"], expected)
            self.assertEqual(result["kills"], expected-1)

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
