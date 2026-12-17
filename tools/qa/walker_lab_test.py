"""Offline acceptance checks for uninterrupted solo travel with incidental combat."""
import unittest
from unittest.mock import patch

import walker_lab as w


def fixture(case="chest"):
    weapon = "minecraft:"+w.WEAPON[case]
    rows = []
    for i in range(20):
        fighting = 2 <= i < 9
        dead = i >= 9
        x = min(5, i)+max(0, i-9)*2.1
        z = max(0, min(i-2, 2, 11-i))
        mob = i <= 10
        rows.append(dict(tick=50+i*10, cursor=40+(i>=4)+(i>=7)+dead+(i==19),
                         pos=[w.X+.5+x,w.Y,w.Z+.5+z], hp=20, held=weapon,
                         mob=7 if mob else None, mobPos=[w.SPAWN[0],w.Y,w.SPAWN[2]-min(i,4)] if mob else None,
                         mobHP=(20 if i<4 else 11 if i<7 else 2 if i<9 else 0) if mob else None,
                         navigation="moving", combat="attack" if fighting else "idle",
                         active=0<i<19, complete=i==19, phase="completed" if i==19 else "travel",
                         respawns=0, creativeSeen=False))
    events = [dict(id=i, type="combat_technique", data=dict(targetId=7, held=weapon, attack=True))
              for i in (41,42,43)]
    events.append(dict(id=44, type="navigation_arrived", data=dict(position=w.END)))
    page = dict(epoch="lab", truncated=False, cursor=44, events=events)
    damage = dict(available=True, method="paired_drains", scope="setup_to_stop",
                  possiblyTruncated=False, records=[])
    return case, rows, damage, page, "lab"


class Walker(unittest.TestCase):
    def test_both_kits(self):
        for case in w.WEAPON:
            proof = w.verify(*fixture(case))
            self.assertEqual(proof["firstHitTicks"], 40)
            self.assertEqual(proof["onwardTicks"], 100)
        self.assertEqual(set(w.gear("chest")), {38,40})
        self.assertEqual(set(w.gear("full")), set(range(36,41)))

    def test_standing_still_or_fleeing_fails(self):
        for why in ("stationary", "no_close", "flee", "late", "no_resume", "no_travel"):
            args = fixture()
            rows = args[1]
            if why == "stationary":
                for row in rows[:5]:
                    row["mobPos"] = w.SPAWN
            elif why == "no_close":
                for row in rows[:5]:
                    row["pos"][2] = w.ORIGIN[2]
            elif why == "flee":
                rows[3]["phase"] = "escaping"
            elif why == "late":
                rows[4]["tick"] += 100
            elif why == "no_resume":
                for row in rows[10:]:
                    row["navigation"] = "idle"
            else:
                rows[1]["navigation"] = "idle"
            with self.subTest(why=why), self.assertRaises(RuntimeError):
                w.verify(*args)

    def test_damage_and_incomplete_hurt_history(self):
        for changes in (dict(available=False), dict(records=[dict(taken=.1)]),
                        dict(scope="unbounded"), dict(possiblyTruncated=True)):
            args = fixture()
            args[2].update(changes)
            with self.assertRaises(RuntimeError):
                w.verify(*args)

    def test_target_and_weapon_history(self):
        for why in ("missing", "lost", "truncated", "wrong", "order", "death", "missing_arrival"):
            args = fixture()
            _, rows, _, page, _ = args
            if why == "missing":
                page["events"].pop(1)
            elif why == "lost":
                rows[5]["mob"] = None
            elif why == "truncated":
                page["truncated"] = True
            elif why == "wrong":
                page["events"][0]["data"]["held"] = "minecraft:stick"
            elif why == "order":
                page["events"][1]["type"] = "combat_started"
            elif why == "death":
                for row in rows[9:]:
                    row.update(mob=None, mobHP=None)
            else:
                page["events"][-1]["data"]["position"] = w.ORIGIN
            with self.subTest(why=why), self.assertRaises(RuntimeError):
                w.verify(*args)

    def test_no_launch_on_wrong_instance(self):
        with patch.object(w.field, "INSTANCE", "wrong"), patch.object(w.field_lab.lab, "launch") as launch:
            with self.assertRaises(RuntimeError):
                w.run("version", lambda: False, trial_fn=w.trial)
            launch.assert_not_called()


if __name__ == "__main__":
    unittest.main()
