"""Offline synthetic evidence only. No game or server."""
from copy import deepcopy
import unittest
from unittest.mock import Mock, patch

from boat_lab_test import records, sample
import ocean_entry as ocean

STOP = [49.5, 31, 0.5]


def foot(t, player):
    return dict(sample(t, 0, True), player=player, health=20, air=300, hazard=False, onGround=True,
                inWater=False, occupied=[], masonry=[dict(pos=[x,30,0], block="stone_bricks") for x in (48,49,50)])


def log():
    base = records("supplied")
    rows = base[:7]
    rows[0].update(kit=ocean.Ocean.kit, **ocean.Ocean.header)
    journey = ocean.Journey([32,0])
    for row in base[8:12] + [foot(6, [31,63,0]), foot(7,[31,63,0]), foot(30, STOP), foot(31,STOP)]:
        row.update(event="ocean", health=20, air=300, hazard=False, onGround=row["vehicle"] is None)
        journey.observe(row)
        rows.append(dict(row, milestones=dict(journey.milestones)))
    rows += [dict(foot(t,STOP), event="hold", observed=STOP, tick=20*t) for t in range(32,38)]
    rows += [dict(base[-6], player=STOP, remaining=ocean.eye.remaining(STOP,[32,0]))]
    rows += [dict(event="membership", command=text, chat=["Test passed"], player=STOP)
             for text in ocean.CHECKS]
    rows += base[-4:]
    return deepcopy(rows)


class Tests(unittest.TestCase):
    def test_armor_requires_separate_header_kit_and_exact_receipts(self):
        rows = log()
        rows[0].update(kit=ocean.ArmoredOcean.kit, **ocean.ArmoredOcean.header)
        rows.insert(1, dict(event="equipped", slots={slot: item for slot, (_, item)
                                                    in ocean.ArmoredOcean.gear.items()}))
        score = ocean.audit_result(rows)
        self.assertEqual(score["case"], "ocean_entry_armored")
        self.assertFalse(score["creditsEligible"])
        for op in ("label", "absent", "shield", "kit", "missing_hold"):
            changed = deepcopy(rows)
            if op == "label":
                changed[0].update(ocean.Ocean.header)
            elif op == "absent":
                changed.pop(1)
            elif op == "shield":
                changed[1]["slots"].pop("weapon.offhand")
            elif op == "kit":
                changed[0]["kit"] = ocean.Ocean.kit
            else:
                changed.pop(next(i for i,r in enumerate(changed) if r["event"] == "hold"))
            with self.subTest(op=op), self.assertRaises(RuntimeError):
                ocean.audit_result(changed)

    def test_armor_requires_server_and_local_equipment(self):
        for fault in ("none", "server", "client"):
            t = ocean.ArmoredOcean(Mock(), None, 1)
            t.guard = Mock()
            t.control = Mock(return_value=dict(chat=[] if fault=="server" else ["Test passed. Count: 1"]))
            items = [dict(slot=i,item=item,count=n) for i,(item,n) in enumerate(ocean.Ocean.kit.items())]
            items.extend(dict(slot=i,item=item,count=1) for i,item in t.gear.values())
            if fault=="client":
                items[-1]["slot"] = 7
            t.native = Mock(return_value=dict(inventory=items))
            with patch.object(ocean.eye.Trial,"setup") as base, patch.object(ocean.eye,"emit") as emit:
                if fault == "none":
                    t.setup()
                    emit.assert_called_once()
                else:
                    with self.assertRaises(RuntimeError):
                        t.setup()
                    emit.assert_not_called()
                base.assert_called_once_with(initial_kit=ocean.Ocean.kit)

    def test_interruption_event_is_identified_without_player_data(self):
        trial = ocean.Ocean(Mock(), None, 1)
        for event in ("user-input", "teleport", "dimension", "death", "world"):
            trial.control = Mock(return_value=dict(events=[dict(seq=4, event=event, name="private")]))
            with self.assertRaisesRegex(RuntimeError, f"Interrupted trial by {event} at sequence 4$"):
                trial.audit({"events": 3})

    def test_ocean_sample_copies_only_diagnostics_without_extra_calls(self):
        trial = ocean.Ocean(Mock(), None, 1)
        trial.epoch = "test"
        state = dict(instance=ocean.eye.NAME, inWorld=True, dead=False, creative=False,
                     dimension=ocean.eye.OVERWORLD, health=20, position=[10, 63, 1],
                     onGround=True, air=300, navigation="moving")
        diag = dict(surface=63, entrance=[1, 63, 2], pending=[2, 62, 2], cuts=1)
        status = dict(active=True, stronghold=dict(ocean=diag, shots=["excluded"]),
                      retreat=dict(state="moving", replans=2, unrelated="excluded"))
        state.update(entities=[dict(id=77, type="skeleton", hostile=True, name="private", uuid="opaque"),
                               dict(id=88, hostile=True, player=True)], blocking=True)
        bridge = dict(instance=ocean.eye.NAME, epoch=trial.epoch, inWorld=True,
                      adapter=dict(motion="water=false lava=false fire=false", vehicleObserved=True,
                                   vehicle=None, vehicleId=None, vehicleYaw=None))
        trial.native = Mock(side_effect=[state, status, bridge, state, dict(active=True), bridge])
        row = trial.sample(True)
        self.assertEqual(row["stronghold"], dict(ocean=diag))
        self.assertEqual(row["defense"]["mobs"], [dict(id=77, type="skeleton")])
        self.assertEqual(row["defense"]["sampleSize"], 2)
        self.assertEqual(row["defense"]["retreat"], dict(state="moving", replans=2))
        self.assertTrue(row["defense"]["blocking"])
        self.assertNotIn("stronghold", trial.sample(True))
        self.assertEqual(trial.native.call_count, 6)

    def test_bank_warnings_do_not_restart_on_retries_or_count_unreached_cuts(self):
        watch = ocean.BankWatch()
        def sample_at(t, phase, p=(-2.2, 63, 4), **diag):
            row = dict(foot(t, p), phase=phase, stronghold=dict(ocean=diag))
            return [w["reason"] for w in watch.observe(row, None if t < 10 else {})]
        self.assertEqual(sample_at(2, "exploring"), [])
        for t, phase in [(10, "exploring"), (11, "mission"), (12, "exploring"),
                         (13, "exploring"), (14, "mission")]:
            self.assertEqual(sample_at(t, phase), [])
        self.assertEqual(sample_at(15, "exploring"), ["repeated_bank_approach"])
        self.assertEqual(sample_at(23, "endgame", cuts=1, pending=[-3, 62, 4]), [])
        self.assertEqual(sample_at(25, "mission", cuts=1, pending=[-3, 62, 4],
                                   interruptions=2), ["no_cut_progress"])
        self.assertEqual(sample_at(26, "mission", cuts=1, pending=[-3, 62, 4]), [])
        self.assertEqual(sample_at(27, "endgame", [-2.2, 62, 4], cuts=1, pending=[-3, 62, 4]), [])
        self.assertEqual(sample_at(40, "endgame", cuts=2, pending=[-2, 61, 4]), [])
        self.assertEqual(sample_at(42, "mission", cuts=2, pending=[-2, 61, 4]), ["no_cut_progress"])
        self.assertEqual(sample_at(70, "endgame", cuts=2, roomSearch=1), [])

    def test_native_setbacks_warn_and_diagnostics_have_no_score_effect(self):
        row = dict(foot(10, [13, 63, 2]), stronghold=dict(ocean=dict(setbacks=2)))
        warning = ocean.BankWatch().observe(row, {})
        self.assertEqual(warning[0]["reason"], "repeated_bank_approach")
        rows = log()
        score = ocean.audit_result(rows)
        for r in rows[7:-10]:
            r.update(stronghold=row["stronghold"], bankWarnings=warning)
        self.assertEqual(ocean.audit_result(rows), score)
        rows[-17]["masonry"] = []
        with self.assertRaises(RuntimeError):
            ocean.audit_result(rows)

    def test_offset_room_not_surface_radius(self):
        score = ocean.audit_result(log())
        self.assertEqual(score["entrySeconds"],31)
        self.assertEqual(score["milestones"],dict(surfaceArrival=6,dismounted=7,belowSea=31))
        self.assertEqual(score["survivedSeconds"],5)
        self.assertEqual(score["crossing"]["blocks"],12)
        with self.assertRaises(RuntimeError):
            ocean.eye.Trial(Mock(), None, 1).validate_stop([32,0], STOP)

    def test_tunnel_does_not_require_sailing_over_the_prediction(self):
        rows = log()
        for r in rows[7:-16]:
            r["milestones"].pop("surfaceArrival",None)
            if r["elapsed"] in (6,7):
                r["player"]=[50,63,0]
        self.assertNotIn("surfaceArrival",ocean.audit_result(rows)["milestones"])

    def test_bank_work_uses_floored_cells_and_never_scores_as_a_room(self):
        for x, z, expected in [(-128, 0, 160), (-128.01, 0, 161), (122, 90, 180)]:
            rows = log()
            for row in rows[7:-16]:
                row["milestones"].pop("surfaceArrival", None)
                if row["elapsed"] in (6, 7):
                    row["player"] = [x, 63, z]
                if ocean.eye.remaining([x, 63, z], [32, 0]) > 128:
                    if row["elapsed"] >= 31:
                        row["milestones"]["dismounted"] = 31
                    else:
                        row["milestones"].pop("dismounted", None)
            self.assertEqual(ocean.bank_steps([x,63,z], [32,0]), expected)
            score = ocean.audit_result(rows)
            self.assertIs(score["supplied"], True)
            self.assertIs(score["creditsEligible"], False)
            self.assertEqual(score["entrySeconds"], 31)
            if expected <= 160:
                self.assertEqual(score["dryBank"], dict(elapsed=7, player=[x,63,z], cardinalSteps=160))
            else:
                self.assertIsNone(score["dryBank"])
            with self.assertRaises(RuntimeError):
                ocean.audit_result(rows[:13])

    def test_bank_evidence_is_recomputed_for_legacy_and_new_logs(self):
        rows = log()
        bank = ocean.audit_result(rows)["dryBank"]
        for row in rows[7:-16]:
            row["dryBank"] = bank if row["elapsed"] >= 7 else None
        self.assertEqual(ocean.audit_result(rows)["dryBank"], bank)
        rows[-17]["dryBank"] = dict(bank, cardinalSteps=160)
        with self.assertRaises(RuntimeError):
            ocean.audit_result(rows)

    def test_malformed_policy_and_contradictory_hold_fail(self):
        for index, fields in [
                (0, dict(supplied=1)), (0, dict(creditsEligible=0)), (0, dict(seconds=float("inf"))),
                (0, dict(kit=dict(ocean.Ocean.kit, oak_boat=True))),
                (0, dict(campaign=dict(ocean.Ocean.policy, freshWorld=1))),
                (0, dict(version="")), (0, dict(seed="0")), (-16, dict(health=21)),
                (-16, dict(vehicleYaw=30)), (-15, dict(boat=dict(active=True))),
                (-15, dict(elapsed=32)), (-14, dict(health=float("inf"))),
                (-13, dict(masonry=foot(0,STOP)["masonry"]*2))]:
            rows = log()
            rows[index].update(fields)
            with self.subTest(index=index,fields=fields), self.assertRaises(RuntimeError):
                ocean.audit_result(rows)

    def test_incomplete_misleading_or_unhealthy_entry_fails(self):
        for index, changes in [(0,dict(kit=ocean.eye.KIT)),(7,dict(vehicleObserved=False)),
                (-17,dict(player=[49,63,0])),(-17,dict(masonry=[])),(-17,dict(inWater=True)),
                (-17,dict(air=5)),(-17,dict(vehicleId=2)),(-16,dict(onGround=False)),
                (-15,dict(health=0)),(-14,dict(hazard=True)),(-13,dict(observed=[0,0,0])),
                (-12,dict(elapsed=31)),(-14,dict(tick=660)),(-11,dict(vehicleObserved=False)),(-10,dict(remaining=0)),
                (-6,dict(command="locate structure minecraft:stronghold")),
                (-6,dict(chat=["Test failed"])),(-5,dict(chat=["Test failed"])),
                (-5,dict(player=[12,13,14])),(-2,dict(exitCode=1))]:
            rows=log()
            rows[index].update(changes)
            with self.subTest(index=index,changes=changes), self.assertRaises(RuntimeError):
                ocean.audit_result(rows)
        for i in (-17,-16,-10,-6,-5,-2):
            rows=log()
            rows.pop(i)
            with self.assertRaises(RuntimeError):
                ocean.audit_result(rows)

    def supply(self, *screens):
        trial = ocean.Ocean(Mock(), None, 1)
        trial.control = Mock(side_effect=AssertionError("Unexpected control input"))
        trial.audit = Mock()
        trial.guard = Mock(side_effect=[dict(screen=screen, gamemode="survival", paused=False,
            player=dict(position=STOP, health=20, flying=False)) for screen in screens])
        trial.native = Mock(return_value=dict(active=True, creativeSeen=False, respawns=0,
            phase="boat_supply", lastResult=dict(action="crafting.craft")))
        return trial

    def test_supply_transition_rechecks_play_and_trace(self):
        trial = self.supply("inventory", "container", "playing")
        cursors = {"input-log": 1}
        with patch.object(ocean.time, "sleep"), patch.object(ocean.time, "monotonic", return_value=0):
            self.assertEqual(trial.wait_playing(60,cursors), ["inventory","container"])
        self.assertEqual(trial.audit.call_count, 3)
        self.assertTrue(all(c.args == (cursors,) for c in trial.audit.call_args_list))
        self.assertEqual([c.args for c in trial.native.call_args_list], [("agent.campaign_status",)]*2)

    def test_no_retry_on_invalid_guard_or_trace(self):
        with patch.object(ocean.time, "sleep") as sleep, patch.object(ocean.time, "monotonic", return_value=0):
            for fields in (dict(screen="dead"), dict(gamemode="creative"), dict(paused=True),
                           dict(player=dict(health=0)), dict(player=dict(health=20, flying=True))):
                trial = self.supply("inventory","playing")
                state = trial.guard()
                state.update(fields)
                trial.guard = Mock(return_value=state)
                with self.subTest(fields=fields), self.assertRaises(RuntimeError):
                    trial.wait_playing(60,{})
            for fields in (dict(active=False), dict(phase="endgame"), dict(creativeSeen=True),
                           dict(respawns=1), dict(lastResult=dict(action="baritone.mine"))):
                trial = self.supply("inventory","playing")
                trial.native.return_value.update(fields)
                with self.subTest(fields=fields), self.assertRaises(RuntimeError):
                    trial.wait_playing(60,{})
            trial = self.supply("container","playing")
            trial.audit.side_effect = RuntimeError("External input")
            with self.assertRaisesRegex(RuntimeError,"External input"):
                trial.wait_playing(60,{})
            sleep.assert_not_called()

    def test_menu_limits_and_no_interpolation(self):
        trial = self.supply(*(["container"] * (ocean.MENU_LIMIT+1)))
        with patch.object(ocean.time, "sleep"), patch.object(ocean.time, "monotonic", return_value=0):
            with self.assertRaisesRegex(RuntimeError,"persistent"):
                trial.wait_playing(60,{})
        for deadline, end in ((60, ocean.MENU_SECONDS+1), (1, 2)):
            trial = self.supply("inventory","playing")
            with patch.object(ocean.time,"sleep"), patch.object(ocean.time,"monotonic",side_effect=[0,0,end]):
                with self.assertRaisesRegex(RuntimeError,"expired"):
                    trial.wait_playing(deadline,{})
        for i in (9, -17):
            rows = log()
            rows[i]["supplyMenus"] = ["inventory"]
            with self.assertRaises(RuntimeError):
                ocean.audit_result(rows)

    def test_hold_observes_100_ticks_without_control_wait(self):
        trial=ocean.Ocean(Mock(),None,1)
        trial.start,trial.seconds,trial.cursors,trial.entry=0,60,{},STOP
        trial.control=Mock(side_effect=AssertionError("Unexpected control input"))
        trial.audit=Mock()
        trial.sample=Mock(side_effect=lambda active: foot(0, STOP))
        ticks=iter([100,105,120,140,160,180,200])
        def guard():
            self.tick=next(ticks)
            return dict(gamemode="survival", screen="playing", ticks=self.tick, paused=False,
                        player=dict(position=STOP,health=20,flying=False))
        trial.guard=guard
        with patch.object(ocean.eye,"emit") as emit, patch.object(ocean.time,"sleep"), \
             patch.object(ocean.time,"monotonic",lambda:self.tick/20):
            trial.validate_stop([32,0],STOP)
        self.assertEqual([r.kwargs["tick"] for r in emit.call_args_list],list(range(100,201,20)))
        self.assertEqual(trial.audit.call_count,6)

    def test_solid_roof_and_single_tile_shaft_are_not_an_entry(self):
        row = foot(30, STOP)
        self.assertTrue(ocean.room(row))
        for cells in ([[48,31,0]], [[50,32,0]], [[49,31,0]]):
            self.assertFalse(ocean.room(dict(row, occupied=cells)))
        row.pop("occupied")
        self.assertFalse(ocean.room(row))

    def test_failed_shaft_with_bricks_on_every_side_requires_walkable_floor(self):
        x, y, z = -334, -18, -1376
        row = foot(30, [x+.5, y, z+.5])
        row["masonry"] = [dict(pos=[x+i,y-1,z+j], block="stone_bricks")
                          for i in range(-2,3) for j in range(-2,2)]
        row["occupied"] = [[x+i,y+1,z+j] for i in range(-2,3) for j in range(-2,2) if i or j]
        self.assertFalse(ocean.room(row))
        for i in (1,2):
            row["occupied"].remove([x+i,y+1,z])
        self.assertTrue(ocean.room(row))
        row["masonry"].append(dict(pos=[x+1,y,z], block="stone_bricks"))
        self.assertFalse(ocean.room(row))

    def test_probe_requires_positive_and_negative_controls_and_never_starts_a_campaign(self):
        for scenario in ("roof", "always", "never", "silent", "missing_water"):
            trial = ocean.MembershipProbe(Mock(), None, 990671)
            trial.native = Mock(return_value=dict(active=False))
            trial.guard = Mock(return_value=dict(gamemode="creative",
                                player=dict(position=[-333.5,63,-1375.5])))
            def control(action, text):
                if action != "command" or not text.startswith("execute "):
                    return {}
                if "predicate" in text:
                    if scenario == "silent":
                        return dict(chat=[])
                    matched = scenario == "always" or (scenario != "never" and any(
                        f"positioned ~ {y} ~" in text for y in range(-27,-18)))
                else:
                    matched = not (scenario == "missing_water" and "water" in text)
                return dict(chat=["Test passed" if matched else "Test failed"])
            trial.control = control
            with self.subTest(scenario=scenario), patch.object(ocean.eye, "emit"):
                if scenario == "roof":
                    self.assertEqual(trial.measure(60),0)
                else:
                    with self.assertRaises(RuntimeError):
                        trial.measure(60)
                trial.native.assert_called_once_with("agent.campaign_status")
        with self.assertRaises(RuntimeError):
            ocean.MembershipProbe(Mock(), None, 123).measure(60)

    def test_each_server_condition_needs_one_terminal_receipt(self):
        self.assertEqual(len(ocean.CHECKS), 5)
        self.assertTrue(all(text.count(" if ") == 1 for text in ocean.CHECKS))
        for i in range(len(ocean.CHECKS)):
            for reply in ([], ["Test failed"]):
                rows = log()
                rows[-4-len(ocean.CHECKS)+i]["chat"] = reply
                with self.assertRaises(RuntimeError):
                    ocean.audit_result(rows)

    def test_server_commands_require_cancelled_campaign(self):
        trial=ocean.Ocean(Mock(),None,1)
        trial.stop=STOP
        trial.journey=Mock()
        trial.native=Mock(return_value=dict(active=True))
        trial.control=Mock(return_value=dict(chat=["Test passed"]))
        trial.guard=Mock(return_value=dict(gamemode="survival",screen="playing",
            player=dict(position=STOP,health=20,flying=False)))
        with self.assertRaises(RuntimeError):
            trial.after_stop([32,0])
        trial.control.assert_not_called()
        trial.native.return_value["active"]=False
        with patch.object(ocean.eye,"emit"):
            trial.after_stop([32,0])
        self.assertEqual([c.args for c in trial.control.call_args_list],
                         [("command",text) for text in ocean.CHECKS])


if __name__=="__main__":
    unittest.main()
