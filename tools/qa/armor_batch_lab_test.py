"""Offline proof and handoff tests. No game access."""
from copy import deepcopy
import unittest
from unittest.mock import patch, call

import armor_batch_lab as lab

SITE = [lab.X+1, lab.Y, lab.Z]


def history():
    items = deepcopy(lab.ITEMS)
    step = dict(tool=lab.field.CRAFT, kind="craft",
                arguments=dict(items=items, autoCraftingTable=True, cleanupPlacedTable=True),
                verify=[dict(i, kind="inventory") for i in items])
    cleanup = dict(phase="cleaned", position=", ".join(map(str, SITE)), station=lab.TABLE,
                   placementClicks=0, placedByHelper=True, ownedStations=[])
    result = dict(phase="completed", requested=items, cleanup=cleanup, cleanupComplete=True,
                  completed=[dict(index=i, item=a["item"], requestedGain=1, verifiedGain=1)
                             for i, a in enumerate(items)], ownedTable=None, ownedStations=[])
    data = dict(campaign_started={}, mission_started={}, job_started=dict(id="j", tool=lab.field.CRAFT),
                mission_step_started=step, crafting_started=dict(items=items), crafting_completed=result,
                job_completed=dict(id="j", result=result), mission_step_verified=step,
                mission_ended=dict(steps=1), campaign_ended=dict(steps=1, phase="attempt_limit"))
    events = [dict(type=t, data=deepcopy(v), id=i) for i, (t, v) in enumerate(data.items(), 11)]
    return dict(events=events, epoch="e", truncated=False, cursor=10+len(events))


class ArmorBatch(unittest.TestCase):
    def test_server_stat_criteria(self):
        for criterion in lab.STATS.values():
            self.assertRegex(criterion, r"^minecraft[.][a-z_]+:minecraft[.][a-z_]+$")

    def test_batch(self):
        self.assertEqual(len(lab.verify("e", 10, history(), SITE)["crafted"]), 4)
        self.assertEqual(lab.KIT["iron_ingot"], 8+7+5+4)
        self.assertFalse(set(lab.KIT).intersection(lab.ARMOR.values()))

    def test_broken_history(self):
        for reason in ("gap", "truncated", "changed_epoch", "duplicate_job", "missing_step", "job_id",
                       "split", "unverified", "missing_site", "relocated", "stranded", "gain", "borrowed"):
            page = history()
            events = page["events"]
            site = SITE
            result = events[5]["data"]
            if reason == "gap":
                events[4]["id"] += 1
            elif reason == "truncated":
                page["truncated"] = True
            elif reason == "changed_epoch":
                page["epoch"] = "another"
            elif reason == "duplicate_job":
                events.insert(4, deepcopy(events[2]))
                page["cursor"] += 1
                for i, e in enumerate(events, 11):
                    e["id"] = i
            elif reason == "missing_step":
                events[7]["type"] = "other"
            elif reason == "job_id":
                events[6]["data"]["id"] = "foreign"
            elif reason == "split":
                events[3]["data"]["arguments"]["items"].pop()
            elif reason == "unverified":
                events[3]["data"]["verify"].pop()
            elif reason == "missing_site":
                site = None
            elif reason == "relocated":
                result["cleanup"]["position"] = "1, 2, 3"
            elif reason == "stranded":
                result["ownedStations"] = [SITE]
            elif reason == "gain":
                result["completed"][-1]["verifiedGain"] = 0
            else:
                result["cleanup"]["placedByHelper"] = False
            events[6]["data"]["result"] = deepcopy(result)
            with self.subTest(reason=reason), self.assertRaises(RuntimeError):
                lab.verify("e", 10, page, site)

    def check_finish(self, reject=None):
        def command(text):
            return {"chat": ["Test failed" if reject and reject in text else "Test passed"]}
        with patch.object(lab, "station", return_value=None), patch.object(lab.mq, "ctl", return_value=dict(screen="playing")), \
                patch.object(lab.field, "server_items") as slots, patch.object(lab.field, "cmd", command), \
                patch.object(lab.field, "inventory"), patch.object(lab.field, "expect"):
            result = lab.finish(SITE)
            self.assertEqual(slots.call_args_list[-4:], [call(item, 1, slots="armor."+slot)
                                                         for slot, item in lab.ARMOR.items()])
            return result

    def test_independent_server_proofs(self):
        result = self.check_finish()
        self.assertEqual(len(result["server"]), 7)
        self.assertEqual(result["placements"], 1)
        for key in [*lab.STATS, "unless entity"]:
            with self.subTest(receipt=key), self.assertRaises(RuntimeError):
                self.check_finish(key)

    def test_campaign_is_the_only_control_after_handoff(self):
        calls = []
        states = iter([True, True, False])

        def native(tool, **kw):
            calls.append((tool, kw))
            if tool == "agent.campaign_status":
                return dict(active=next(states), creativeSeen=False, respawns=0)
            return {"agent.campaign_start": dict(active=True), "game.get_state": dict(cursor=10),
                    "mineagent.bridge_status": dict(epoch="e"), "agent.wait": history()}[tool]

        state = lambda t: dict(ticks=t, gamemode="survival", player=dict(health=20))
        with patch.object(lab, "setup"), patch.object(lab.field_lab.lab, "owns_control", return_value=True), \
                patch.object(lab.field_lab, "session"), patch.object(lab.mq, "call", native), \
                patch.object(lab.field, "guard", side_effect=map(state, [5, 10, 16, 100, 110])), \
                patch.object(lab, "station", side_effect=[SITE, SITE, None]), patch.object(lab.field, "expect") as seen, \
                patch.object(lab, "emit"), patch.object(lab.time, "sleep"), patch.object(lab, "finish", return_value={}) as finish:
            self.assertEqual(lab.trial(None, "e", lambda: False)["ticks"], 95)
            seen.assert_called_once_with(SITE, "crafting_table")
            finish.assert_called_once_with(SITE)
        controls = [v for v in calls if v[0] not in {"mineagent.bridge_status", "game.get_state",
                                                    "agent.wait", "agent.campaign_status"}]
        self.assertEqual(controls, [("agent.campaign_start", lab.POLICY)])
        self.assertNotIn("items", lab.POLICY)

    def test_cancel_before_reset(self):
        with patch.object(lab, "setup") as setup, self.assertRaises(RuntimeError):
            lab.trial(None, "e", lambda: True)
        setup.assert_not_called()


if __name__ == "__main__":
    unittest.main()
