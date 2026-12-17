"""Offline S23 diamond pickup and bounce evidence checks."""
import unittest
import diamond_pack_lab as qa


def trace(case="gallery", bounce=False):
    events = []
    rows = []
    def event(kind, **data):
        events.append(dict(id=len(events)+1, type=kind, data=data))
    def row(cobble, diamonds=0):
        rows.append(dict(tick=100+4*len(rows), cursor=len(events), pos=qa.START, ground=True,
                         hp=20, air=300, wet=False, food=20, cobble=cobble, diamonds=diamonds,
                         empty=[10] if cobble==192 and not diamonds else [],
                         stacks=[5,8,9,10] if cobble==256 else [5,8,9]))
    def drop():
        event("packing_discard_requested", slot=10, item="minecraft:cobblestone",count=64)
    row(256)
    event("campaign_started")
    drop()
    row(192)
    event("mission_step_started",tool="baritone.mine",observedAt=qa.ORE)
    row(192)
    if bounce:
        row(256)
    event("block_mined",pos=qa.ORE)
    if bounce:
        drop()
        row(192)
    event("mission_step_verified",tool="baritone.mine",observedAt=qa.ORE)
    row(192,1)
    return case, rows, "test", dict(epoch="test",cursor=len(events),truncated=False,events=events)


class DiamondPack(unittest.TestCase):
    def test_s23_exact_pressure(self):
        self.assertEqual(36,len(qa.PICKS)+sum((n+63)//64 for n in qa.BAG.values()))
        self.assertEqual(qa.KIT["cobblestone"],256)
        self.assertEqual(qa.KIT["stone_pickaxe"],2)
        self.assertEqual(qa.PICKS[2],("iron_pickaxe",250,62))
        self.assertEqual(qa.clearance("shaft"),(qa.X,qa.Y+5,qa.Z))
        self.assertEqual(qa.clearance("gallery"),(qa.X+4,qa.Y+1,qa.Z))
        self.assertNotIn("observedAt",qa.GOAL)

    def test_gallery_and_shaft(self):
        for case in qa.CASES:
            self.assertEqual(qa.verify(*trace(case))["drops"],1)
        self.assertEqual(qa.verify(*trace("shaft",True))["drops"],2)
        with self.assertRaises(RuntimeError):
            qa.verify(*trace("gallery",True))

    def test_second_request_requires_observed_bounce(self):
        args = trace("shaft",True)
        del args[1][3]
        with self.assertRaises(RuntimeError):
            qa.verify(*args)

    def test_mining_without_receipt_fails(self):
        for data in (dict(diamonds=0,empty=[10]),dict(hp=19),dict(wet=True),
                     dict(cobble=128),dict(ground=False)):
            args = trace()
            args[1][-1].update(data)
            with self.assertRaises(RuntimeError):
                qa.verify(*args)
        for i in (2,3,4):
            args = trace()
            args[3]["events"][i]["type"] = "idle"
            with self.assertRaises(RuntimeError):
                qa.verify(*args)

    def test_observed_diamond_does_not_extend_verification_deadline(self):
        args = trace("shaft")
        rows, page = args[1], args[3]
        row = dict(rows[-1], cursor=4, tick=rows[0]["tick"]+qa.TICK_LIMIT)
        self.assertFalse(qa.finished(rows[0],row,page))
        self.assertTrue(qa.finished(rows[0],dict(row,cursor=5),page))
        row["tick"] += 1
        self.assertTrue(qa.finished(rows[0],row,page))
        rows.append(dict(row,cursor=5))
        with self.assertRaisesRegex(RuntimeError,"Timed out awaiting pinned diamond verification"):
            qa.verify(*args)

    def test_rejects_nonspoil_and_wrong_slot(self):
        for data in (dict(slot=9),dict(slot=5),dict(count=32),dict(item="minecraft:iron_pickaxe")):
            args = trace()
            args[3]["events"][1]["data"].update(data)
            with self.assertRaises(RuntimeError):
                qa.verify(*args)

    def test_rejects_missing_or_stale_history(self):
        for data in (dict(cursor=2),dict(epoch="other"),dict(truncated=True)):
            args = trace()
            args[3].update(data)
            with self.assertRaises(RuntimeError):
                qa.verify(*args)


if __name__ == "__main__":
    unittest.main()
