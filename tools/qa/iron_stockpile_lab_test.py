"""Offline server and campaign proof checks for the supplied armor replay."""
import itertools
import unittest
from unittest.mock import patch
from contextlib import ExitStack

import iron_stockpile_lab as lab


def evidence(extra=2):
    receipts = [dict(tick=10, extra=0, remaining=8),
                dict(tick=65 if extra else 235, extra=extra, remaining=None if extra else 7)]
    step = dict(tool=lab.field.SMELT, arguments=lab.ARGS.copy())
    result = dict(requestedOutput=8, collectedOutput=8, placedByHelper=True,
                  phase="cleaned", ownedStations=[], position=", ".join(map(str, lab.SITE)))
    events = [("campaign_started", {}), ("mission_started", {}),
              ("job_started", dict(id="job-1", tool=lab.field.SMELT)), ("mission_step_started", step)]
    if extra:
        events.extend([("iron_overlap_started", lab.FACE[0]), ("iron_overlap_stockpiled", dict(extra=extra))])
    events.extend([("furnace_completed", result), ("job_completed", dict(id="job-1", result=result)),
                   ("mission_step_verified", step), ("mission_ended", dict(steps=1)),
                   ("campaign_ended", dict(steps=1, phase="attempt_limit"))])
    page = dict(epoch="qa", truncated=False, cursor=20+len(events),
                events=[dict(id=21+i, type=t, data=d) for i, (t, d) in enumerate(events)])
    return page, receipts


class Stockpile(unittest.TestCase):
    def test_water_backing_is_only_control_delta(self):
        def cells(case):
            blocks = {}
            for a, b, name in lab.terrain(case):
                for p in itertools.product(*(range(i, j+1) for i, j in zip(a, b))):
                    blocks[p] = name
            return blocks

        dry, wet = cells("vein"), cells("unsafe")
        self.assertEqual({p for p in dry if dry[p] != wet[p]}, {(0, 0, 2), (0, 1, 2)})
        self.assertEqual(sorted(lab.at(*p) for p, v in dry.items() if v == "iron_ore"), sorted(lab.VEIN))
        for y in (0, 1):
            self.assertEqual(wet[0, y, 2], "water")
            self.assertEqual([dry[x, y, z] for x, z in ((0, 0), (0, -1), (1, 0), (-1, 0))],
                             ["air", "air", "stone", "stone"])

    def test_simultaneous_receipts(self):
        for extra in (0, 1, 2):
            reply = dict(chat=[f"Test passed. Count: {extra or 8}"])
            with patch.object(lab.field, "cmd", return_value=reply) as cmd:
                self.assertEqual(lab.probe(extra)["extra"], extra)
                cmd.assert_called_once()
                query = cmd.call_args.args[0]
                self.assertTrue(query.startswith(f"execute if block {lab.field.xyz(lab.SITE)} minecraft:furnace[lit=true]"))
                self.assertIn("container.0 minecraft:raw_iron", query)
                self.assertIn(("if" if extra else "unless")+" items entity @s container.* minecraft:raw_iron", query)
                for i, p in enumerate(lab.FACE):
                    self.assertIn("if block "+lab.field.xyz(p)+" minecraft:"+("air" if i < extra else "iron_ore"), query)
                self.assertNotIn(" run ", query)
        for chat in ([], ["Test failed"], ["Test passed. Count: 2"], ["Test passed"]):
            with patch.object(lab.field, "cmd", return_value=dict(chat=chat)):
                self.assertIsNone(lab.probe(1))

    def test_one_or_two_drops_and_unsafe_control(self):
        for extra in (0, 1, 2):
            page, rows = evidence(extra)
            case = "vein" if extra else "unsafe"
            self.assertEqual(lab.verify("qa", 20, page, rows, case)["extra"], extra)
            with self.assertRaises(RuntimeError):
                lab.verify("qa", 20, page, rows, "unsafe" if extra else "vein")

    def test_late_or_missing_overlap(self):
        page, (a, b) = evidence()
        for rows in ([], [a], [b, a], [dict(a, remaining=7), b], [a, dict(b, extra=1)],
                     [a, dict(b, tick=1610)], [a, dict(b, extra=3)]):
            with self.assertRaises(RuntimeError):
                lab.verify("qa", 20, page, rows, "vein")
        page, (a, b) = evidence(0)
        with self.assertRaises(RuntimeError):
            lab.verify("qa", 20, page, [a, dict(b, remaining=8)], "unsafe")

    def test_reject_reload_interruption_or_wrong_site(self):
        for name in ("iron_overlap_loaded", "block_mined", "job_started", "workshop_interrupted",
                     "iron_overlap_started", "navigation_started"):
            page, rows = evidence(0)
            page["cursor"] += 1
            page["events"].append(dict(id=page["cursor"], type=name, data={}))
            with self.assertRaises(RuntimeError):
                lab.verify("qa", 20, page, rows, "unsafe")
        for index, values in [(5, dict(extra=1)), (6, dict(collectedOutput=7)),
                              (6, dict(position="other")), (7, dict(id="other"))]:
            page, rows = evidence()
            page["events"][index]["data"].update(values)
            with self.assertRaises(RuntimeError):
                lab.verify("qa", 20, page, rows, "vein")

    def test_disposable_trial_has_no_steering_after_handoff(self):
        for extra in (0, 2):
            page, _ = evidence(extra)
            case = "vein" if extra else "unsafe"
            with ExitStack() as stack:
                def mock(obj, key, **kwargs):
                    return stack.enter_context(patch.object(obj, key, **kwargs))

                mock(lab, "setup")
                mock(lab, "emit")
                mock(lab.time, "sleep")
                mock(lab.field_lab.lab, "owns_control", return_value=True)
                mock(lab.field_lab, "session")
                mock(lab.field, "guard", side_effect=[
                    dict(ticks=tick, gamemode="survival", player=dict(health=20))
                    for tick in [0, 10, 235, 1620, 1625]])
                mock(lab.field, "counts", side_effect=[{}, dict(raw_iron=extra), dict(raw_iron=extra)])
                mock(lab.field, "expect")
                mock(lab.field, "inventory")
                mock(lab.field, "server_items")
                cmd = mock(lab.field, "cmd", side_effect=[
                    dict(chat=["Test passed. Count: 8"]), dict(chat=[f"Test passed. Count: {extra or 7}"]),
                    dict(chat=["Test passed"])])
                mock(lab.mq, "ctl", return_value=dict(blocks=[lab.SITE + ["minecraft:furnace[lit=true]"]]))
                active = iter([True, True, False])

                def call(tool, **args):
                    if tool == "agent.campaign_status":
                        return dict(active=next(active), creativeSeen=False, respawns=0)
                    return {"mineagent.bridge_status": dict(epoch="qa"), "game.get_state": dict(cursor=20),
                            "agent.campaign_start": dict(active=True), "agent.wait": page}[tool]

                bridge = mock(lab.mq, "call", side_effect=call)
                result = lab.trial(None, "qa", lambda: False, case)
                self.assertEqual(result["extra"], extra)
                self.assertEqual([c.kwargs for c in bridge.call_args_list if c.args[0] == "agent.campaign_start"],
                                 [lab.POLICY])
                self.assertTrue(all(c.args[0].startswith("execute ") and " run " not in c.args[0]
                                    for c in cmd.call_args_list))

    def test_requires_complete_history(self):
        page, rows = evidence()
        for other in (dict(page, epoch="other"), dict(page, truncated=True),
                      dict(page, events=page["events"][1:]), dict(page, cursor=29)):
            with self.assertRaises(RuntimeError):
                lab.verify("qa", 20, other, rows, "vein")


if __name__ == "__main__":
    unittest.main()
