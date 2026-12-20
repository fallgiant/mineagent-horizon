"""Offline gallery evidence and guard tests."""
from copy import deepcopy
from unittest import TestCase
from unittest.mock import Mock
import gallery_lab as g


def ring(n):
    cells=[]
    for i in range(-2,3):
        for j in range(-2,3):
            if max(abs(i),abs(j))==2 and min(abs(i),abs(j))<2:
                cells.append([i,3,j,f"minecraft:end_portal_frame[eye={str(len(cells)<n).lower()},facing=east]"])
    if n==12:
        cells.extend([[i,3,j,"minecraft:end_portal"] for i in range(-1,2) for j in range(-1,2)])
    return cells


def evidence():
    return [dict(event="trial",seed=str(g.SEED),version="test",seconds=90,kit=g.Gallery.kit,**g.Gallery.header),
            dict(event="equipped",slots={slot:item for slot,(_,item) in g.Gallery.gear.items()}),
            dict(event="handoff",player=[-333.5,-24,-1375.5],eyes=12,piece=True),
            dict(event="step",elapsed=29,health=20,eyes=12,player=[1,4,2],ring=g.ring(ring(2))),
            dict(event="step",elapsed=31,health=19,eyes=2,player=[1,4,2],ring=g.ring(ring(12))),
            dict(event="arrival",elapsed=34,health=18,player=[100,49,0],eyes=2,transitions=1,
                 dimension=g.END,fromDimension=g.GROUND,trace={"events":35,"input-log":200}),
            dict(event="shutdown",exitCode=0),
            dict(event="passed",supplied=True,creditsEligible=False,remaining=2,eyesUsed=10,seconds=34)]


class Tests(TestCase):
    def test_choose_interior_over_exposed_roof(self):
        cells=[[x,y,z,"minecraft:mossy_stone_bricks"] for y in (-19,-24)
               for x in range(-335,-331) for z in range(-1378,-1374)]
        self.assertEqual(g.landing(cells),[-333.5,-23,-1375.5])
        with self.assertRaises(RuntimeError):
            g.landing([q for q in cells if q[1]==-19])

    def test_room_cannot_count_as_discovery(self):
        rows=evidence()
        rows[0]["case"]="portal_room"
        rows[2]["player"]=[-295.5,-21,-1378.5]
        self.assertEqual(g.audit(rows,True)["eyesUsed"],10)
        self.assertRaises(RuntimeError,g.audit,rows)
        self.assertRaises(RuntimeError,g.audit,evidence(),True)
        floor=[[0,1,-6,"minecraft:stone_bricks"]]
        self.assertEqual(g.room_landing(ring(0)+floor),[.5,2,-5.5])
        self.assertRaises(RuntimeError,g.room_landing,ring(12)+floor)
        for extra in [[0,3,-6,"stone"],[1,2,-6,"lava"]]:
            self.assertRaises(RuntimeError,g.room_landing,ring(0)+floor+[extra])

    def test_live_arrival_before_json_roundtrip(self):
        rows = evidence()
        state = dict(gamemode="survival", screen="playing",
                     player=dict(health=18, flying=False, position=[100.5,49,.5]))
        rows[5]["player"] = g.arrival_position(state)
        self.assertEqual(g.audit(rows)["eyesUsed"], 10)
        state["player"]["position"][1] = float("nan")
        self.assertRaises(RuntimeError, g.arrival_position, state)

    def test_necessary_receipts(self):
        self.assertEqual(g.audit(evidence())["eyesUsed"],10)
        for i,change in [(0,dict(creditsEligible=True)),(1,dict(slots={})),(2,dict(eyes=11)),
                         (3,dict(eyes=11)),(3,dict(ring=None)),(4,dict(eyes=3)),
                         (4,dict(ring=g.ring(ring(11)))),(5,dict(eyes=5)),(5,dict(transitions=2)),
                         (5,dict(dimension=g.GROUND)),(6,dict(exitCode=1)),(7,dict(seconds=11))]:
            changed=deepcopy(evidence())
            changed[i].update(change)
            with self.subTest(i=i,change=change), self.assertRaises(RuntimeError):
                g.audit(changed)

    def test_speed_receipt_does_not_relax_time_or_activation(self):
        for rate in (40, 60, 100, 200, 400, 1000):
            rows = evidence()
            speed = dict(rate=rate, multiplier=rate/20)
            rows[2]["speed"] = rows[-1]["speed"] = speed
            self.assertEqual(g.audit(rows)["speed"], speed)
            for i, change in ((0, dict(seconds=33)), (4, dict(ring=g.ring(ring(12)[:-1]))),
                              (5, dict(transitions=0)), (-1, dict(speed=dict(rate=80, multiplier=4)))):
                bad = deepcopy(rows)
                bad[i].update(change)
                self.assertRaises(RuntimeError, g.audit, bad)
            rows[2].pop("speed")
            self.assertRaises(RuntimeError, g.audit, rows)
        for bad in (None, {}, dict(rate=80, multiplier=4), dict(rate=100, multiplier=4), dict(rate=True, multiplier=1),
                    dict(rate=200, multiplier=10, extra=True)):
            rows = evidence()
            rows[2]["speed"] = rows[-1]["speed"] = bad
            self.assertRaises(RuntimeError, g.audit, rows)

    def test_last_eye_must_have_an_inventory_receipt_before_crossing(self):
        t = g.Gallery(Mock(), None, 1)
        proof = g.Proof()
        rows = evidence()
        t.speed = None
        self.assertEqual(t.sample_delay(proof), .15)
        t.speed = dict(rate=200, multiplier=10)
        self.assertAlmostEqual(t.sample_delay(proof), .015)
        proof.observe(rows[3])
        self.assertEqual(t.sample_delay(proof), 0)
        before = dict(inventory=[dict(item="minecraft:ender_eye", count=3)])
        t.count = Mock(return_value=3)
        frame = rows[4]["ring"]
        self.assertEqual(t.eye_receipt(before, g.ring(ring(11)), proof), 3)
        t.count.assert_not_called()
        proof.observe(dict(rows[4], eyes=t.eye_receipt(before, frame, proof)))
        self.assertFalse(proof.active)
        self.assertRaises(RuntimeError, proof.finish, rows[5])
        t.count.return_value = 2
        proof.observe(dict(rows[4], elapsed=32, eyes=t.eye_receipt(before, frame, proof)))
        self.assertEqual(proof.finish(rows[5])["eyesUsed"], 10)

    def test_missing_cells_cannot_activate(self):
        self.assertIsNone(g.ring(ring(2)[:-1]))
        self.assertEqual(g.ring(ring(12)[:-1])["active"],8)
        self.assertEqual(g.ring(ring(0))["filled"],0)

    def test_forbids_teleport_and_repeated_or_wrong_transitions(self):
        t=g.Gallery(Mock(),None,1)
        t.crossings=0
        def observe(kind,dest=g.END):
            ev={"event":kind,"seq":1,"from":g.GROUND,"to":dest}
            t.control=Mock(return_value={"last":1,"events":[ev]})
            t.trace({"events":0})
        for e in ("teleport","death","world","user-input"):
            with self.assertRaises(RuntimeError):
                observe(e)
        with self.assertRaises(RuntimeError):
            observe("dimension","minecraft:the_nether")
        observe("dimension")
        with self.assertRaises(RuntimeError):
            observe("dimension")

    def test_no_external_control_after_handoff(self):
        t=g.Gallery(Mock(),None,1)
        for origin,kind in [("game","command"),("user","movement")]:
            t.control=Mock(return_value={"last":1,"events":[dict(seq=1,origin=origin,kind=kind)]})
            with self.assertRaises(RuntimeError):
                t.trace({"input-log":0})


class SearchRetirement(TestCase):
    def test_exhaustion_needs_both_elapsed_time_and_failed_retries(self):
        row = dict(room=dict(roomSearch=368, roomBudget=368, roomBudgetExhausted=True),
                   phase="retrying", plan="locate", eyes=12, elapsed=610, failures=20)
        for change in (dict(room={}), dict(room=dict(row["room"], roomBudget=372)),
                       dict(eyes=11), dict(action="baritone.goto"), dict(threats=["mob"]),
                       dict(ring={"active": False}), dict(phase="exploring")):
            e = g.Exhaustion()
            self.assertFalse(e.stalled(row))
            self.assertFalse(e.stalled(dict(row, elapsed=639, failures=31)))
            self.assertFalse(e.stalled(dict(row, **change, elapsed=640, failures=32)))
            self.assertFalse(e.stalled(dict(row, elapsed=641, failures=33)))
        e = g.Exhaustion()
        self.assertFalse(e.stalled(row))
        self.assertFalse(e.stalled(dict(row, elapsed=640, failures=29)))
        self.assertTrue(e.stalled(dict(row, elapsed=643, failures=30)))
