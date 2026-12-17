"""Offline evidence checks. No client, server or generated world required."""
import unittest
from unittest.mock import patch

import nether_meal_lab as m


def evidence():
    events = []
    def record(kind, **data):
        events.append(dict(id=len(events)+1, type=kind, data=data))

    record("campaign_started")
    record("mission_step_started", tool="furnace.smelt", arguments=dict(input=m.RAW, output=m.COOKED,
           count=2, privateFurnace=True, cleanupAfter=True, netherChicken=True))
    record("furnace_started")
    record("furnace_completed", input=m.RAW, output=m.COOKED, station="minecraft:furnace",
           placedByHelper=True, ownedStations=[], phase="cleaned", position="1,112,0",
           requestedOutput=2, collectedOutput=2)
    record("ate", food=16)
    record("ate", food=20)
    rows = []
    for i in range(26):
        bag = m.START.copy() if not i else m.END.copy()
        if 1 <= i < 21:
            bag["furnace"] -= 1
        elif 21 <= i < 25:
            bag["cooked_chicken"] = 2 if i < 23 else 1
        rows.append(dict(dim=m.NETHER, tick=i*20, pos=m.ORIGIN.copy(), bag=bag,
                         station=dict(at=[1,112,0], lit=True) if 1 <= i < 21 else None,
                         cursor=0 if not i else 3 if i < 21 else 4 if i < 23 else 5 if i < 25 else 6,
                         food=10 if i < 23 else 16 if i < 25 else 20, hp=1.78 if i < 25 else 2.78))
    return rows, events


class MealProof(unittest.TestCase):
    def test_complete(self):
        proof = m.verify(*evidence())
        self.assertEqual((proof["litTicks"], proof["cooked"], proof["eaten"]), (380, 2, 2))

    def test_missing_receipts(self):
        for i in range(6):
            with self.subTest(i=i):
                rows, events = evidence()
                events[i]["type"] = "unrelated"
                with self.assertRaises(RuntimeError):
                    m.verify(rows, events)

    def test_wrong_batch(self):
        for i, key, value in [(1,"netherChicken",False), (1,"privateFurnace",False),
                              (3,"ownedStations",["a"]), (3,"collectedOutput",1),
                              (3,"placedByHelper",False), (3,"position","2,112,0"), (4,"food",10)]:
            with self.subTest(key=key):
                rows, events = evidence()
                data = events[i]["data"]
                data.get("arguments", data)[key] = value
                with self.assertRaises(RuntimeError):
                    m.verify(rows, events)

    def test_wrong_world_fuel_damage_or_desync(self):
        for i,key,value in [(0,"bag",dict(m.START, coal=1)), (0,"food",11),
                            (4,"dim",m.OVER), (6,"bag",dict(m.END, warped_planks=2)),
                            (4,"hp",1), (5,"tick",150), (-1,"hp",1.78), (-1,"cursor",7),
                            (-1,"bag",dict(m.END, furnace=1)), (-1,"food",16)]:
            with self.subTest(i=i,key=key):
                rows, events = evidence()
                rows[i][key] = value
                with self.assertRaises(RuntimeError):
                    m.verify(rows, events)

    def test_unlit_or_short_burn(self):
        rows, events = evidence()
        for row in rows[:10]:
            if row["station"]:
                row["station"]["lit"] = False
        with self.assertRaises(RuntimeError):
            m.verify(rows, events)

    def test_server_receipt_contract(self):
        trial = object.__new__(m.Meal)
        with patch.object(trial, "server") as server:
            trial.receipts(True)
            for name, count in [("nm_place",1), ("nm_break",1), ("nm_recover",1),
                                ("nm_eat",2), ("nm_raw",0), ("nm_damage",0)]:
                server.assert_any_call(f"execute if score @s {name} matches {count}", "Test passed")
            server.assert_any_call("execute if items entity @s container.* minecraft:furnace", "Test passed. Count: 2")
            server.assert_any_call("execute unless items entity @s container.* minecraft:stick", "Test passed")

    def test_play_blocks_commands_and_rejects_intervention(self):
        trial = object.__new__(m.Meal)
        trial.playing = True
        with self.assertRaises(RuntimeError):
            trial.server("difficulty")
        for key, data in [("events",dict(event="dimension")), ("events",dict(event="teleport")),
                          ("input-log",dict(origin="game",kind="command")),
                          ("input-log",dict(origin="user",kind="key"))]:
            with patch.object(m.mq, "ctl", return_value=dict(last=1, events=[dict(seq=1, **data)])):
                with self.assertRaises(RuntimeError):
                    m.audit({key:0}, [], itinerary=())


if __name__ == "__main__":
    unittest.main()
