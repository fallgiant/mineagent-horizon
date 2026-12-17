"""Offline movement evidence acceptance with no client access."""
import unittest
from unittest.mock import patch

import surface_parkour_lab as p


def trace(case):
    frames = []
    for i in range(49):
        x = .5+i*.25
        z = max(0., min((x-.5)*1.1, 6., (14-x)*1.1)) if case == "deep" else 0.
        h = 0.
        if case == "shallow":
            h = max(0., 1.-((x-7.)/1.65)**2)
        elif case == "walk" and 6 <= x < 8:
            h = -min(1., (x-5.75)*1.8, (8-x)*1.8)
        frames.append(dict(tick=i, health=20, effects=False, on_ground=h==0.,
                           position=[p.X+x, p.Y+h, p.Z+.5+z]))
    plan = dict(strategy="approach_field", task="goto", target=[p.X+14,p.Y,p.Z],
                surface=case!="walk", allowParkour=case!="walk", next=None,
                jumps=int(case=="shallow"), broken=0, placed=0)
    return frames, [plan]


class Surface(unittest.TestCase):
    def test_three_cases(self):
        for case in p.DEPTH:
            self.assertEqual(p.verify(case, *trace(case))["crossingTicks"], 36)

    def test_no_scripted_or_unobserved_shortcuts(self):
        for change in (dict(strategy="change_bearing"), dict(target=None), dict(surface=False),
                       dict(jumps=0),dict(placed=1),dict(broken=1)):
            frames, plans = trace("shallow")
            plans[0].update(change)
            with self.assertRaises(RuntimeError):
                p.verify("shallow", frames, plans)

    def test_damage_missed_tick_floor_contact_or_illegal_detour(self):
        for case in ("shallow","deep"):
            for change in (dict(health=19),dict(tick=900),dict(effects=True),
                           dict(position=[p.X+7,p.Y-1,p.Z+.5])):
                frames, plans = trace(case)
                frames[26].update(change)
                with self.assertRaises(RuntimeError):
                    p.verify(case, frames, plans)

    def test_deep_and_disabled_cases_must_reject_shortcut(self):
        for case in ("deep","walk"):
            with self.assertRaises(RuntimeError):
                p.verify(case, trace("shallow")[0], trace(case)[1])

    def test_require_far_bank(self):
        frames, plans = trace("shallow")
        with self.assertRaises(RuntimeError):
            p.verify("shallow", frames[:34], plans)

    def test_wrong_instance_guard(self):
        with patch.object(p.field, "INSTANCE", "wrong"), patch.object(p.field_lab.lab, "launch") as launch:
            with self.assertRaises(RuntimeError):
                p.disposable("version", lambda: False, scenario=p.trial)
            launch.assert_not_called()


if __name__ == "__main__":
    unittest.main()
