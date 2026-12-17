"""Synthetic audit records only. No game interaction."""
import json
from pathlib import Path
import tempfile
import unittest
import credits_report as report


class Evidence(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name)/"audit.jsonl"
        self.events = [
            dict(event="launch", instance="mineagent-credits-1", version="build"),
            dict(event="creating", seed="11", recovery=True),
            dict(event="spawn", world="fresh", inventoryStacks=0, dragonKilled=False, seenCredits=False, playerFile="a"),
            dict(event="campaign", seconds=30, inventory={"minecraft:shield": 1}),
            dict(event="death"),
            dict(event="dimension", dimension=report.credits.END),
            dict(event="credits", world="fresh", seed="11", ok=True, screen="win",
                 dragonKilled=True, seenCredits=True, playerFile="a"),
            dict(event="shutdown", exitCode=0),
        ]

    def read(self, events):
        self.path.write_text("".join(json.dumps(r)+"\n" for r in events))
        return report.summarize(self.path)

    def test_complete(self):
        r = self.read(self.events)
        self.assertEqual((r["result"],r["deaths"],r["milestones"]["shield"]),("credits",1,30))

    def test_first_obsidian_and_frame_stock_are_distinct(self):
        def bag(t, n):
            return dict(event="campaign", seconds=t, inventory={
                "minecraft:diamond_pickaxe":1,"minecraft:obsidian":n})
        events = self.events[:4]+[bag(45,1),bag(65,8)]
        self.assertNotIn("ten_obsidian",self.read(events)["milestones"])
        row = self.read(events+[bag(90,10),bag(100,11),bag(105,0)])
        self.assertEqual(row["result"],"unfinished")
        self.assertEqual(row["milestones"]["diamond_pickaxe"],45)
        self.assertEqual(row["milestones"]["obsidian"],45)
        self.assertEqual(row["milestones"]["ten_obsidian"],90)

    def test_missing_events_and_changed_players(self):
        for index in (1,2,5,6,7):
            self.assertNotEqual(self.read(self.events[:index]+self.events[index+1:])["result"],"credits")
        for key,value in [("world","other"),("seed","12"),("screen","title"),("seenCredits",False),
                          ("playerFile","b"),("dragonKilled",False)]:
            copy = self.events.copy()
            copy[-2] = {**copy[-2], key:value}
            self.assertNotEqual(self.read(copy)["result"],"credits")

    def test_audit_failure_after_shutdown_wins(self):
        r = self.read(self.events+[dict(event="failed", reason="input audit")])
        self.assertEqual(r["result"],"failed")
