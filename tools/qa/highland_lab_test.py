"""Offline terrain, route and scoring checks. No live client."""
from collections import Counter, deque
from itertools import product
import unittest

import highland_lab as lab


def terrain(case):
    world = {}
    for a, b, name in lab.slopes(case):
        for p in product(*(range(i, j+1) for i, j in zip(a, b))):
            point = lab.at(*p)
            if name == "air":
                world.pop(point, None)
            else:
                world[point] = name
    world.update(lab.crop(case))
    return world


def path(case):
    world = terrain(case)
    air = {None, "snow[layers=1]"}
    start = lab.at(0, 0, 0)
    prev = {start: None}
    pending = deque([start])
    goal = lab.at(0, lab.base(case), 65)
    while pending:
        x, y, z = pos = pending.popleft()
        if pos == goal:
            route = []
            while pos:
                route.append(pos)
                pos = prev[pos]
            return route[::-1]
        for dx, dz in [(0, 1), (1, 0), (-1, 0), (0, -1)]:
            for dy in (0, -1, 1):
                q = x+dx, y+dy, z+dz
                if q in prev or not 0 <= q[2]-lab.Z <= 65 or abs(q[0]-lab.X)>8:
                    continue
                if world.get((q[0], q[1]-1, q[2])) in air | {"powder_snow"}:
                    continue
                if all(world.get((q[0], q[1]+h, q[2])) in air for h in range(2)):
                    pending.append(q)
                    prev[q] = pos
    raise AssertionError("No safe path to timber")


def example(case):
    route = path(case)
    frames = []
    for a, b in zip(route, route[1:]):
        for k in range(4):
            point = [x + (y-x)*k/4 + (.5 if j != 1 else 0) for j, (x, y) in enumerate(zip(a, b))]
            frames.append(dict(position=point, health=20, effects=False, tick=len(frames),
                               on_ground=not k))
    frames.append(dict(position=lab.at(.5, lab.base(case), 65.5), health=20,
                       effects=False, on_ground=True, tick=len(frames)))
    log = list(lab.at(0, lab.base(case), 66))
    events = [dict(id=i, type="mission_ended",
                   data=dict(next=dict(kind="scout", lookFor=["spruce_log"]),
                             lastPlanSnapshot=dict(block=list(p))))
              for i, p in enumerate([route[0], route[-30]], 1)]
    events.extend([dict(id=3, type="mission_step_started", data=dict(tool="baritone.mine", observedAt=log)),
                   dict(id=4, type="block_mined", data=dict(pos=log))])
    return frames, events


class Highland(unittest.TestCase):
    def test_clearance_replaces_existing_fleetlab_obstacles(self):
        # Include the flowing water and cobble observed in the failed setup.
        contaminated = [(-30, 156, 7), (-28, 154, 0), lab.at(-25, -28, 75), lab.at(25, 6, -20)]
        changes = {p: [] for p in contaminated}
        for a, b, name in lab.clearance():
            self.assertLessEqual((b[0]-a[0]+1)*(b[1]-a[1]+1)*(b[2]-a[2]+1), 32768)
            self.assertGreater(lab.at(*a)[1], 125)
            for p in contaminated:
                if all(i <= j <= k for i, j, k in zip(lab.at(*a), p, lab.at(*b))):
                    changes[p].append(name)
        self.assertTrue(all(seq == ["stone", "air"] for seq in changes.values()))

    def test_crops_reconstruct_original_materials(self):
        self.assertEqual(Counter(lab.crop("ridge").values()), {
            "stone":1995, "packed_ice":1457, "snow_block":161, "snow[layers=1]":112,
            "coal_ore":98, "iron_ore":40, "ice":2, "gravel":1})
        self.assertEqual(Counter(lab.crop("summit").values()), {
            "snow_block":858, "stone":526, "snow[layers=1]":324, "ice":43,
            "coal_ore":40, "iron_ore":5, "powder_snow":1})
        for case in lab.DROP:
            world = terrain(case)
            rebuilt = {}
            for a, b, name in lab.boxes(lab.crop(case)):
                for p in product(*(range(i, j+1) for i, j in zip(a, b))):
                    self.assertNotIn(p, rebuilt)
                    rebuilt[p] = name
            self.assertEqual(rebuilt, lab.crop(case))
            for (x, y, z), name in rebuilt.items():
                if name in ("gravel", "snow[layers=1]"):
                    self.assertIn((x, y-1, z), world)

    def test_creepers_have_floors_and_headroom(self):
        world = terrain("summit")
        for x, y, z in lab.CAVES:
            self.assertIn(lab.at(x, y-1, z), world)
            self.assertNotIn(lab.at(x, y, z), world)
            self.assertNotIn(lab.at(x, y+1, z), world)
            self.assertTrue(any(lab.at(x, h, z) in world for h in range(y+2, 6)))

    def test_requires_independent_discovery(self):
        self.assertFalse({"x","y","z","destination","lookFor","heading","waypoints"} & lab.POLICY.keys())
        for case in lab.DROP:
            world = terrain(case)
            self.assertEqual({p for p, b in world.items() if b.endswith("_log")}, lab.logs(case))
            self.assertTrue(all(z-lab.Z > 56 for (x, y, z), b in world.items() if b.startswith("spruce")))
            self.assertTrue(all(world[x, y-1, z] == "grass_block" for x, y, z in lab.logs(case)
                                if y == lab.Y+lab.base(case)))

    def test_walkable_both_cases(self):
        for case in lab.DROP:
            result = lab.verify(case, *example(case))
            self.assertEqual(result["drop"], -lab.base(case))

    def test_reject_gaps_damage_and_cliff(self):
        for values in [dict(tick=300), dict(health=19), dict(effects=True),
                       dict(position=lab.at(0, -8, 7)), dict(position=lab.at(11, -5, 25))]:
            frames, events = example("ridge")
            frames[30].update(values)
            with self.assertRaises(RuntimeError):
                lab.verify("ridge", frames, events)

    def test_new_pin_requires_proven_conversion_of_previous_pickup(self):
        frames, events = example("ridge")
        original = events[-1]["data"]["pos"]
        second = next(q for q in lab.logs("ridge") if tuple(original) != q)
        more = [dict(id=5, type="mission_step_verified", data=dict(tool="baritone.mine", observedAt=original)),
                dict(id=6, type="crafting_completed", data=dict(completed=[dict(item="minecraft:spruce_planks", verifiedGain=4)])),
                dict(id=7, type="mission_step_started", data=dict(tool="baritone.mine", observedAt=second)),
                dict(id=8, type="block_mined", data=dict(pos=second))]
        self.assertEqual(len(lab.verify("ridge", frames, events+more)["harvested"]), 2)
        for i in range(len(more)):
            with self.assertRaises(RuntimeError):
                lab.verify("ridge", frames, events+more[:i]+more[i+1:])

    def test_requires_decisions_and_pinned_harvest(self):
        frames, events = example("summit")
        for i in range(len(events)):
            with self.assertRaises(RuntimeError):
                lab.verify("summit", frames, events[:i]+events[i+1:])
        events[-1]["data"]["pos"] = list(lab.at(12, -10, 28))
        with self.assertRaises(RuntimeError):
            lab.verify("summit", frames, events)


if __name__ == "__main__":
    unittest.main()
