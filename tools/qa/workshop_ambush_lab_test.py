"""Offline checks of proactive defense evidence. No game access."""
import unittest
from unittest.mock import patch

import workshop_ambush_lab as d


def fixture():
    def row(tick, gap, cursor, **extras):
        return dict(dict(tick=tick, gap=gap, cursor=cursor, hp=20, mobHP=20, job=None,
                         host="playing", screen=None, pos=d.ORIGIN, mob=11, uuid="z11",
                         held="minecraft:iron_sword", lit=None,
                         mobPos=[d.X+.5+gap,d.Y,d.Z+.5]), **extras)
    work = dict(host="container",screen="container",job="smelt",lit=[d.X-1,d.Y,d.Z])
    rows = [row(0,20,10), row(16,16,11,**work), row(31,12,11,**work),
            row(45,8,11,**work), row(51,6,12), row(66,3,13,mobHP=14)]
    job = dict(id="smelt",tool="furnace.smelt",state="failed",
               result=dict(failure=d.REASON,threatId=11,closedScreen=True,cleanupComplete=False,
                           closeAttempts=1))
    damage = dict(available=True,method="paired_drains",scope="setup_to_stop",
                  possiblyTruncated=False,records=[])
    events = [dict(id=11,type="furnace_started"),
              dict(id=12,type="workshop_interrupted",data=dict(job["result"])),
              dict(id=13,type="job_failed")]
    return rows,job,damage,dict(epoch="epoch",cursor=13,truncated=False,events=events),"epoch"


class Ambush(unittest.TestCase):
    def test_verified_counterhit(self):
        evidence = d.verify(*fixture())
        self.assertEqual(evidence["counterTicks"],15)
        self.assertEqual(evidence["closeGap"],6)

    def test_damage_even_if_healed_and_unbounded_server_log_rejected(self):
        for changes in (dict(records=[{"taken":.1}]),dict(scope="unbounded_host_buffer"),
                        dict(available=False),dict(possiblyTruncated=True)):
            args=fixture()
            args[2].update(changes)
            with self.subTest(changes=changes), self.assertRaises(RuntimeError):
                d.verify(*args)

    def test_actual_threat_closure_required(self):
        for changes in (dict(failure="workshop_interrupted_by_damage"),dict(threatId=12),
                        dict(closedScreen=False),dict(closeAttempts=0),dict(cleanupComplete=True)):
            args=fixture()
            args[1]["result"].update(changes)
            with self.subTest(changes=changes), self.assertRaises(RuntimeError):
                d.verify(*args)

    def test_no_ambiguous_counterhit_or_substituted_opponent(self):
        for changes in (dict(mob=12),dict(uuid="other"),dict(mobHP=20),dict(hp=19),
                        dict(held="minecraft:stone_pickaxe"),dict(tick=300),dict(host="container")):
            args=fixture()
            args[0][-1].update(changes)
            with self.subTest(changes=changes), self.assertRaises(RuntimeError):
                d.verify(*args)

    def test_no_load_or_censored_history(self):
        for why in ("burn","open","timeline","threat","missing","truncated","epoch","health"):
            args=fixture()
            rows,_,_,page,_=args
            if why=="burn":
                for row in rows:
                    row["lit"]=None
            elif why=="open":
                rows[4]["screen"]="container"
            elif why=="timeline":
                page["events"][1]["id"]=10
            elif why=="threat":
                page["events"][1]["data"]["threatId"]=15
            elif why=="missing":
                page["events"].pop()
            elif why=="truncated":
                page["truncated"]=True
            elif why=="health":
                page["events"][2]["type"]="player_damaged"
            else:
                page["epoch"]="wrong"
            with self.subTest(why=why), self.assertRaises(RuntimeError):
                d.verify(*args)

    def test_no_launch_on_wrong_instance(self):
        with patch.object(d.field,"INSTANCE","other"), patch.object(d.lab,"launch") as launch:
            with self.assertRaises(RuntimeError):
                d.run("version",lambda:False,trial_fn=d.trial)
            launch.assert_not_called()


if __name__=="__main__":
    unittest.main()
