"""Offline recovery fixture and post-cancel checks."""
import unittest
from unittest.mock import Mock, patch

from boat_course_test import sample
import recovery_boat_lab as lab


def samples():
    for i in range(19):
        row = sample(i)
        landed = i >= 17
        launch = dict(tick=40)
        row["oakBoats"] = int(landed)
        row["boat"]["lastLaunch"] = launch
        if landed:
            launch.update(result="landed", dismount=dict(reason="intermediate_bank",tick=219))
            row["boat"].update(recovery="collected", lastRecovery=dict(
                item=lab.OAK, vehicleId=87, before=0, after=1, launchTick=40, tick=236))
        yield row


class Recovery(unittest.TestCase):
    def test_sustained_ride_and_recovery(self):
        proof = lab.Pickup()
        self.assertEqual([proof.observe(r) for r in samples()], [False]*18+[True])
        self.assertEqual(proof.course.crossed["northBlocks"],64)
        self.assertEqual(lab.RecoveryCourse.kit,dict(lab.eye.KIT,oak_boat=1))
        self.assertTrue(lab.RecoveryCourse.policy["allowBreak"])
        self.assertTrue(lab.RecoveryCourse.header["supplied"])
        self.assertFalse(lab.RecoveryCourse.header["creditsEligible"])

    def test_landing_alone_is_insufficient(self):
        for key in ("never_spent","no_gain","no_receipt","other_ride","wrong_item",
                    "before_exit","wrong_launch","click_only","telemetry_gap"):
            rows = list(samples())
            last = rows[-1]
            b = last["boat"]
            receipt = b["lastRecovery"]
            if key == "never_spent":
                for r in rows:
                    r["oakBoats"] = 1
            if key == "no_gain": last["oakBoats"] = 0
            if key == "no_receipt": b.pop("lastRecovery")
            if key == "other_ride": receipt["vehicleId"] = 90
            if key == "wrong_item": receipt["item"] = "minecraft:birch_boat"
            if key == "before_exit": receipt["tick"] = 40
            if key == "wrong_launch": receipt["launchTick"] = 35
            if key == "click_only": b["recovery"] = "awaiting_pickup"
            if key == "telemetry_gap": rows[9]["vehicleObserved"] = False
            with self.subTest(key=key):
                p = lab.Pickup()
                try:
                    results = [p.observe(r) for r in rows]
                except RuntimeError:
                    continue
                self.assertFalse(any(results))

    def test_inventory_observation(self):
        self.assertEqual(lab.boat_stock(dict(inventory=[])),0)
        self.assertEqual(lab.boat_stock(dict(inventory=[dict(item=lab.OAK,count=1)])),1)
        for n in (0,2,True):
            with self.assertRaises(RuntimeError):
                lab.boat_stock(dict(inventory=[dict(item=lab.OAK,count=n)]))

    def test_score_requires_stopped_inventory_and_server_pickup(self):
        for fault in (None,"active","wrong_bank","carried","missing","denied","audit"):
            trial = lab.RecoveryCourse(None,None,lab.course.SEED)
            trial.native = Mock(return_value=dict(active=fault=="active"))
            trial.guard = Mock(return_value=dict(screen="playing",gamemode="survival",
                player=dict(health=20,flying=False,position=[10,170,0 if fault=="wrong_bank" else -100])))
            trial.control = Mock(side_effect=[
                dict(carried=1 if fault=="carried" else None, counts={} if fault=="missing" else {lab.OAK:1}),
                dict(chat=["Test failed" if fault=="denied" else "Test passed"])])
            with patch.object(lab.course.Course,"measure",return_value=0,
                              side_effect=RuntimeError("Trace gap") if fault=="audit" else None), \
                    patch.object(lab.eye,"emit"), self.subTest(fault=fault):
                if fault is None:
                    self.assertEqual(trial.measure(150,True),0)
                    trial.control.assert_called_with("command",lab.PICKUP)
                else:
                    with self.assertRaises(RuntimeError):
                        trial.measure(150,True)
                    if fault!="denied":
                        self.assertFalse(any(c.args[0]=="command" for c in trial.control.call_args_list))

    def test_reach_is_read_only_and_fails_on_ownership_loss(self):
        rows = list(samples())
        trial = lab.RecoveryCourse(None,None,lab.course.SEED)
        trial.guard = Mock(return_value=dict(gamemode="survival",screen="playing",
            player=dict(position=[10,170,-100],flying=False,health=20)))
        trial.audit = Mock()
        trial.control = Mock(side_effect=AssertionError("Unexpected control"))
        trial.epoch = "local"
        def native(tool, **kwargs):
            row = rows[0]
            if tool == "game.get_state":
                return dict(instance=lab.eye.NAME,inWorld=True,dimension=lab.eye.OVERWORLD,
                    dead=False,creative=False,health=20,position=row["player"],onGround=row["onGround"],
                    inventory=[dict(item=lab.OAK,count=1)] if row["oakBoats"] else [])
            if tool == "agent.campaign_status":
                return dict(active=True, creativeSeen=False,respawns=0,boat=row["boat"])
            self.assertEqual(tool,"mineagent.bridge_status")
            rows.pop(0)
            return dict(instance=lab.eye.NAME,epoch="local",inWorld=True,adapter=dict(
                motion="water=false",**{k:row[k] for k in ("vehicle","vehicleId","vehicleObserved","vehicleYaw")}))
        trial.native = native
        with patch.object(lab.time,"monotonic",lambda: rows[0]["elapsed"] if rows else 10), \
                patch.object(lab.time,"sleep"), patch.object(lab.eye,"emit"):
            with self.assertRaises(lab.course.Landed):
                trial.reach([-336,-1376],0,150,{})
            self.assertEqual(trial.landing[3]["vehicleId"],87)
            trial.epoch = "different"
            rows.extend(samples())
            with self.assertRaisesRegex(RuntimeError,"Invalid recovery session"):
                trial.reach([-336,-1376],0,150,{})
            trial.control.assert_not_called()


if __name__ == "__main__":
    unittest.main()
