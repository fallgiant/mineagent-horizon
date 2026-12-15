"""Offline evidence and disposal tests. No game or socket access."""
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import reserve_lab as r


def evidence():
    events = []
    for p in (r.GRAVEL, r.ORE):
        data = dict(tool="baritone.mine", observedAt=p)
        if p == r.GRAVEL:
            data.update(ignitionReserve=True, noTerrainEdits=True)
        events.append(dict(id=11+len(events), type="mission_step_started", data=data))
        events.append(dict(id=11+len(events), type="block_mined", data=dict(pos=p)))
    page = dict(epoch="lab", cursor=14, truncated=False, events=events)
    pickup = dict(tick=40, raw_iron=0, gravel=1, flint=0)
    return page, pickup, dict(pickup, tick=130, raw_iron=1)


class Reserve(unittest.TestCase):
    def test_both_real_drop_outcomes(self):
        page, pickup, final = evidence()
        self.assertEqual(r.verify("lab", 10, page, pickup, final)["drop"], "gravel")
        for row in (pickup, final):
            row.update(gravel=0, flint=1)
        self.assertEqual(r.verify("lab", 10, page, pickup, final)["drop"], "flint")

    def test_missing_misordered_or_stale_history(self):
        page, pickup, final = evidence()
        for change in (dict(epoch="other"), dict(truncated=True), dict(cursor=15),
                       dict(events=page["events"][1:])):
            with self.assertRaises(RuntimeError):
                r.verify("lab", 10, dict(page, **change), pickup, final)
        for i, change in ((0, dict(ignitionReserve=False)), (0, dict(noTerrainEdits=False)),
                          (1, dict(pos=r.ORE)), (2, dict(observedAt=r.GRAVEL)), (3, dict(pos=r.GRAVEL))):
            page, pickup, final = evidence()
            page["events"][i]["data"].update(change)
            with self.assertRaises(RuntimeError):
                r.verify("lab", 10, page, pickup, final)

    def test_inventory_without_distinct_pickups_cannot_pass(self):
        page, pickup, final = evidence()
        for row in (None, dict(pickup, raw_iron=1), dict(pickup, gravel=0),
                    dict(pickup, flint=1), dict(pickup, tick=130)):
            with self.assertRaises(RuntimeError):
                r.verify("lab", 10, page, row, final)
        for row in (dict(final, gravel=0), dict(final, raw_iron=0)):
            with self.assertRaises(RuntimeError):
                r.verify("lab", 10, page, pickup, row)

    def test_equipping_skips_only_inventory_frames_and_keeps_identity_checks(self):
        server = dict(address="local", players=["CourseQA2"], name="CourseQA2",
                      dimension=r.lab.credits.OVERWORLD)
        bridge = dict(instance=r.NAME, inWorld=True, player="CourseQA2", epoch="lab")
        host = dict(gamemode="survival", player=dict(health=20), world=r.lab.WORLD,
                    dimension=r.lab.credits.OVERWORLD, screen="inventory", ticks=15)
        playing = dict(host, screen="playing", ticks=20)

        def observe(frame=host, link=bridge, peer=server):
            with patch.object(r.lab, "owns_control", return_value=True), \
                    patch.object(r.mq, "ctl", side_effect=[frame, dict(server=peer), playing, dict(server=server)]), \
                    patch.object(r.mq, "call", side_effect=[link, bridge]), patch.object(r.time, "sleep"):
                return r.playing_tick(Mock(), "lab", lambda: False)

        self.assertEqual(observe(), 20)
        for changes in [dict(frame=dict(host, screen="container")), dict(frame=dict(host, world="other")),
                        dict(frame=dict(host, gamemode="creative")), dict(link=dict(bridge, epoch="other")),
                        dict(peer=dict(server, players=["CourseQA2","Other"]))]:
            with self.assertRaises(RuntimeError):
                observe(**changes)
        with patch.object(r.time, "monotonic", side_effect=[0, 6]), self.assertRaises(RuntimeError):
            observe()

    def test_lost_evidence_still_disposes_the_private_world(self):
        with tempfile.TemporaryDirectory() as home:
            cache = Path(home)
            (cache/"horizon-resources.json").touch()
            old = r.mq.RUN
            client = Mock()
            with patch.multiple(r.lab, CACHE=cache, RESOURCES=cache, private_display=Mock(),
                                build=Mock(), copy_world=Mock(), launch=Mock(return_value=client),
                                wait_course=Mock(), shutdown=Mock()), \
                    patch.object(r.field, "INSTANCE", r.NAME), patch.object(r.mq, "INSTANCE", r.NAME), \
                    patch.object(r.field_lab, "session", return_value="epoch"), \
                    patch.object(r, "trial", side_effect=RuntimeError("no proof")):
                with self.assertRaisesRegex(RuntimeError, "no proof"):
                    r.run("version", lambda: False)
                r.lab.shutdown.assert_called_once_with(client, r.NAME)
            self.assertEqual(old, r.mq.RUN)
            self.assertFalse(list(cache.glob("reserve-*")))


if __name__ == "__main__":
    unittest.main()
