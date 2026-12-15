"""Offline low-health evidence checks. No game access."""
import unittest
from unittest.mock import Mock, patch

import emergency_food_lab as lab


def example():
    sheep = dict(id=7, uuid="wild", type="minecraft:sheep", health=8, distance=2,
                 player=False, hostile=False)
    start = dict(tick=100, pos=[lab.X, lab.Y, lab.Z], hp=5.3999996, food=10,
                 inventory=lab.KIT.copy(), living=[sheep], cursor=3)
    pickup = dict(start, tick=112, inventory=dict(lab.KIT, mutton=1, white_wool=1),
                  living=[], cursor=5)
    finish = dict(pickup, tick=128, food=12, inventory=dict(lab.KIT, white_wool=1))
    events = [dict(id=4, type="combat_technique", data=dict(attack=True, targetId=7)),
              dict(id=5, type="target_defeated", data=dict(target=dict(sheep, health=0)))]
    return [start, pickup, finish], dict(epoch="local", truncated=False, cursor=5, events=events)


class Evidence(unittest.TestCase):
    def test_distinct_pickup_then_gain(self):
        rows, page = example()
        result = lab.verify(rows, page, "local")
        self.assertEqual(result["foodAfter"], 12)
        self.assertEqual(result["pickupTick"], 112)

    def test_refuses_aided_or_interrupted_starts(self):
        for change in (dict(food=11), dict(hp=6), dict(inventory=dict(lab.KIT, mutton=1)),
                       dict(living=[])):
            rows, page = example()
            rows[0].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify(rows, page, "local")
        for change in (dict(truncated=True), dict(epoch="other"), dict(cursor=6)):
            rows, page = example()
            with self.assertRaises(RuntimeError):
                lab.verify(rows, dict(page, **change), "local")

    def test_rejects_missing_inventory_or_gain_and_other_targets(self):
        for index, change in ((1, dict(inventory=lab.KIT)), (2, dict(food=10)),
                              (2, dict(hp=3)), (2, dict(tick=199)),
                              (1, dict(living=[dict(id=7, uuid="another")])),
                              (2, dict(inventory=dict(lab.KIT, mutton=1)))):
            rows, page = example()
            rows[index].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify(rows, page, "local")
        for index, data in ((0, dict(attack=True, targetId=8)), (0, dict(attack=False)),
                            (1, dict(target=dict(uuid="another", id=7, health=0)))):
            rows, page = example()
            page["events"][index]["data"] = data
            with self.assertRaises(RuntimeError):
                lab.verify(rows, page, "local")

    def test_no_fixture_commands_while_campaign_active_and_server_can_reject(self):
        for denied in (None, "qa_dealt", "qa_meals", "qa_sheep"):
            rows, page = example()
            rows.insert(-1, dict(rows[1], tick=126, food=12))
            active = False
            commands = []

            def native(tool, **kwargs):
                nonlocal active
                if tool == "agent.campaign_start":
                    active = True
                elif tool == "agent.campaign_cancel":
                    active = False
                else:
                    self.assertEqual(tool, "agent.wait")
                    self.assertFalse(active)
                    return page
                return dict(active=active)

            def command(text):
                self.assertFalse(active)
                commands.append(text)
                if denied and denied in text:
                    return dict(chat=["Test failed"])
                return dict(chat=["Test passed"])

            with patch.object(lab, "prepare"), patch.object(lab, "emit"), \
                    patch.object(lab, "observe", side_effect=rows), \
                    patch.object(lab.field_lab, "session"), patch.object(lab.mq, "call", side_effect=native), \
                    patch.object(lab.field, "cmd", side_effect=command), patch.object(lab.field, "server_items"), \
                    patch.object(lab, "server_food"):
                if denied:
                    with self.assertRaises(RuntimeError):
                        lab.trial(Mock(), "local", lambda: False)
                else:
                    self.assertEqual(lab.trial(Mock(), "local", lambda: False)["serverMeals"], 1)
                    self.assertEqual(len(commands), 3)


if __name__ == "__main__":
    unittest.main()
