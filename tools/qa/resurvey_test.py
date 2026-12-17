"""Offline fixtures for the fresh-run survey gate."""
import json
from pathlib import Path
import tempfile
import unittest

import resurvey


def series(seed=42, block="gravel", count=8):
    events = [dict(event="series"), dict(event="launch", version="test"),
              dict(event="creating", seed=str(seed)),
              dict(event="spawn", commands=False, bonusChest=False, inventoryStacks=0,
                   seenCredits=False, dragonKilled=False)]
    for i in range(count):
        events.append(dict(event="campaign", seconds=i * 10, dimension="overworld",
                           respawns=0, steps=2*i, attempts=i, phase="exploring",
                           strategy="surface_forage", destination=[i, 67, 0],
                           lastNext=dict(kind="scout", lookFor=[block], nearbyMatches=i),
                           inventory={"dirt": 10+i}))
    return events


def analyze(events, **settings):
    return resurvey.analyze(map(json.dumps, events), **settings)


class Resurvey(unittest.TestCase):
    def test_attempts_steps_and_unrelated_loot_do_not_hide_stalls(self):
        events = series()
        events[7]["strategy"] = "survey_gravel_valley"
        events[8]["inventory"]["minecraft:bread"] = 1
        stall, = analyze(events)["stalls"]
        self.assertEqual((stall["legs"], stall["seconds"], stall["endSteps"]), (8, 70, 14))
        self.assertEqual(stall["maxNearbyMatches"], 7)
        self.assertEqual(stall["strategies"]["surface_forage"], 7)

    def test_stale_destination_outside_navigation_and_same_leg_ticks(self):
        events = series()
        for e in events[4:]:
            e.update(attempts=1, destination=[0, 67, 0])
        events[-1].update(phase="smelting", attempts=2)
        report = analyze(events)
        self.assertEqual(report["legs"], 1)
        self.assertFalse(report["stalls"])

    def test_inventory_and_alternative_food_receipts_split_spans(self):
        for gain in ("minecraft:flint", "gravel", "bread", "minecraft:cooked_beef"):
            events = series()
            if gain.endswith(("bread", "beef")):
                for e in events[4:]:
                    e["lastNext"] = dict(kind="forage", lookFor=["carrots", "hay_block"])
            events[8]["inventory"][gain] = 1
            report = analyze(events)
            self.assertEqual(report["gains"], 1)
            self.assertFalse(report["stalls"])

    def test_only_new_matching_pins_reset_the_window(self):
        events = series(count=12)
        for e in events[7:]:
            e["next"] = dict(kind="gather", arguments=dict(blocks=["minecraft:gravel"]),
                             observedAt=[3, 64, 4])
        report = analyze(events)
        self.assertEqual(report["discoveries"], 1)
        self.assertEqual(report["stalls"][0]["legs"], 9)
        events[-1]["next"]["arguments"]["blocks"] = ["stone"]
        events[-1]["next"]["observedAt"] = [8, 64, 2]
        self.assertEqual(analyze(events)["discoveries"], 1)

    def test_casting_site_needs_a_pin_and_stance(self):
        events = series(block="lava")
        events[7]["next"] = dict(kind="cast_obsidian", observedAt=[1, 2, 3])
        self.assertTrue(analyze(events)["stalls"])
        events[7]["next"]["stand"] = [2, 3, 3]
        self.assertFalse(analyze(events)["stalls"])

    def test_death_dimension_and_sampling_breaks(self):
        for update in (dict(respawns=1), dict(dimension="nether"), dict(seconds=160)):
            events = series()
            events[-1].update(update)
            self.assertFalse(analyze(events)["stalls"])
        events = series()
        events.insert(7, dict(event="death"))
        self.assertFalse(analyze(events)["stalls"])

    def test_unsafe_and_malformed_logs_are_rejected(self):
        for index, update in ((1, dict(event="resume_launch")), (3, dict(commands=True)),
                              (3, dict(inventoryStacks=1)), (6, dict(seconds=-1)),
                              (7, dict(inventory=None)), (7, dict(lastNext={})),
                              (7, dict(destination=None)), (7, dict(seconds=float("nan")))):
            events = series()
            events[index].update(update)
            with self.assertRaises(ValueError):
                analyze(events)

    def test_duplicate_files_do_not_count_as_distinct_seeds(self):
        with tempfile.TemporaryDirectory() as root:
            a, b = Path(root)/"a", Path(root)/"b"
            for i, path in enumerate([a, b]):
                path.write_text("\n".join(map(json.dumps, series(seed=i))))
            report, code = resurvey.summarize([a, a])
            self.assertEqual(code, 1)
            self.assertFalse(report["repeatedAcrossSeeds"])
            report, code = resurvey.summarize([a, a, b])
            self.assertEqual(report["repeatedAcrossSeeds"], {"gravel": 2})
            self.assertEqual(resurvey.summarize([a], seconds=100)[1], 0)
            b.write_text("corrupt")
            self.assertEqual(resurvey.summarize([a, b])[1], 2)
