"""Offline synthetic evidence only. No game or server."""
from copy import deepcopy
import unittest
from unittest.mock import Mock, patch

from boat_lab_test import records, sample
import ocean_entry as ocean

STOP = [49.5, 31, 0.5]


def foot(t, player):
    return dict(sample(t, 0, True), player=player, health=20, air=300, hazard=False, onGround=True,
                inWater=False, masonry=[dict(pos=[x,30,0], block="stone_bricks") for x in (48,49,50)])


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
        for r in rows[7:-13]:
            r["milestones"].pop("surfaceArrival",None)
            if r["elapsed"] in (6,7):
                r["player"]=[50,63,0]
        self.assertNotIn("surfaceArrival",ocean.audit_result(rows)["milestones"])

    def test_incomplete_misleading_or_unhealthy_entry_fails(self):
        for index, changes in [(0,dict(kit=ocean.eye.KIT)),(7,dict(vehicleObserved=False)),
                (-14,dict(player=[49,63,0])),(-14,dict(masonry=[])),(-14,dict(inWater=True)),
                (-14,dict(air=5)),(-14,dict(vehicleId=2)),(-13,dict(onGround=False)),
                (-12,dict(health=0)),(-11,dict(hazard=True)),(-10,dict(observed=[0,0,0])),
                (-9,dict(elapsed=31)),(-11,dict(tick=660)),(-8,dict(vehicleObserved=False)),(-7,dict(remaining=0)),
                (-6,dict(command="locate structure minecraft:stronghold")),
                (-6,dict(chat=["Test failed"])),(-5,dict(chat=["Test failed"])),
                (-5,dict(player=[12,13,14])),(-2,dict(exitCode=1))]:
            rows=log()
            rows[index].update(changes)
            with self.subTest(index=index,changes=changes), self.assertRaises(RuntimeError):
                ocean.audit_result(rows)
        for i in (-14,-13,-7,-6,-5,-2):
            rows=log()
            rows.pop(i)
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
