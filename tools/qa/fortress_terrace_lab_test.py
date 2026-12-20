"""Offline geometry, handoff and evidence checks. No Horizon client required."""
import os
import unittest
from unittest.mock import call, patch

import fortress_terrace_lab as t


def trace(case="terrace", sign=1, lane=1):
    def row(i, x, h, z, cutting):
        return dict(tick=100+i*14, gameTick=90+i*14, pos=[sign*x+.5, t.Y+h, z+.5], ground=True, health=20, air=300,
                    combat=False, phase="endgame", kind="fortress", action="baritone.goto",
                    strategy="nether_egress" if cutting else None)
    rows = [row(i, x, 0, 0 if i == 0 else lane, False)
            for i, x in enumerate([t.START,-21,-16,-11,-6,-1,-6,-11,-6,-1])]
    for x in range(10):
        rows.append(row(len(rows), x, -min(x,8) if case == "terrace" else 0, lane, True))
    return rows, t.expected(case)-t.channel(case,lane)


class Replay(unittest.TestCase):
    def test_reconstructed_course_matches_all_fill_commands(self):
        for case in t.CASES:
            for sign in (-1, 1):
                blocks = set()
                for cmd in t.geometry(case, sign):
                    parts = cmd.split()
                    if parts[-1] != "netherrack":
                        continue
                    a,b,c,d,e,f = map(int,parts[1:7])
                    blocks.update((x, y, z, "minecraft:netherrack") for x in range(a,d+1)
                                  for y in range(b,e+1) for z in range(c,f+1))

                def ctl(tool, a, b, c, d, e, f):
                    self.assertEqual(tool, "blocks")
                    self.assertLess((d-a+1)*(e-b+1)*(f-c+1),2000)
                    return dict(blocks=[r for r in blocks if a <= r[0] <= d and b <= r[1] <= e
                                        and c <= r[2] <= f])

                with patch.object(t.mq, "ctl", side_effect=ctl):
                    self.assertEqual(t.terrain(sign), t.expected(case))

    def test_cross_section_and_all_valid_lanes(self):
        self.assertEqual([t.top("terrace", x) for x in range(12)],
                         [-1,-1,-1,-1,-1,-1,-1,-2,-8,-9,-9,-9])
        for case in t.CASES:
            for sign in (-1,1):
                for lane in range(-4,5):
                    proof = t.verify(case, sign, *trace(case, sign, lane))
                    self.assertEqual(proof["lane"], lane)
                    self.assertEqual(proof["blocksRemoved"], 19 if case == "terrace" else 14)

    def test_rejects_changed_support_extra_edits_or_partial_cuts(self):
        for case in t.CASES:
            rows, final = trace(case)
            for pos in [(-21,-1,0), (3,-4,1), (5,0,4), (2,-1,1), (6,2,0), (2,0,1)]:
                with self.subTest(case=case, pos=pos), self.assertRaises(RuntimeError):
                    t.verify(case, 1, rows, final ^ {pos})

    def test_rejects_missing_native_actions_health_loss_or_teleport(self):
        for fault in ("start", "gap", "lost", "hurt", "combat", "survey", "cut", "fall", "treads"):
            rows, final = trace()
            if fault == "start":
                rows[0]["pos"][1] -= 1
            elif fault == "gap":
                rows[2]["tick"] += 16
            elif fault == "lost":
                rows.pop()
            elif fault == "hurt":
                rows[2]["health"] -= 1
            elif fault == "combat":
                rows[2]["combat"] = True
            elif fault in ("survey","cut"):
                for r in rows:
                    r["strategy"] = None if fault == "cut" else "nether_egress"
            elif fault == "fall":
                rows[3]["pos"] = rows[-1]["pos"]
            else:
                for r in rows[10:-1]:
                    r["ground"] = False
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                t.verify("terrace", 1, rows, final)

    @patch.dict(os.environ, {"MINEAGENT_QA_TPS":"100"})
    def test_synchronized_clock_before_audited_single_native_handoff(self):
        rows, final = trace()
        order = []
        speed = dict(integrated=True, inWorld=True, frozen=False, confirmedFrozen=False,
                     awaitingConfirmation=False, rate=100, confirmedRate=100,
                     botClockScale=5, clientTickMillis=10)
        replies = iter([speed, {"sent":["/tick rate 100"]}, speed, {"active":True}, {"active":False}])

        def native(name, **args):
            order.append(name)
            return next(replies)

        def ctl(name, *args):
            if args:
                return dict(last=0, events=[])
            order.append(name)
            return dict(last=0)

        with patch("nether_field.INSTANCE","mineagent-lab-2"):
            trial = t.Terrace(None, "epoch", lambda: False, 1)
        with patch.object(trial, "prepare"), patch.object(trial, "command") as command, \
             patch.object(trial, "cleanup") as cleanup, patch.object(t, "emit"), \
             patch.object(trial, "snapshot", side_effect=rows+[rows[-1]]), \
             patch.object(t, "terrain", return_value=final), patch.object(t.time, "sleep") as sleep, \
             patch.object(t.mq, "ctl", side_effect=ctl), patch.object(t.mq, "call", side_effect=native) as bridge:
            proof = trial.execute("terrace")
            self.assertEqual(proof["speed"], {"rate":100, "multiplier":5})
            self.assertEqual(order, ["mineagent.game_speed"]*3+["input-log", "events",
                                                               "agent.campaign_start","agent.campaign_cancel"])
            self.assertEqual(bridge.call_args_list[-2], call("agent.campaign_start", **t.GOAL))
            self.assertEqual(t.GOAL["goal"], "credits")
            self.assertFalse({"observedAt","destination","waypoints","x","y","z"} & t.GOAL.keys())
            sleep.assert_called_with(.008)
            command.assert_not_called()
            cleanup.assert_called_once_with()

    def test_real_sampling_gaps_are_still_rejected_on_either_clock(self):
        for case, gap in (("terrace",29), ("tunnel",27)):
            for clock in ("tick","gameTick"):
                rows, final = trace(case)
                for r in rows[3:]:
                    r[clock] += gap-14
                with self.subTest(case=case, clock=clock), self.assertRaisesRegex(RuntimeError,"Sampling gap"):
                    t.verify(case,1,rows,final)

    def test_concurrent_telemetry_keeps_session_guards_and_position_clock(self):
        with patch("nether_field.INSTANCE",t.NAME):
            trial = t.Terrace(None, "epoch", lambda: False, 1)
        for fault in ("ok", "instance", "epoch", "health", "player", "world", "dimension", "gamemode"):
            host = dict(world="FleetLab", dimension=t.NETHER, gamemode="survival", paused=False,
                        player={"effects":[]}, ticks=501)
            server = dict(address="local", name="CourseQA2", players=["CourseQA2"], dimension=t.NETHER)
            bridge = dict(instance=t.NAME, epoch="epoch", inWorld=True, player="CourseQA2")
            game = dict(instance=t.NAME, inWorld=True, dimension=t.NETHER, creative=False, dead=False,
                        position=[0,t.Y,0], health=20, air=300, combat="idle", tick=505, onGround=True)
            status = dict(active=True, creativeSeen=False, respawns=0)
            if fault in ("instance","epoch","player"):
                bridge[fault]="wrong"
            elif fault in ("world","dimension","gamemode"):
                host[fault]="wrong"
            elif fault=="health":
                game["dead"]=True
            def ctl(name):
                return {"state":host,"status":{"server":server}}[name]
            with self.subTest(fault=fault), patch.object(t.lab,"owns_control",return_value=True), \
                    patch.object(t.mq,"ctl",side_effect=ctl), \
                    patch.object(t.mq,"call",side_effect=[bridge,game,status]), t.ThreadPoolExecutor(4) as pool:
                if fault=="ok":
                    row = trial.snapshot(True,pool)
                    self.assertEqual((row["tick"],row["gameTick"]),(501,505))
                else:
                    with self.assertRaises(RuntimeError):
                        trial.snapshot(True,pool)

    def test_interventions_are_rejected(self):
        for stream, event in [("events",{"event":"user-input"}), ("events",{"event":"teleport"}),
                              ("events",{"event":"dimension"}),
                              ("input-log",{"origin":"game","kind":"command"}),
                              ("input-log",{"origin":"user","kind":"key"})]:
            with patch.object(t.mq, "ctl", return_value=dict(last=1,events=[dict(seq=1,**event)])), \
                 self.assertRaises(RuntimeError):
                t.audit({stream:0}, [], itinerary=())


if __name__ == "__main__":
    unittest.main()
