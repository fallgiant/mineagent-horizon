"""Transition audit tests. No game or control socket required."""
import unittest
from unittest.mock import patch
import credits


class ForageTelemetryTests(unittest.TestCase):
    def test_missing_snapshot_is_not_empty(self):
        self.assertEqual(credits.forage_telemetry({}),
                         dict(freeSlots=None, entitySampleSize=None, foodAnimals=None))
        self.assertEqual(credits.forage_telemetry(dict(inventory=[], entities=[])),
                         dict(freeSlots=36, entitySampleSize=0, foodAnimals={}))

    def test_storage_excludes_equipment_and_counts_stacks_once(self):
        stacks = [dict(slot=i, count=64) for i in range(41)]
        self.assertEqual(credits.forage_telemetry(dict(inventory=stacks))["freeSlots"], 0)
        stacks.pop(8)
        self.assertEqual(credits.forage_telemetry(dict(inventory=stacks))["freeSlots"], 1)

    def test_sample_retains_excluded_animals(self):
        cow = dict(type="minecraft:cow", name="Cow", uuid="a", health=10, distance=2)
        sample = [dict(cow, type="minecraft:zombie", hostile=True), cow,
                  dict(cow, name="Bessie", distance=3), dict(cow, health=0, distance=4),
                  dict(cow, type="pig", name=None, distance=5, uuid="")]
        result = credits.forage_telemetry(dict(entities=sample))
        self.assertEqual(result["entitySampleSize"], 5)
        self.assertEqual(result["foodAnimals"], {
            "cow": dict(count=3, nearest=2, visiblyExcluded=2),
            "pig": dict(count=1, nearest=5, visiblyExcluded=1),
        })


class TransitionTests(unittest.TestCase):
    state = dict(world="fresh", gamemode="survival", player={"health":20})
    status = dict(creative=False, server=dict(address="local", players=["bot"], name="bot"))
    bridge = dict(instance=credits.INSTANCE, epoch="same", inWorld=True)

    def test_load_gap_waits_for_actual_player(self):
        with patch.object(credits, "control", side_effect=[dict(self.state,player=None),self.status,
                          self.state,self.status]), patch.object(credits, "native", side_effect=[
                          dict(self.bridge,inWorld=False),self.bridge]):
            self.assertEqual(credits.guard("fresh","same"),self.state)

    def test_no_client_or_server_change_during_gap(self):
        for state,status,bridge in [
            (dict(self.state,world="other"),self.status,self.bridge),
            (dict(self.state,gamemode="creative"),self.status,self.bridge),
            (self.state,dict(self.status,creative=True),self.bridge),
            (self.state,dict(self.status,server=dict(self.status["server"],players=["bot","visitor"])),self.bridge),
            (self.state,self.status,dict(self.bridge,epoch="different")),
        ]:
            with self.subTest(state=state,status=status,bridge=bridge), patch.object(
                credits,"control",side_effect=[dict(self.state,player=None),self.status,state,status]
            ),patch.object(credits,"native",side_effect=[dict(self.bridge,inWorld=False),bridge]):
                with self.assertRaises(RuntimeError):
                    credits.guard("fresh","same")

    def test_player_never_returns(self):
        with patch.object(credits,"control",side_effect=[dict(self.state,player=None),self.status]), \
                patch.object(credits,"native",return_value=self.bridge), \
                patch.object(credits.time,"monotonic",side_effect=[0,13]):
            with self.assertRaisesRegex(RuntimeError,"did not load"):
                credits.guard("fresh","same")


if __name__=="__main__":
    unittest.main()
