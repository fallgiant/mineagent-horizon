"""Transition audit tests. No game or control socket required."""
import unittest
from unittest.mock import patch
import credits


class SurveyReceiptTests(unittest.TestCase):
    def test_mould_receipts_follow_interruptions_independently_of_campaign_phase(self):
        with patch.object(credits, "native") as native:
            for trace in (None, {"confirmed":True}, {"pending":True}, "stale"):
                self.assertEqual(credits.mould_telemetry({"speedcastTrace":trace}), {})
            trace = dict(confirmed=7, pending=True, suspended=False, interruptions=0, waterRecovered=False)
            sample = credits.mould_telemetry(dict(speedcastTrace=trace))
            trace.update(suspended=True, interruptions=1, unrelated="ignore")
            later = credits.mould_telemetry(dict(speedcastTrace=trace))
            self.assertNotEqual(sample, later)
            self.assertEqual(later["speedcastTrace"], dict(confirmed=7, pending=True, suspended=True,
                                                          interruptions=1, waterRecovered=False))
            native.assert_not_called()

    def test_optional_trace_is_emitted_once_per_observed_scan_without_calls(self):
        first = dict(sequence=1, tick=80, outcome="no_sampled_source", seeds=0)
        second = dict(sequence=3, tick=101, outcome="no_bank", totals={"no_bank":2})
        with patch.object(credits, "emit") as emit, patch.object(credits, "call") as call:
            key = None
            for trace in (None, {}, first, first, None, second):
                key = credits.survey_receipt(dict(lavaSurvey=trace), key)
            self.assertEqual(key, (101, 3))
            self.assertEqual([args.kwargs["trace"] for args in emit.call_args_list],[first,second])
            call.assert_not_called()


    def test_water_and_lava_can_have_the_same_tick_and_sequence(self):
        water = dict(sequence=1, tick=80, outcome="no_visible_source", seeds=8)
        lava = dict(sequence=1, tick=80, outcome="no_sampled_source", seeds=0)
        with patch.object(credits, "emit") as emit, patch.object(credits, "call") as call:
            wk = lk = None
            for state in ({}, dict(waterSurvey=water, lavaSurvey=lava), dict(waterSurvey=water)):
                wk = credits.survey_receipt(state, wk, "water")
                lk = credits.survey_receipt(state, lk)
            self.assertEqual([args.args[0] for args in emit.call_args_list], ["water_survey", "lava_survey"])
            self.assertEqual([args.kwargs["trace"] for args in emit.call_args_list], [water, lava])
            call.assert_not_called()


class BasaltTelemetryTests(unittest.TestCase):
    def test_shelf_diagnostics_keep_only_typed_probe_fields(self):
        with patch.object(credits, "native") as native:
            for value in (None, {}, {"tick": True, "reason": "not_ready"}, {"tick": 2}):
                self.assertEqual(credits.shelf_telemetry({"netherShelf": value}), {})
            trace = dict(tick=77, reason="bend_started", visits=2, pending=True, nextPhase=0)
            campaign = dict(netherShelf=dict(trace, origin=[1, 2, 3], route=[[0, 1, 2]]))
            self.assertEqual(credits.shelf_telemetry(campaign), dict(netherShelf=trace))
            native.assert_not_called()

    def test_no_new_events_probes_or_location_fields(self):
        trace = dict(apron=True, height=8, maxRise=6, shoreAttempts=11, reason="no_shore",
                     attempts=0, pathLength=0, offset=1, retreat=False, reached=False, repeats=5)
        with patch.object(credits, "emit") as emit, patch.object(credits, "native") as native, \
                patch.object(credits, "control") as control:
            for value in (None, {}, [], {"position": [0, 0, 0]}, {"height": [1, 2, 3]}):
                self.assertEqual(credits.basalt_telemetry({"basaltCrossing": value}), {})
            self.assertEqual(credits.basalt_telemetry({}), {})
            campaign = dict(basaltCrossing=dict(trace, route=[[1, 2, 3]], x=234))
            self.assertEqual(credits.basalt_telemetry(campaign), dict(basaltCrossing=trace))
            campaign["basaltCrossing"]["attempts"] = 3
            self.assertEqual(credits.basalt_telemetry(campaign)["basaltCrossing"]["attempts"], 3)
            emit.assert_not_called()
            control.assert_not_called()
            native.assert_not_called()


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


class PickTelemetryTests(unittest.TestCase):
    pick = "minecraft:stone_pickaxe"
    job = dict(tool="crafting.craft", id="job-12")
    result = dict(job, arguments=dict(item=pick), state="completed")

    def state(self, *slots, crafting=False):
        return dict(selected=0, inventory=[dict(item=self.pick, slot=i, count=1) for i in slots],
                    job=self.job if crafting else None)

    def menu(self, *uses):
        return dict(slots=[dict(known=True, inventorySlot=i, item=self.pick, durabilityLeft=n)
                           for i, n in enumerate(uses)])

    def test_sparse_reads_and_no_credit_for_recovered_tools(self):
        picks = credits.PickTelemetry()
        with patch.object(credits, "call", return_value=self.menu(131)) as read:
            self.assertEqual(picks.sample(self.state(), 0), {})
            self.assertEqual(picks.sample({}, 1), {})
            read.assert_not_called()
            result = picks.sample(self.state(0), 2)["pickaxes"]
            self.assertEqual(result["gains"], {"stone_pickaxe": 1})
            self.assertEqual(result["confirmedCrafts"], {})
            self.assertTrue(result["tools"][0]["selected"])
            self.assertEqual(picks.sample(self.state(0), 61), {})
            read.assert_called_once_with("inventory.get", instance=credits.INSTANCE, timeout=1)
            self.assertIn("pickaxes", picks.sample(self.state(0), 62))
            self.assertEqual(picks.sample(self.state(), 63)["pickaxes"]["tools"], [])
            self.assertEqual(read.call_count, 2)

    def test_classify_only_confirmed_matching_gains(self):
        for uses, reason in [(3, "worn_replacement"), (4, "usable_overlap"), (None, "uncertain")]:
            with self.subTest(uses=uses), patch.object(
                    credits, "call", side_effect=[self.menu(uses), self.menu(uses, 131), self.result,
                                                  self.menu(uses, 131, 131)]) as read:
                picks = credits.PickTelemetry()
                baseline = picks.sample(self.state(0, crafting=True), 0)["pickaxes"]
                self.assertEqual(baseline["gains"], {})
                result = picks.sample(self.state(0, 1), 1)["pickaxes"]
                self.assertEqual(result["completedCraft"]["category"], reason)
                self.assertEqual(result["confirmedCrafts"], {reason: 1})
                self.assertEqual(read.call_args.args, ("agent.job_get",))
                self.assertEqual(read.call_args.kwargs["id"], "job-12")
                again = picks.sample(self.state(0, 1, 2, crafting=True), 3)["pickaxes"]
                self.assertNotIn("completedCraft", again)
                self.assertEqual(again["confirmedCrafts"], {reason: 1})

    def test_mission_job_finishes_between_reads(self):
        picks = credits.PickTelemetry()
        picks.sample(self.state(), 0)
        mission = dict(job=self.job["id"], next=dict(tool="crafting.craft"))
        with patch.object(credits, "call", side_effect=[self.menu(131), self.result]):
            result = picks.sample(self.state(0), 1, mission)["pickaxes"]
        self.assertEqual(result["confirmedCrafts"], {"no_usable_spare": 1})

    def test_stale_failed_unrelated_or_incomplete_jobs(self):
        for reply in [dict(self.result, state="failed"), dict(self.result, id="other"),
                      dict(self.result, arguments={"item": "iron_pickaxe"}), {}, TimeoutError()]:
            picks = credits.PickTelemetry()
            with patch.object(credits, "call", side_effect=[self.menu(131), reply]):
                picks.sample(self.state(crafting=True), 0)
                result = picks.sample(self.state(0), 1)["pickaxes"]
                self.assertEqual(result["confirmedCrafts"], {})
        with patch.object(credits, "call", return_value=self.menu(131)) as read:
            picks = credits.PickTelemetry()
            picks.sample(self.state(crafting=True), 0)
            picks.sample(self.state(0), 61)
            self.assertEqual(read.call_count, 1)

    def test_unknown_wear_and_offhand_are_visible(self):
        wrong = self.menu(131)
        wrong["slots"][0]["item"] = "minecraft:iron_pickaxe"
        for reply in [wrong, {"error": "offline"}, TimeoutError()]:
            with patch.object(credits, "call", side_effect=[reply]):
                result = credits.PickTelemetry().sample(self.state(0, 40), 0)["pickaxes"]
                self.assertEqual([t["status"] for t in result["tools"]], ["unknown", "equipment"])
                self.assertIsNone(result["tools"][0]["durabilityLeft"])


class TransitionTests(unittest.TestCase):
    state = dict(world="fresh", gamemode="survival", player={"health":20})
    status = dict(creative=False, server=dict(address="local", players=["bot"], name="bot"))
    bridge = dict(instance=credits.INSTANCE, epoch="same", inWorld=True)

    def test_load_gap_waits_for_actual_player(self):
        with patch.object(credits, "control", side_effect=[dict(self.state,player=None),self.status,
                          self.state,self.status]), patch.object(credits, "native", side_effect=[
                          dict(self.bridge,inWorld=False),self.bridge]):
            self.assertEqual(credits.guard("fresh","same"),self.state)

    def test_guard_attaches_only_valid_timing_from_the_same_observation(self):
        bridge = dict(self.bridge, adapter=dict(brainUs=90, peakTickUs=6800, tickUs=-2,
                                              peakBrainUs=True, held="jump", fullbright=True))
        with patch.object(credits,"control",side_effect=[self.state,self.status]), patch.object(
            credits,"native",return_value=bridge) as native:
            result = credits.guard("fresh","same")
            native.assert_called_once_with("mineagent.bridge_status")
            self.assertEqual(result["agentTimingUs"], dict(brainUs=90, peakTickUs=6800))
            self.assertNotIn("agentTimingUs",self.state)
            self.assertIs(result["fullbright"], True)
            self.assertNotIn("fullbright", self.state)

    def test_peak_context_propagates_only_with_matching_metrics(self):
        row = dict(sequence=1,tick=12,snapshotUs=100,brainUs=58000,tickUs=59000)
        detail = dict(completedTicks=4,ticksOver50ms=1,peakSnapshotSequence=1,peakBrainSequence=1,
                      peakTickSequence=1,lastOver50msSequence=1,contexts=[row])
        for observed in (59000,60000):
            adapter = dict(peakSnapshotUs=100,peakBrainUs=58000,peakTickUs=observed,
                           snapshotUs=5,brainUs=6,tickUs=20,timingDetail=detail)
            with patch.object(credits,"control",side_effect=[self.state,self.status]), patch.object(
                credits,"native",return_value=dict(self.bridge,adapter=adapter)):
                result=credits.guard("fresh","same")
                self.assertEqual(result["agentTimingUs"]["peakTickUs"],observed)
                self.assertEqual(result.get("agentTimingDetail"),detail if observed==59000 else None)
                self.assertNotIn("agentTimingDetail",self.state)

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
