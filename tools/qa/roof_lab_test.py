"""Synthetic evidence replay only."""
from copy import deepcopy
import math
import unittest
from unittest.mock import Mock, patch

import roof_lab as lab

ROOF = [-333.5,-18,-1375.5]
ENTRY = [-333.5,-21,-1373.5]


def sample(t, player, steps, blocked=False):
    x,y,z = lab.cell(player)
    return dict(event="descent", player=player, elapsed=t, roofSteps=steps,
                health=20, hazard=False, air=300, inWater=False, onGround=True,
                vehicleObserved=True, vehicle=None, vehicleId=None, vehicleYaw=None,
                occupied=[[x-1,y,z]] if blocked else [],
                masonry=[dict(pos=[x+i,y-1,z], block="stone_bricks") for i in (-1,0,1)])


def log():
    solution = dict(target=lab.TARGET, readings=2, uncertainty=.1)
    rows = [dict(event="trial", version="fixture", seed=str(lab.SEED), reach=True, seconds=180,
                 maxError=0, kit=lab.Roof.kit, **lab.Roof.header)]
    for text in lab.FILLS + lab.CHECKS:
        rows.append(dict(event="fixture", command=text,
                         chat=["Successfully filled 20 block(s)" if text in lab.FILLS else "Test passed"]))
    rows.append(dict(event="gallery", origin=lab.START))
    for i, x in enumerate((lab.START[0], -288.5),1):
        for j in range(2):
            rows.append(dict(event="eye", id=i, elapsed=2*i+j-1,
                             player=[x, -13, lab.START[2]], pos=[x, -11, -1335-j]))
    rows += [dict(event="survey", elapsed=5, stronghold=solution),
             dict(event="frozen", elapsed=5, movingIds=[1,2], origin=lab.START, **solution),
             sample(10,ROOF,0,True), dict(sample(11,ENTRY,3),
                 approach=dict(tick=215,position=ENTRY),latest=dict(tick=220,position=ENTRY))]
    rows.extend(dict(sample(t,ENTRY,3),event="hold",observed=ENTRY,tick=t*20) for t in range(12,18))
    rows.append(dict(event="stopped", player=ENTRY, remaining=lab.eye.remaining(ENTRY,lab.TARGET),
                     trace={"events":7,"input-log":9}))
    for text in lab.confirmations(lab.cell(ROOF)):
        rows.append(dict(event="membership", command=text, player=ENTRY, chat=["Test passed"]))
    rows += [dict(event="reference", command=lab.eye.locate_command(lab.START),
                  chat=["The nearest minecraft:stronghold is at [-336, ~, -1376] (41 blocks away)"]),
             dict(event="score", reference=lab.TARGET, provisional=True, errorBlocks=0, **solution),
             dict(event="shutdown", exitCode=0), dict(event="passed", errorBlocks=0)]
    return deepcopy(rows)


class RoofLab(unittest.TestCase):
    def test_no_target_hints_or_setup_changes_at_depth(self):
        self.assertEqual(lab.Roof.policy, dict(goal="dragon", freshWorld=True, allowBreak=True,
                                               allowPlace=False, sightLimitedStronghold=True))
        for text in lab.FILLS:
            box = list(map(int,text.split()[1:7]))
            self.assertGreaterEqual(min(box[1],box[4]), -14)
            self.assertLessEqual(math.prod(abs(a-b)+1 for a,b in zip(box,box[3:])),32768)
        score = lab.audit_result(log())
        self.assertEqual(score["roof"],lab.cell(ROOF))
        self.assertTrue(score["supplied"])
        self.assertFalse(score["creditsEligible"])

    def test_reject_missing_or_changed_evidence(self):
        for event, change in [
            ("trial",dict(creditsEligible=True)),("trial",dict(seed="12")),
            ("trial",dict(campaign=dict(lab.Roof.policy,x=-336))),
            ("fixture",dict(command="fill -336 -19 -1376 -336 -18 -1376 air")),
            ("fixture",dict(chat=[])),("gallery",dict(origin=ROOF)),
            ("frozen",dict(movingIds=[1])), ("descent",dict(occupied=[])),
            ("descent",dict(roofSteps=5)), ("hold",dict(onGround=False)),
            ("hold",dict(tick=6000)), ("stopped",dict(player=ROOF)),
            ("membership",dict(command="locate structure minecraft:stronghold")),
            ("shutdown",dict(exitCode=1))
        ]:
            rows = log()
            next(row for row in rows if row["event"] == event).update(change)
            with self.subTest(event=event,change=change), self.assertRaises(RuntimeError):
                lab.audit_result(rows)

    def test_all_seven_independent_receipts_are_mandatory(self):
        cmds = lab.confirmations(lab.cell(ROOF))
        self.assertEqual(len(cmds),7)
        self.assertIn("unless predicate",cmds[0])
        self.assertIn("if predicate",cmds[1])
        for text in cmds:
            rows = log()
            next(r for r in rows if r.get("command")==text)["chat"] = ["Test failed"]
            with self.subTest(command=text), self.assertRaises(RuntimeError):
                lab.audit_result(rows)

    def test_cannot_substitute_a_roof_or_a_dispatched_step(self):
        for change in (dict(roofSteps=0),dict(player=ROOF),dict(inWater=True),dict(occupied=None),
                       dict(masonry=[])):
            rows = log()
            row = next(r for r in rows if r["event"]=="descent" and r["roofSteps"])
            row.update(change)
            with self.subTest(change=change), self.assertRaises((RuntimeError,TypeError)):
                lab.audit_result(rows)

    def test_moving_corridor_is_skipped_until_calm_on_both_bearings(self):
        for axis in (0, 2):
            for sign in (-1, 1):
                rows = log()
                idx = next(i for i,r in enumerate(rows) if r["event"]=="descent" and r["roofSteps"])
                point = list(ENTRY)
                point[axis] += sign * .24
                moving = dict(rows[idx], elapsed=10.5, navigation="moving",
                              approach=dict(position=ENTRY,tick=207), latest=dict(position=point,tick=212))
                rows.insert(idx,moving)
                self.assertEqual(lab.audit_result(rows)["entrySeconds"], 11)
                del rows[idx+1]
                with self.assertRaises(RuntimeError):
                    lab.audit_result(rows)

    def test_stop_needs_real_tick_progress_and_room_to_coast(self):
        for tick, delta in [(215,0), (216,0), (229,0), (220,.44), (220,-.44), (220,1)]:
            rows = log()
            row = next(r for r in rows if r["event"]=="descent" and r["roofSteps"])
            p = list(ENTRY)
            p[0] += delta
            row.update(player=p,approach=dict(position=p,tick=215),latest=dict(position=p,tick=tick))
            with self.subTest(tick=tick,delta=delta), self.assertRaises(RuntimeError):
                lab.audit_result(rows)
        rows = log()
        del next(r for r in rows if r["event"]=="descent" and r["roofSteps"])["latest"]
        with self.assertRaises(RuntimeError):
            lab.audit_result(rows)

    def test_read_only_probe_preserves_player_and_world_checks(self):
        trial = lab.Roof(Mock(),None,lab.SEED)
        state = dict(world=lab.eye.WORLD,dimension=lab.eye.OVERWORLD,paused=False,ticks=42,
                     gamemode="survival", screen="playing",player=dict(health=20,flying=False,position=ENTRY))
        with patch.object(trial, "control", return_value=state) as control:
            self.assertEqual(trial.probe(),dict(tick=42,position=ENTRY))
            control.assert_called_once_with("state")
            state["paused"] = True
            with self.assertRaises(RuntimeError):
                trial.probe()

    def test_no_membership_query_until_campaign_is_stopped(self):
        trial = lab.Roof(Mock(),None,lab.SEED)
        trial.trace = Mock(roof=lab.cell(ROOF))
        trial.native = Mock(return_value=dict(active=True))
        with patch.object(trial, "control") as control, self.assertRaises(RuntimeError):
            trial.after_stop(lab.TARGET)
        control.assert_not_called()


if __name__ == "__main__":
    unittest.main()
