"""Offline evidence tests for the S21 hunger handoff."""
import unittest

import probe_ration_lab as lab


def trace(short=False):
    def row(tick, pos, fed, legs=0):
        return dict(tick=tick, pos=pos, ground=True, food=20 if fed else 14,
                    items=lab.meals(short, fed), legs=legs, cursor=3 if fed else 0,
                    strategy="deep_lake_probe" if legs else None)
    events = [dict(id=1, type="campaign_started"), dict(id=2, type="ate", data=dict(food=20)),
              dict(id=3, type="mission_ended", data=dict(next=dict(kind="forage" if short else "scout")))]
    rows = [row(0, lab.START, False), row(34, lab.START, True)]
    if short:
        rows.append(row(60, lab.START, True))
    else:
        rows.extend(row(40+20*i, lab.mine.tread(i), True, 1) for i in range(5))
    return rows, "epoch", dict(epoch="epoch", cursor=3, events=events, truncated=False), short


class ProbeRation(unittest.TestCase):
    def test_independent_cases(self):
        full = lab.verify(*trace())
        self.assertEqual(full["consumed"], lab.CHICKEN)
        self.assertEqual(full["retained"][lab.STEAK], 1)
        self.assertEqual(full["landing"], lab.mine.tread(4))
        short = lab.verify(*trace(True))
        self.assertEqual(short["consumed"], lab.STEAK)
        self.assertEqual(short["retained"][lab.BREAD], 1)
        self.assertIsNone(short["probeTick"])

    def test_steak_or_extra_meal_rejected(self):
        for items in [dict(cooked_chicken=0, cooked_beef=0, bread=0), dict(cooked_chicken=1, cooked_beef=0, bread=0)]:
            rows, epoch, page, short = trace()
            rows[1]["items"] = items
            with self.assertRaises(RuntimeError):
                lab.verify(rows, epoch, page, short)

    def test_wrong_start_or_unfunded_probe(self):
        for i, change in [(0,dict(food=15)), (1,dict(food=19)), (2,dict(cursor=1)),
                          (2,dict(strategy=None)), (4,dict(ground=False)), (-1,dict(ground=False))]:
            rows, epoch, page, short = trace()
            rows[i].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify(rows, epoch, page, short)

    def test_control_needs_foraging_and_no_mining(self):
        for i in range(4):
            rows, epoch, page, short = trace(True)
            if i == 0:
                page["events"][2]["data"]["next"]["kind"] = "scout"
            if i == 1:
                rows[-1]["legs"] = 1
            if i == 2:
                rows[-1]["tick"] = 36
            if i == 3:
                rows[-1]["items"][lab.BREAD] = 0
            with self.assertRaises(RuntimeError):
                lab.verify(rows, epoch, page, short)

    def test_no_missing_history_damage_or_duplicate_bite(self):
        for kind in ("ate", "player_hurt", "eat_failed", "damage_taken", "disconnected"):
            rows, epoch, page, short = trace()
            page["events"].append(dict(id=4, type=kind, data=dict(food=20)))
            page["cursor"] = 4
            with self.assertRaises(RuntimeError):
                lab.verify(rows, epoch, page, short)
        for changes in [dict(epoch="other"), dict(cursor=4), dict(truncated=True)]:
            rows, epoch, page, short = trace()
            page.update(changes)
            with self.assertRaises(RuntimeError):
                lab.verify(rows, epoch, page, short)


if __name__ == "__main__":
    unittest.main()
