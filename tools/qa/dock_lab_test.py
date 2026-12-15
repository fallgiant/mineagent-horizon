"""Offline replay only. No client, save or socket."""
import copy
import unittest

import dock_lab as lab


TARGET = [-336, -1376]
BANK = [-316.5, 63, -1419.5]
TREAD = [-316, 62, -1421]


def sample(t, player, *, dock=False, landed=False):
    launch = dict(tick=100, columnBank=BANK.copy() if dock else None)
    boat = dict(phase="Sail", active=True, outcome="crossing", returning=False, id=45, lastLaunch=launch)
    row = dict(event="dock", elapsed=t, player=player, vehicleObserved=True,
               vehicleId=45, vehicle=lab.OAK, vehicleYaw=164., health=20, air=300, hazard=False,
               inWater=False, onGround=False, oakBoats=0, boat=boat)
    if landed:
        row.update(onGround=True, vehicleId=None, vehicle=None, vehicleYaw=None, oakBoats=1)
        launch.update(result="landed", dismount=dict(tick=920, reason="goal_bank"))
        boat.update(phase="Idle", active=False, outcome="landed", recovery="collected",
                    lastRecovery=dict(launchTick=100, tick=940, vehicleId=45, item=lab.OAK,
                                      before=0, after=1))
        row["stronghold"] = dict(ocean=dict(cuts=1, pending=TREAD.copy(), surface=63))
    return row


def example():
    solved = dict(target=TARGET.copy(), readings=2, uncertainty=.2)
    rows = [dict(event="trial", version="unit", seconds=180, maxError=0, reach=True, seed="990671",
                 kit=lab.Dock.kit.copy(), **lab.Dock.header),
            dict(event="deck", player=list(lab.START), criterion=lab.OBJECTIVE, pickups=0)]
    for i, x in enumerate([lab.START[0], -288.5], 1):
        for j in range(2):
            rows.append(dict(event="eye", id=i, elapsed=2*i+j-1,
                             player=[x,63,lab.START[2]], pos=[x,64,-1189-j]))
    rows += [dict(event="survey", elapsed=5, stronghold=solved),
             dict(event="frozen", elapsed=5, movingIds=[1,2], origin=list(lab.START), **solved)]
    for i in range(25):
        rows.append(sample(6+i, [-288-i*2, 62.1, -1192-i*7.5]))
    for i in range(7):
        rows.append(sample(31+i, [-336+i*3, 62.1, -1374-i*7], dock=True))
    end = [-315.5, 62, -1420.5]
    rows += [sample(38, [-315.5,63,-1421.5], dock=True, landed=True),
             sample(39, end, dock=True, landed=True),
             dict(event="stopped", player=end, remaining=lab.eye.remaining(end,TARGET),
                  trace={"input-log": 16, "events": 20})]
    support = ["sand","sandstone"]
    rows += [dict(event="dock_check", player=end, command=cmd, chat=[msg], support=support)
             for cmd,msg in lab.checks(TREAD,support)]
    return rows + [dict(event="reference", command=lab.eye.locate_command(lab.START),
                        chat=["The nearest minecraft:stronghold is at [-336, ~, -1376] (187 blocks away)"]),
                   dict(event="score", reference=TARGET.copy(), provisional=True, errorBlocks=0, **solved),
                   dict(event="shutdown",exitCode=0),dict(event="passed",errorBlocks=0)]


class DockTests(unittest.TestCase):
    def test_sustained_solution_and_natural_landing(self):
        result = lab.audit_result(example())
        self.assertEqual(result["tread"], tuple(TREAD))
        self.assertGreater(result["crossing"]["blocks"], 100)
        self.assertGreater(result["recovered"], result["arrival"])
        self.assertFalse(result["creditsEligible"])
        self.assertEqual(lab.Dock.policy,lab.ocean.Ocean.policy)

    def test_unsafe_or_incomplete_evidence(self):
        for i,k,v in [(0,"creditsEligible",True), (1,"pickups",1), (3,"pos",[-336.5,64,-1189]),
                      (8,"oakBoats",1), (10,"vehicleId",46), (16,"health",0), (-10,"inWater",True),
                      (-10,"oakBoats",0), (-9,"onGround",False), (-9,"hazard",True),
                      (-9,"player",[-317,62,-1421]), (-8,"player",[-316,63,-1422]),
                      (-7,"chat",["Test failed"]), (-6,"chat",["Test passed"]), (-5,"command","say ok"),
                      (-4,"chat",[]), (-2,"exitCode",1)]:
            with self.subTest(i=i,k=k), self.assertRaises(RuntimeError):
                rows=copy.deepcopy(example())
                rows[i][k]=v
                lab.audit_result(rows)

    def test_dock_needs_real_column_arrival_and_continuity(self):
        for case in range(4):
            rows=example()
            if case == 0:
                rows[9]["boat"]["lastLaunch"]["columnBank"]=BANK
            if case == 1:
                rows[-11]["boat"]["lastLaunch"]["columnBank"]=None
            if case == 2:
                rows[-11]["boat"]["lastLaunch"]["tick"]+=1
            if case == 3:
                rows[-10]["boat"]["lastLaunch"]["dismount"]["reason"]="column_dismount"
            with self.assertRaises(RuntimeError):
                lab.audit_result(rows)

    def test_pickup_receipt_matches_launch(self):
        for key,value in [("launchTick",101),("tick",920),("vehicleId",3),("after",0),("item","birch_boat")]:
            rows=example()
            rows[-10]["boat"]["lastRecovery"][key]=value
            with self.assertRaises(RuntimeError):
                lab.audit_result(rows)

    def test_requested_cut_is_not_a_completed_tread(self):
        rows=example()
        rows[-10]["stronghold"]["ocean"]["pending"]=None
        with self.assertRaises(RuntimeError):
            lab.audit_result(rows)
        for support in ([],["sand"],["gravel","water"],["smooth_stone"],["gravel"]*9+["stone"]):
            with self.assertRaises(RuntimeError):
                lab.checks(TREAD,support)


if __name__=="__main__":
    unittest.main()
