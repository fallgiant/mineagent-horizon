"""Offline overlap proof checks. No sockets, worlds or clients."""
import unittest
from unittest.mock import patch

import iron_overlap_lab as lab

SITE = [lab.X, lab.Y, lab.Z + 1]


def evidence(fuel="coal"):
    receipts = [dict(tick=104, position=SITE, ore="iron_ore", raw=2),
                dict(tick=150, position=SITE, ore="air", raw=3)]
    args = dict(input="minecraft:raw_iron", output="minecraft:iron_ingot", count=2,
                fuel="minecraft:"+fuel, privateFurnace=True, cleanupAfter=True)
    result = dict(requestedOutput=3, collectedOutput=3, placedByHelper=True, phase="cleaned", ownedStations=[],
                  position=", ".join(map(str, SITE)))
    events = [("campaign_started", {}), ("mission_started", {}),
              ("job_started", dict(id="job-1", tool=lab.field.SMELT)),
              ("mission_step_started", dict(tool=lab.field.SMELT, mineWhileLit=lab.ORE, arguments=args)),
              ("iron_overlap_started", lab.ORE), ("iron_overlap_loaded", dict(extra=1)),
              ("furnace_completed", result), ("job_completed", dict(id="job-1", result=result))]
    events.extend([("mission_step_verified", events[3][1]), ("mission_ended", dict(steps=1)),
                   ("campaign_ended", dict(steps=1, phase="attempt_limit"))])
    page = dict(epoch="qa", truncated=False, cursor=20+len(events),
                events=[dict(id=21+i, type=t, data=d) for i, (t, d) in enumerate(events)])
    return page, receipts


class Overlap(unittest.TestCase):
    def test_coal_and_planks(self):
        for fuel in lab.FUEL:
            page, receipts = evidence(fuel)
            proof = lab.verify("qa", 20, page, receipts, fuel)
            self.assertEqual((proof["reloadTicks"], proof["output"]), (46, 3))

    def test_requires_simultaneous_server_predicates(self):
        for after, (ore, count) in enumerate([("iron_ore", 2), ("air", 3)]):
            with patch.object(lab.field, "cmd", return_value=dict(chat=[f"Test passed. Count: {count}"])) as cmd:
                self.assertEqual(lab.probe(SITE, after)["raw"], count)
                pos = lab.field.xyz(SITE)
                cmd.assert_called_once_with(f"execute if block {pos} minecraft:furnace[lit=true] "
                    f"if block {lab.field.xyz(lab.ORE)} minecraft:{ore} "
                    f"if items block {pos} container.0 minecraft:raw_iron")
            for chat in [[], ["Test passed"], ["Test passed. Count: 1"], ["Test failed"]]:
                with patch.object(lab.field, "cmd", return_value=dict(chat=chat)):
                    self.assertIsNone(lab.probe(SITE, after))

    def test_rejects_unproven_or_late_reload(self):
        page, (a, b) = evidence()
        for rows in [[], [a], [b, a], [a, dict(b, position=lab.ORE)], [dict(a, ore="air"), b],
                     [a, dict(b, raw=2)], [a, dict(b, tick=a["tick"]+200)]]:
            with self.assertRaises(RuntimeError):
                lab.verify("qa", 20, page, rows, "coal")

    def test_rejects_wrong_history(self):
        page, receipts = evidence()
        for other in [dict(page, epoch="other"), dict(page, truncated=True),
                      dict(page, events=page["events"][1:]), dict(page, cursor=29)]:
            with self.assertRaises(RuntimeError):
                lab.verify("qa", 20, other, receipts, "coal")
        for i in range(len(page["events"])):
            page, receipts = evidence()
            page["events"][i]["type"] = "other"
            with self.assertRaises(RuntimeError):
                lab.verify("qa", 20, page, receipts, "coal")

    def test_wrong_pin_job_fuel_and_output(self):
        for i, data in [(3, dict(mineWhileLit=SITE)), (5, dict(extra=0)),
                        (6, dict(collectedOutput=2)), (6, dict(placedByHelper=False)),
                        (6, dict(position="another furnace")), (7, dict(id="other"))]:
            page, receipts = evidence()
            page["events"][i]["data"].update(data)
            with self.assertRaises(RuntimeError):
                lab.verify("qa", 20, page, receipts, "coal")
        with self.assertRaises(RuntimeError):
            lab.verify("qa", 20, *evidence("coal"), "oak_planks")

    def test_only_campaign_controls_the_player(self):
        page, receipts = evidence()
        calls = []

        def native(tool, **kwargs):
            calls.append((tool, kwargs))
            if tool == "agent.campaign_status":
                return dict(active=next(active), creativeSeen=False, respawns=0)
            return {"agent.campaign_start": dict(active=True), "game.get_state": dict(cursor=20),
                    "mineagent.bridge_status": dict(epoch="qa"), "agent.wait": page}[tool]

        active = iter([True, True, False])
        host = lambda tick: dict(ticks=tick, gamemode="survival", player=dict(health=20))
        with patch.object(lab, "setup"), patch.object(lab.field_lab.lab, "owns_control", return_value=True), \
                patch.object(lab.field_lab, "session"), patch.object(lab.mq, "call", native), \
                patch.object(lab.field, "guard", side_effect=map(host, [90, 100, 104, 150, 750, 760])), \
                patch.object(lab, "station", return_value=SITE), patch.object(lab, "probe", side_effect=[
                    {k:v for k,v in row.items() if k!="tick"} for row in receipts]), \
                patch.object(lab, "emit"), patch.object(lab.time, "sleep"), \
                patch.object(lab.field, "verify") as verify, patch.object(lab.field, "expect"), \
                patch.object(lab.field, "server_items"), patch.object(lab.field, "cmd", return_value=dict(chat=["Test passed"])):
            self.assertEqual(lab.trial(None, "qa", lambda: False, "coal")["ticks"], 650)
            verify.assert_called_once_with({}, lab.FINISH)
        actions = [(name, args) for name, args in calls if name not in
                   ("mineagent.bridge_status", "agent.wait", "game.get_state", "agent.campaign_status")]
        self.assertEqual(actions, [("agent.campaign_start", lab.POLICY)])
        self.assertFalse(set(lab.POLICY) & {"mineWhileLit", "observedAt", "target", "position"})


if __name__ == "__main__":
    unittest.main()
