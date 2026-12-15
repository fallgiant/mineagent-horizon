"""Offline checks for the supplied corridor. No game or build required."""
import math
import unittest
from unittest.mock import Mock, patch

import door_lab as lab

X, Y, Z = lab.X, lab.Y, lab.Z
CLOSED = (False,)*4
OAK = (True, False, False, False)
IRON = (True, True, True, False)


def cells():
    # Replay the supplied block edits, including overlap at lintels and buttons.
    grid = {}
    for text in lab.fixture():
        op, *args = text.split()
        lo = tuple(map(int, args[:3]))
        hi = tuple(map(int, args[3:6])) if op == "fill" else lo
        state = args[6 if op == "fill" else 3]
        assert math.prod(b-a+1 for a, b in zip(lo, hi)) <= 32768
        for x in range(lo[0], hi[0]+1):
            for y in range(lo[1], hi[1]+1):
                for z in range(lo[2], hi[2]+1):
                    if state == "air":
                        grid.pop((x, y, z), None)
                    else:
                        grid[x, y, z] = "minecraft:"+state
    return [[*p, s] for p, s in grid.items() if X-2 <= p[0] <= X+2 and Z-7 <= p[2] <= Z+1]


def samples():
    for i, (z, gate) in enumerate([(3., CLOSED), (1.5, CLOSED), (.5, CLOSED),
                                   (.5, OAK), (-.4, OAK), (-1.5, OAK), (-1.5, IRON),
                                   (-2.6, IRON), (-3.5, IRON), (-4.5, IRON), (-4.6, IRON)]):
        yield dict(t=i*.2, player=[X+.5, Y, Z+z], gates=gate, dry=True)


class DoorTests(unittest.TestCase):
    def test_geometry_and_broken_halves(self):
        rows = cells()
        self.assertEqual(lab.read_gates(rows), CLOSED)
        for pos in [(X, Y, Z-1), (X, Y+1, Z-4), (X+1, Y+1, Z-3),
                    (X+1, Y+1, Z-5), (X-1, Y, Z-4), (X, Y-1, Z-5)]:
            with self.assertRaises(RuntimeError):
                lab.read_gates([r for r in rows if tuple(r[:3]) != pos])
        row = next(r for r in rows if r[:3] == [X, Y, Z-1])
        row[3] = row[3].replace("open=false", "open=true")
        with self.assertRaisesRegex(RuntimeError, "Split door"):
            lab.read_gates(rows)

    def test_crossing(self):
        c = lab.Crossing()
        for i, row in enumerate(samples()):
            self.assertEqual(c.observe(**row), i == 10)
        self.assertEqual(list(c.proof), ["threshold", "oakOpen", "oakTransit",
                                         "oakExit", "ironPowered", "ironTransit"])

    def test_rejects_shortcuts_and_missing_evidence(self):
        for index, patch_row in [
                (0, dict(gates=OAK)), (3, dict(gates=CLOSED)),
                (4, dict(dry=False)), (5, dict(player=[X+1, Y, Z-1.5])),
                (6, dict(gates=(True, True, False, False))),
                (6, dict(gates=OAK+(True,))), (6, dict(gates=(True, True, True, True))),
                (7, dict(t=3.)), (8, dict(gates=OAK)),
                (9, dict(player=[X+.5, Y+1, Z-4.5]))]:
            with self.subTest(index=index, patch=patch_row), self.assertRaises(RuntimeError):
                c = lab.Crossing()
                for i, row in enumerate(samples()):
                    if i == index:
                        row.update(patch_row)
                    c.observe(**row)

    def test_guarded_setup(self):
        trial = lab.Course(None, None, lab.SEED+1)
        with self.assertRaisesRegex(RuntimeError, "seed"):
            trial.setup()
        trial.seed = lab.SEED
        trial.guard = Mock(return_value=dict(gamemode="survival"))
        trial.control = Mock()
        with patch.object(lab.eye.Trial, "setup"), self.assertRaisesRegex(RuntimeError, "mode"):
            trial.setup()
        self.assertFalse(any("fill " in str(call) for call in trial.control.call_args_list))
        self.assertTrue(trial.header["supplied"])
        self.assertFalse(trial.header["creditsEligible"])
        self.assertEqual(trial.policy, dict(goal="dragon", sightLimitedStronghold=True,
                                           allowBreak=False, allowPlace=False))

    def test_reach_is_read_only_and_rejects_wrong_target_and_epoch(self):
        for mismatch in ("target", "epoch", None):
            trial = lab.Course(None, None, lab.SEED)
            trial.epoch = "owned"
            rows = iter(samples())
            trial.guard = Mock(return_value=dict(gamemode="survival", screen="playing",
                player=dict(position=[X+.5, Y, Z-4.5], flying=False, health=20)))
            trial.audit = Mock()
            trial.gates = lambda: self.row["gates"]
            self.t = 0.

            def native(tool, **kw):
                if tool == "game.get_state":
                    self.row = next(rows)
                    self.t = self.row["t"]
                    return dict(instance=lab.eye.NAME, inWorld=True, creative=False, dead=False,
                                health=20, onGround=True, position=self.row["player"],
                                dimension=lab.eye.OVERWORLD)
                if tool == "mineagent.bridge_status":
                    return dict(instance=lab.eye.NAME, inWorld=True,
                                epoch="other" if mismatch == "epoch" else "owned",
                                adapter=dict(vehicleObserved=True, vehicle=None, vehicleId=None,
                                             motion="water=false lava=false"))
                self.assertEqual(tool, "agent.campaign_status")
                return dict(active=True, creativeSeen=False, respawns=0, phase="endgame",
                            stronghold=dict(target=[X, Z]))
            trial.native = native
            with patch.object(lab.time, "monotonic", lambda: self.t), patch.object(lab.time, "sleep"), \
                    patch.object(lab.eye, "emit"):
                if mismatch:
                    with self.assertRaises(RuntimeError):
                        trial.reach((X+int(mismatch == "target"), Z), 0, 30, {})
                else:
                    trial.reach((X, Z), 0, 30, {})
                    self.assertTrue(trial.audit.called)
                    self.assertIn("ironTransit", trial.proof)


if __name__ == "__main__":
    unittest.main()
