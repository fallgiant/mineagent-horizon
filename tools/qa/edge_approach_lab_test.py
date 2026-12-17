"""Offline approach trace tests. No game controls."""
import ast
import io
import json
from contextlib import redirect_stdout
from copy import deepcopy
from inspect import getsource
from math import prod
import unittest
from unittest.mock import patch

import edge_approach_lab as qa
from edge_cast_lab_test import evidence


def trace(case):
    _, stages, changes, events = evidence()
    first, live, lit, last = stages
    distance, height = qa.CASES[case]
    first.update(items=qa.KIT.copy(), pos=list(qa.start(case)))
    if case == "late":
        first.update(items=qa.LATE_KIT.copy(), obsidian=3, plants=["short_grass"]*2,
                     deepLava=sorted(qa.DEEP))
    if case == "mixed":
        for stage in (first, live, lit):
            stage["lava"] = sorted(set(stage["lava"]) & qa.pool(case))
        first["plants"] = list(qa.PLANTS.values())
        live["plants"] = lit["plants"] = ["air", "air", "fern", "short_grass"]
        live["plan"]["trim"] = [dict(zip(("x","y","z"), qa.at(*p)), expected=name)
                                for p, name in qa.WORK.items()]
    rows = [first]
    for z in range(-distance, -2, 2):
        if case != "gully":
            y = 0 if case == "late" else int(z <= -15) + int(z <= -10)
            x = 1
        else:
            y = int(z <= -36) + int(z <= -26) + int(z <= -17)
            x = 4 if -34 <= z <= -28 else 1
        row = deepcopy(first)
        row.update(phase="exploring", strategy="approach_bank", tick=20 + 10*(z+distance),
                   seconds=.5 + (z+distance)/2, pos=list(qa.at(x,y,z)),
                   destination=qa.at(1, 0, -12 if z < -12 and case == "gully" else -2))
        rows.append(row)
    if case == "dry":
        for row in rows:
            z = row["pos"][2] - qa.edge.ORIGIN[2]
            if -30 <= z <= -22:
                row["pos"][0] = qa.at(4, 0, 0)[0]
            if z < -24:
                row.update(items=qa.DRY_KIT.copy(), spring=list(qa.SPRING), afterClicks=10)
                if row.get("strategy"):
                    row["destination"] = qa.at(4, 2, -25)
            else:
                row.update(spring=list(qa.SPRING[1:]), afterClicks=11)
    for stage in [live, lit, last]:
        stage["items"].pop("dirt", None)
        stage["items"].pop("iron_shovel", None)
        stage["items"]["cobblestone"] = 13
        stage["tick"] += 10*distance
        stage["seconds"] += distance/2
        if stage["phase"] == "speedcasting":
            stage["plan"]["plug"] = "cobblestone"
        rows.append(stage)
    if case == "mixed":
        dry = deepcopy(rows[-4])
        dry.update(tick=live["tick"]-12, seconds=live["seconds"]-.6, pos=list(qa.at(1,0,-2)),
                   phase="speedcasting", plan=live["plan"].copy(), strategy=None)
        cleared = deepcopy(dry)
        cleared.update(tick=dry["tick"]+6, seconds=dry["seconds"]+.3, plants=live["plants"].copy())
        rows[-3:-3] = [dry, cleared]
    if case == "late":
        for row in [live, lit, last]:
            row.update(obsidian=3, plants=["air"]*2)
            row["items"].update(obsidian=3, diamond_pickaxe=1, dirt=46)
        live["plan"].update(plug="dirt", trim=deepcopy(qa.LIP_TRIM))
        dry = deepcopy(rows[-4])
        dry.update(tick=live["tick"]-12, seconds=live["seconds"]-.6, pos=list(qa.at(1,0,-2)),
                   phase="speedcasting", plan=live["plan"].copy(), strategy=None)
        cleared = deepcopy(dry)
        cleared.update(tick=dry["tick"]+6, seconds=dry["seconds"]+.3, plants=live["plants"].copy())
        rows[-3:-3] = [dry, cleared]
        events[0].update(type="campaign_started", data=dict(current=qa.LATE_POLICY.copy(), lakeLegs=0))
        events[1].update(type="mission_ended", data=dict(
            lastPlanSnapshot=dict(surveyLakes=False, block=first["pos"]),
            next=dict(kind="scout", lookFor=["obsidian", "lava"])))
        events[2].update(type="mission_ended", data=dict(
            lastPlanSnapshot=dict(surveyLakes=False, block=dry["pos"]), next=deepcopy(live["plan"])))
    changes[0]["tick"] += 10*distance
    return rows, changes, events


def fire_trace(case):
    _, (first, live, lit, last), changes, events = evidence()
    first.update(items=qa.KIT.copy(), fires=[qa.FLAME], deepLava=sorted(qa.DEEP),
                 plants=["short_grass"]*2, beforeClicks=3, afterClicks=3, nativeTick=40,
                 heldKeys=[], lastControls="active=false")
    plan = dict(kind="speedcast", waitForShoreFire=list(qa.FLAME), base=list(qa.at(0,-1,0)),
                observedAt=list(qa.LIP[0]), limitTicks=100)
    waiting = dict(plan, status="waitingForShoreFire", since=43)

    def sample(age, trace):
        return dict(deepcopy(first), tick=13+age, nativeTick=43+age, seconds=(3+age)/20,
                    phase="speedcasting", observedAction="game.get_state", plan=deepcopy(plan),
                    compactEdgeTrace=deepcopy(trace))

    rows = [first, sample(2, waiting), sample(18, waiting)]
    if case == "fire-timeout":
        rows.extend([sample(88, waiting), sample(122, dict(waiting, status="shoreFireTimeout", ended=143))])
        rows[-1].update(cancelledTick=146, deadlineProbes=[
            dict(tick=t, held="", controls="active=false", clicks=3,
                 status="waitingForShoreFire" if t < 143 else "shoreFireTimeout")
            for t in [137,140,143]])
        return rows, [], []
    resume = sample(32, dict(status="active", started=73))
    resume.update(fires=[], observedAction="inventory.ensure_hotbar")
    live.update(fires=[], compactEdgeTrace=dict(status="active", started=73))
    lit.update(fires=[], compactEdgeTrace=dict(status="completed", started=73))
    for r in [live, lit, last]:
        del r["items"]["dirt"], r["items"]["iron_shovel"]
    return rows+[resume, live, lit, last], changes, events


class Fire(unittest.TestCase):
    def test_setup_requires_real_grass_and_separate_deadline_verdict(self):
        for case in qa.FIRE_CASES:
            cells = {}
            for a,b,state in qa.layout(case):
                if state == "glass hollow":
                    continue
                for x in range(a[0], b[0]+1):
                    for y in range(a[1], b[1]+1):
                        for z in range(a[2], b[2]+1):
                            cells[qa.at(x,y,z)] = state
            qa.validate_start(case, cells)
            self.assertEqual(cells[qa.LIP[0]], "short_grass")
            cells[qa.FLAME] = "fire"
            self.assertEqual(qa.scene(case, cells)["fires"], [qa.FLAME])
            proof = qa.verify(case, *fire_trace(case))
            self.assertEqual(proof["waitUseClicks"], 0)
            self.assertEqual(proof["enteredNether"], case == "fire")
            output = io.StringIO()
            with redirect_stdout(output):
                qa.emit("verdict", case=case, passed=True, **proof)
            report = json.loads(output.getvalue())
            self.assertFalse(report["creditsEligible"])
            self.assertTrue(report["supplied"])

    def test_idle_and_unchanged_rear_bank_are_required(self):
        for case in qa.FIRE_CASES:
            for fault in (dict(hp=19), dict(heldKeys=["key.use"]), dict(lastControls="attack_hold=true"),
                          dict(afterClicks=4), dict(beforeClicks=4), dict(fires=[qa.FLAME, qa.at(2,1,-1)]),
                          dict(plants=["air", "short_grass"]), dict(pos=list(qa.LIP[0])),
                          dict(lava=[]), dict(deepLava=[]), dict(observedAction="edge.trim"),
                          dict(items={}), dict(water=[qa.LIP[0]]), dict(compactEdgeTrace={})):
                rows, changes, events = fire_trace(case)
                rows[1].update(fault)
                with self.subTest(case=case, fault=fault), self.assertRaises(RuntimeError):
                    qa.verify(case, rows, changes, events)

    def test_deadline_rejects_stale_reset_early_or_missing_timeout(self):
        for fault in ("status", "since", "limitTicks", "waitForShoreFire", "early", "late", "gap", "out"):
            rows, changes, events = fire_trace("fire-timeout")
            if fault == "gap":
                rows.pop(-2)
            elif fault == "out":
                rows[-1]["fires"] = []
            elif fault in ("early","late"):
                rows[-1]["compactEdgeTrace"]["ended"] = 142 if fault=="early" else 155
            else:
                rows[-1]["compactEdgeTrace"][fault] = None
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                qa.verify("fire-timeout", rows, changes, events)

    def test_deadline_cancels_before_slow_terminal_audit(self):
        rows, _, _ = fire_trace("fire-timeout")
        epoch = "test"
        state = dict(dimension=qa.stair.OVER, health=20, creative=False, dead=False,
                     usingItem=False, block=rows[0]["pos"], tick=140)
        bridge = dict(instance=qa.NAME, epoch=epoch, inWorld=True, player="CourseQA2",
                      adapter=dict(useClicks=3, held="", lastControls="active=false"))
        status = dict(active=True, creativeSeen=False, respawns=0, phase="speedcasting",
                      lastResult=dict(action="game.get_state"))
        replies = [state, bridge, dict(status, compactEdgeTrace=rows[-2]["compactEdgeTrace"]),
                   dict(state, tick=143), bridge, dict(status, compactEdgeTrace=rows[-1]["compactEdgeTrace"]),
                   dict(active=False), dict(state, tick=146)]
        with patch.object(qa.mq, "call", side_effect=replies) as call, patch.object(qa, "emit"):
            result, proof = qa.finish_watch(epoch, rows[0], rows[-2])
        self.assertEqual([c.args[0] for c in call.call_args_list[-3:]],
                         ["agent.campaign_status", "agent.campaign_cancel", "game.get_state"])
        self.assertEqual(result["compactEdgeTrace"]["ended"], 143)
        self.assertEqual(proof["cancelledTick"], 146)
        self.assertEqual(len(proof["deadlineProbes"]), 2)

    def test_rejects_deadline_controls_gaps_or_late_release(self):
        for fault in ("attack", "click", "late", "gap", "use", "terminal"):
            rows, changes, events = fire_trace("fire-timeout")
            tail = rows[-1]
            p = tail["deadlineProbes"][1]
            if fault == "attack":
                p["controls"] = "attack_hold=true"
            elif fault == "click":
                p["clicks"] += 1
            elif fault == "late":
                tail["cancelledTick"] += 9
            elif fault == "gap":
                p["tick"] -= 8
            elif fault == "use":
                p["held"] = "key.use"
            else:
                tail["lastControls"] = "attack_click=true"
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                qa.verify("fire-timeout", rows, changes, events)

    def test_recovery_requires_clear_resume_before_click_then_verified_entry(self):
        for fault in ("burning", "late", "no_click_bracket", "missing", "no_transit", "renewed"):
            rows, changes, events = fire_trace("fire")
            if fault == "burning":
                rows[3]["fires"] = [qa.FLAME]
            elif fault == "late":
                rows[3]["compactEdgeTrace"]["started"] = 143
            elif fault == "no_click_bracket":
                rows[3]["afterClicks"] += 1
            elif fault == "missing":
                rows[3]["compactEdgeTrace"] = {}
            elif fault == "renewed":
                rows[4]["fires"] = [qa.FLAME]
            else:
                changes.clear()
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                qa.verify("fire", rows, changes, events)


class Approach(unittest.TestCase):
    def test_all_cases_have_graded_terrain_and_exact_stock(self):
        self.assertEqual(qa.KIT["cobblestone"], 14)
        self.assertFalse(set(qa.KIT).intersection({"dirt", "iron_shovel"}))
        for case in qa.CASES:
            cells = {}
            for a, b, material in qa.layout(case):
                self.assertLessEqual(prod(hi-lo+1 for lo, hi in zip(a,b)), 32768)
                if material == "glass hollow":
                    continue
                for x in range(a[0], b[0]+1):
                    for y in range(a[1], b[1]+1):
                        for z in range(a[2], b[2]+1):
                            cells[qa.at(x,y,z)] = material
            qa.validate_start(case, cells)
            if case == "mixed":
                self.assertEqual(len(qa.pool(case)), 21)
                self.assertEqual(qa.scene(case, cells)["plants"], list(qa.PLANTS.values()))
                for p, _ in qa.mixed_blocks():
                    broken = cells.copy()
                    broken[qa.at(*p)] = "air"
                    with self.assertRaises(RuntimeError):
                        qa.validate_start(case, broken)
            x, y, z = qa.start(case)
            self.assertEqual(cells[x, y-1, z], "dirt")
            self.assertNotIn((x,y,z), cells)
            proof = qa.verify(case, *trace(case))
            self.assertEqual(len(proof["portal"]), 6)
            self.assertGreater(proof["entrySeconds"], proof["ignitionSeconds"])
            self.assertGreater(proof["sampledTravel"], qa.CASES[case][0]-3)

    def test_late_cast_rejects_fire_above_existing_plant(self):
        cells = {p: "short_grass" for p in qa.LIP}
        x, y, z = qa.LIP[0]
        cells[x, y+1, z] = "fire"
        with self.assertRaisesRegex(RuntimeError, "Fire on the supplied late bank"):
            qa.scene("late", cells)

    def test_late_cast_rejects_wrong_budget_permissions_or_acquisition(self):
        self.assertEqual(len(qa.DEEP), 22)
        self.assertEqual(sum((v+63)//64 for v in qa.LATE_KIT.values()), 31)
        for fault in ("budget", "break", "place", "fast", "survey", "scout", "cool", "dig",
                      "obtain", "spend", "premature", "depth", "plan", "lip", "destination", "no_portal"):
            rows, changes, events = trace("late")
            current = events[0]["data"]["current"]
            if fault == "budget":
                current["lakeSearchLegs"] = 1
            elif fault == "break":
                current["allowBreak"] = False
            elif fault == "place":
                current["allowPlace"] = False
            elif fault == "fast":
                current["speedcast"] = False
            elif fault == "survey":
                events[1]["data"]["lastPlanSnapshot"]["surveyLakes"] = True
            elif fault == "scout":
                events[1]["data"]["next"]["seekLake"] = True
            elif fault == "cool":
                events[2]["data"]["next"]["kind"] = "cast_obsidian"
            elif fault == "dig":
                rows[-1]["cursor"] += 1
                events.append(dict(type="block_mined", id=rows[-1]["cursor"]))
            elif fault in ("obtain", "spend"):
                rows[-2]["items"]["obsidian"] = 4 if fault == "obtain" else 2
            elif fault == "premature":
                rows[3]["plants"][0] = "air"
            elif fault == "depth":
                rows[4]["deepLava"].pop()
            elif fault == "plan":
                events[2]["data"]["next"]["compactEdge"] = False
            elif fault == "lip":
                events[2]["data"]["next"]["trim"].pop()
            elif fault == "destination":
                for row in rows:
                    row["destination"] = qa.at(2,0,-2)
            else:
                changes.clear()
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                qa.verify("late", rows, changes, events)

    def test_dry_kit_refills_before_cast_and_preserves_control_kit(self):
        self.assertEqual(qa.KIT["water_bucket"], 1)
        self.assertEqual(qa.KIT["bucket"], 1)
        self.assertEqual(qa.DRY_KIT["bucket"], 2)
        self.assertNotIn("water_bucket", qa.DRY_KIT)
        self.assertEqual(qa.DRY_KIT["cobblestone"], 14)
        for p in qa.SPRING:
            self.assertGreater(sum((a-b)**2 for a,b in zip(p,qa.start("dry"))),90)
        proof = qa.verify("dry", *trace("dry"))
        self.assertLess(proof["refillSeconds"], proof["approachSeconds"])
        self.assertEqual(proof["springSource"], qa.SPRING[0])

    def test_dry_spring_counts_only_still_sources(self):
        a, b = qa.SPRING
        with patch.object(qa.mq, "ctl", return_value={"blocks": [
                [*a,"minecraft:water[level=1]"], [*b,"minecraft:water[level=0]"]]}) as read:
            self.assertEqual(qa.spring(), [b])
            read.assert_called_once_with("blocks", *a, *b)

    def test_dry_requires_both_receipts_and_both_destinations(self):
        rows, changes, events = trace("dry")
        i = next(i for i, r in enumerate(rows) if r["items"].get("water_bucket"))
        # A read of the spring can catch up one sample after the inventory.
        skew = deepcopy(rows)
        skew[i]["spring"] = list(qa.SPRING)
        qa.verify("dry", skew, changes, events)
        for fault in ("full", "spring", "water", "extra", "click", "far", "walk",
                      "bank", "refill_lost", "early_lava", "early_plug", "renewed"):
            bad = deepcopy(rows)
            if fault == "full":
                bad[0]["items"] = qa.KIT.copy()
            elif fault == "spring":
                for r in bad[i:-3]:
                    r["spring"] = list(qa.SPRING)
            elif fault == "water":
                for r in bad[i:-3]:
                    r["items"] = qa.DRY_KIT.copy()
            elif fault == "extra":
                bad[i]["items"]["bucket"] = 2
            elif fault == "click":
                bad[i]["afterClicks"] = 10
            elif fault == "far":
                for r in bad[i-1:i+1]:
                    r["pos"][0] = qa.at(-1,0,0)[0]
            elif fault == "walk":
                for r in bad[1:i]:
                    r["destination"] = qa.at(1,0,-2)
            elif fault == "bank":
                for r in bad[i:-3]:
                    r["destination"] = qa.at(4,2,-25)
            elif fault == "refill_lost":
                bad[i+1]["items"] = qa.DRY_KIT.copy()
            elif fault == "early_lava":
                bad[2]["items"]["lava_bucket"] = 1
            elif fault == "early_plug":
                bad[2]["items"]["cobblestone"] -= 1
            else:
                bad[i+1]["spring"] = list(qa.SPRING)
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                qa.verify("dry", bad, changes, events)

    def test_mixed_requires_planned_selective_trim_while_dry(self):
        proof = qa.verify("mixed", *trace("mixed"))
        self.assertLess(proof["trimSeconds"], proof["firstWaterSeconds"])
        self.assertEqual(len(proof["trimmed"]), 2)
        for fault in ("target", "species", "partial", "early", "collateral", "washed", "rectangle"):
            rows, changes, events = trace("mixed")
            if fault == "target":
                rows[-5]["plan"]["trim"][1]["x"] += 1
            elif fault == "species":
                rows[-5]["plan"]["trim"][0]["expected"] = "fern"
            elif fault == "partial":
                rows[-4]["plants"][1] = "fern"
            elif fault == "early":
                rows[2]["plants"][0] = "air"
            elif fault == "collateral":
                rows[-4]["plants"][2] = "air"
            elif fault == "washed":
                rows[-4]["water"] = [qa.at(1,0,-1)]
            else:
                rows[0]["lava"] = sorted(qa.edge.pool(0))
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                qa.verify("mixed", rows, changes, events)

    def test_dry_plug_can_coincide_with_clearance_sample(self):
        rows, changes, events = trace("mixed")
        plug = qa.at(1, -1, 0)
        rows[-4]["lava"].remove(plug)
        rows[-4]["scaffold"] = [plug]
        qa.verify("mixed", rows, changes, events)
        rows[-4]["scaffold"] = []
        with self.assertRaises(RuntimeError):
            qa.verify("mixed", rows, changes, events)

    def test_no_prepositioning_or_teleported_success(self):
        for case in qa.CASES:
            rows, changes, events = trace(case)
            with self.assertRaises(RuntimeError):
                qa.verify(case, rows[:2] + rows[-3:], changes, events)
            rows[0]["pos"] = list(qa.at(1,0,-2))
            with self.assertRaises(RuntimeError):
                qa.verify(case, rows, changes, events)

    def test_gully_scout_must_hand_off_to_bank(self):
        rows, changes, events = trace("gully")
        for row in rows[1:-3]:
            if row["pos"][2] < qa.at(1,0,-28)[2]:
                row.update(strategy="surface_forage", destination=qa.at(-2,2,-29))
            else:
                row["destination"] = qa.at(1,0,-2)
        qa.verify("gully", rows, changes, events)
        for i, key, value in [(4,"strategy",None), (5,"strategy","other"), (9,"destination",None),
                              (-5,"strategy","surface_forage")]:
            bad = deepcopy(rows)
            bad[i][key] = value
            with self.subTest(i=i), self.assertRaises(RuntimeError):
                qa.verify("gully", bad, changes, events)

    def test_gully_mission_only_at_observed_leg_end(self):
        # Relative cells from the two physical arrivals in the gully run.
        # At 329 the second status read already named the new bank goal.
        scout = qa.at(-1, 2, -28)
        bank = qa.at(1, 0, -2)
        rows = [
            dict(tick=214, phase="idle", pos=qa.start("gully")),
            dict(tick=250, phase="exploring", strategy="surface_forage",
                 destination=scout, pos=qa.start("gully")),
            dict(tick=316, phase="exploring", strategy="surface_forage",
                 destination=scout, pos=qa.at(-2,2,-31)),
            dict(tick=329, phase="mission", strategy="approach_bank",
                 destination=bank, pos=scout),
            dict(tick=341, phase="exploring", strategy="approach_bank",
                 destination=bank, pos=qa.at(-1,2,-27)),
            dict(tick=447, phase="exploring", strategy="approach_bank",
                 destination=bank, pos=qa.at(-1,0,-5)),
            dict(tick=459, phase="mission", strategy="approach_bank",
                 destination=bank, pos=qa.at(0,0,-3)),
            dict(tick=472, phase="speedcasting", pos=qa.at(1,0,-1)),
        ]
        qa.verify_handoffs("gully", rows)
        delayed = deepcopy(rows)
        delayed[6].update(pos=qa.at(1,0,-4), cursor=94, samplePhase="exploring", sampleStrategy="approach_bank")
        delayed[7].update(cursor=97)
        arrived = dict(id=95, type="navigation_arrived", data=dict(position=bank))
        qa.verify_handoffs("gully", delayed, [arrived])
        for invalid in [dict(id=94), dict(id=98), dict(data=dict(position=scout)), dict(type="mission_started")]:
            with self.assertRaises(RuntimeError):
                qa.verify_handoffs("gully", delayed, [dict(arrived, **invalid)])
        rows[3].update(strategy="surface_forage", destination=scout)
        qa.verify_handoffs("gully", rows)
        for index, key, value in [(2,"phase","mission"), (3,"pos",qa.at(0,2,-30)),
                                  (3,"phase","idle"), (3,"destination",bank),
                                  (4,"destination",scout), (6,"pos",qa.at(0,1,-3)),
                                  (6,"phase","replanning"), (6,"destination",None)]:
            bad = deepcopy(rows)
            bad[index][key] = value
            with self.subTest(index=index,key=key,value=value), self.assertRaises(RuntimeError):
                qa.verify_handoffs("gully", bad)

    def test_dry_handoff_distinguishes_refill_from_unsupervised_travel(self):
        rows, changes, events = trace("dry")
        i = next(i for i, r in enumerate(rows) if r["items"].get("water_bucket"))
        rows[i-1]["phase"] = "mission"
        rows[i].update(phase="endgame", strategy=None, destination=None,
                       plan=dict(operation="fill_bucket", kind="cast_obsidian"))
        qa.verify("dry", rows, changes, events)
        for index, changeset in [(i,dict(plan={})), (i,dict(phase="idle")),
                                 (i+3,dict(phase="mission")), (i+4,dict(phase="replanning")),
                                 (i+3,dict(phase="endgame",plan=dict(operation="fill_bucket")))]:
            bad = deepcopy(rows)
            bad[index].update(**changeset)
            with self.subTest(index=index, changeset=changeset), self.assertRaises(RuntimeError):
                qa.verify("dry", bad, changes, events)

    def test_complete_gully_permits_terminal_mission_but_not_midbank_mission(self):
        rows, changes, events = trace("gully")
        rows[-4].update(pos=list(qa.at(0,0,-3)),phase="mission")
        qa.verify("gully",rows,changes,events)
        rows[-5]["phase"]="mission"
        with self.assertRaises(RuntimeError):
            qa.verify("gully",rows,changes,events)

    def test_require_bank_strategy_and_real_detour(self):
        for fault in ("strategy", "straight", "one_leg", "precast"):
            rows, changes, events = trace("gully")
            for row in rows[1:-3]:
                if fault == "strategy":
                    row["strategy"] = "survey_bank"
                elif fault == "straight":
                    row["pos"][0] = qa.at(1,0,0)[0]
                elif fault == "one_leg":
                    row["destination"] = qa.at(1,0,-2)
                else:
                    row["scaffold"] = [qa.at(0,0,0)]
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                qa.verify("gully", rows, changes, events)

    def test_no_conventional_portal_or_missing_transit(self):
        for fault in ("shovel", "dirt", "mining", "gap", "water", "bucket", "cast", "dim", "hurt"):
            rows, changes, events = trace("ridge")
            if fault == "shovel":
                rows[2]["items"]["stone_shovel"] = 1
            elif fault == "dirt":
                rows[-3]["plan"]["plug"] = "dirt"
            elif fault == "mining":
                events[0].update(type="mission_step_started", data={"tool":"baritone.mine"})
            elif fault == "gap":
                events.pop()
            elif fault == "water":
                rows[-3]["water"] = []
            elif fault == "bucket":
                rows[-1]["items"].pop("bucket")
            elif fault == "cast":
                rows[-3]["plan"]["compactEdge"] = False
            elif fault == "dim":
                changes.clear()
            else:
                rows[5]["hp"] = 19
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                qa.verify("ridge", rows, changes, events)

    def test_goal_only_start_and_read_only_sampling(self):
        self.assertEqual(qa.POLICY, qa.stair.POLICY | {"seconds":240, "speedcast":True})
        calls = [node for node in ast.walk(ast.parse(getsource(qa.trial))) if isinstance(node, ast.Call)]
        self.assertFalse(any(ast.unparse(n.func) in ("field.cmd", "field.tp", "field.supply") for n in calls))
        self.assertEqual({n.args[0].value for n in calls if ast.unparse(n.func) == "mq.call"},
                         {"agent.campaign_start", "agent.wait", "agent.campaign_status",
                          "agent.campaign_cancel", "baritone.get_status"})


if __name__ == "__main__":
    unittest.main()
