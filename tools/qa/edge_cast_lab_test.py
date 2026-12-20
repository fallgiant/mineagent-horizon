"""Offline evidence and isolation tests for edge_cast_lab. No game control."""
import unittest
from unittest.mock import patch
import edge_cast_lab as lab


def fixture(turn):
    return {lab.at(turn, x, h, z): "lava" if h == -1 and x in range(4) and z in range(6) else "stone"
            for h in (-2, -1) for x in range(-5, 9) for z in range(-6, 11)}


def evidence(turn=0):
    point = lambda x, y, z: lab.at(turn, x, y, z)
    cells = fixture(turn)
    start = dict(tick=10, seconds=0, pos=list(point(1, 0, -2)), dim=lab.stair.OVER, hp=20,
                 screen="playing", phase="idle", cursor=12, obsidian=0, items=lab.KIT.copy(),
                 plan={}, **lab.read_scene(turn, cells))
    cells[point(1, -1, 0)] = "obsidian"
    cells[point(2, -1, 0)] = "water"
    cells[point(0, 0, -1)] = "cobblestone"
    items = lab.KIT.copy()
    del items["bucket"], items["water_bucket"]
    items.update(cobblestone=11, lava_bucket=1, bucket=1)
    live = dict(start, tick=60, seconds=2.5, phase="speedcasting", cursor=13, items=items,
                plan=dict(kind="speedcast", compactEdge=True), **lab.read_scene(turn, cells))
    for x in (0, 1, 2, 3):
        for y in ((-1, 3) if x in (1, 2) else (0, 1, 2)):
            cells[point(x, y, 0)] = "obsidian"
    for x in (1, 2):
        for y in range(3):
            cells[point(x, y, 0)] = "nether_portal"
    for x in range(4):
        for z in (1, 2):
            cells[point(x, -1, z)] = "obsidian" if x in (1, 2) and z == 1 else "air"
    lit = dict(live, tick=400, seconds=19.5, cursor=14, items=dict(lab.KIT, cobblestone=11),
               **lab.read_scene(turn, cells))
    last = dict(start, tick=510, seconds=25, cursor=15, dim=lab.stair.NETHER,
                items=lit["items"].copy(), pos=[0, 66, 0])
    changes = [dict(event="dimension", tick=502, **{"from": lab.stair.OVER, "to": lab.stair.NETHER})]
    events = [dict(id=i, type="mission_started") for i in range(13, 16)]
    return turn, [start, live, lit, last], changes, events


def fan_evidence(turn):
    _,(start,live,lit,last),changes,events = evidence(turn)
    plan = dict(live["plan"],base=list(lab.at(turn,0,-1,0)),fanDonors=4)
    live.update(plan=plan)
    lit.update(plan=plan)
    rows = [start,live]
    donors = [(0,1),(3,1)] + [(x,z) for z in (2,3) for x in range(4)]
    remaining = set(live["lava"])
    clicks = []
    for i,(x,z) in enumerate(donors):
        target = lab.at(turn,x,-1,z)
        stand = lab.at(turn,-1 if x<2 else 4,0,min(z,2))
        feet = [stand[0]+.5,stand[1],stand[2]+.5]
        tick = 70+i*30
        rows.append(dict(live,tick=tick-3,seconds=(tick-3)/20,pos=list(stand),
                         lava=sorted(remaining),items=dict(live["items"],bucket=2,lava_bucket=0)))
        clicks.append(dict(kind="collectLava",tick=tick,observedTick=tick+2,target=target,
                           feet=feet,lostSources=[target],confirmed=True,unloadedSources=0,
                           emptyBefore=2,emptyAfter=1,lavaBefore=0,lavaAfter=1))
        remaining.remove(target)
        rows.append(dict(live,tick=tick+4,seconds=(tick+4)/20,pos=list(stand),lava=sorted(remaining),
                         compactEdgeTrace=dict(fanDonors=4,clicks=clicks[-3:])))
    lit["lava"] = sorted(remaining.intersection(lit["lava"]))
    return turn,[*rows,lit,last],changes,events,"fan"


def grade_evidence(turn):
    _,(start,live,lit,last),changes,events = evidence(turn)
    cells = fixture(turn)
    for p,name in (lab.GRADE|lab.WITNESSES).items():
        cells[lab.at(turn,*p)] = name
    lab.validate_start(turn,cells,"grade")
    start.update(lab.read_scene(turn,cells,"grade"))
    grade = lab.grade_plan(turn)
    plan = dict(kind="speedcast",base=list(lab.at(turn,0,-1,0)),
                observedAt=list(lab.at(turn,1,0,-1)),gradeRear=grade)
    rows = [start]
    for i,p in enumerate(lab.GRADE):
        trace = dict(status="gradingRear",confirmedCuts=i,gradeRear=grade[i:])
        swing = dict(start,tick=14+20*i,seconds=.2+i,action="edge.grade",gradeSwing=list(lab.at(turn,*p)),
                     compactEdgeTrace=trace,phase="speedcasting",plan=plan)
        swing.update(lab.read_scene(turn,cells,"grade"))
        del cells[lab.at(turn,*p)]
        receipt = dict(swing,tick=25+20*i,seconds=.75+i,action="game.get_state",gradeSwing=None)
        receipt.update(lab.read_scene(turn,cells,"grade"))
        rows.extend([swing,receipt])
    rows.append(dict(receipt,tick=50,seconds=2.,compactEdgeTrace=dict(status="active")))
    for r in (live,lit):
        r.update(plan=plan,gradeSoil=["air","air"],protectedCells=24)
    return turn,[*rows,live,lit,last],changes,events,"grade"


class EdgeCast(unittest.TestCase):
    def test_hand_cut_keeps_the_standard_and_fan_evidence_requirements(self):
        for turn in range(4):
            for args in (evidence(turn), fan_evidence(turn)):
                rows = args[1]
                for row in rows:
                    row["items"] = {k: v for k, v in row["items"].items() if k != "iron_shovel"}
                self.assertEqual(rows[0]["items"], lab.equipment(True))
                with self.assertRaisesRegex(RuntimeError, "Missing confirmed hand"):
                    lab.verify(*args, no_shovel=True)
                trace = dict(index=4, openingReadyTick=34, openingCutTick=35,
                             openingResult="cooled", openingResultTick=55, openingSwings=15)
                rows[1]["compactEdgeTrace"] = trace
                proof = lab.verify(*args, no_shovel=True)
                self.assertTrue(proof["noShovel"])
                self.assertEqual(proof["handSwings"], 15)
                rows[-1]["items"]["stone_shovel"] = 1
                with self.assertRaisesRegex(RuntimeError, "shovel entered"):
                    lab.verify(*args, no_shovel=True)
                del rows[-1]["items"]["stone_shovel"]
                for change in (dict(openingReturnTick=40), dict(openingResult="cutTimeout"),
                               dict(openingSwings=0), dict(openingCutTick=20),
                               dict(openingResultTick=405), dict(index=2)):
                    rows[1]["compactEdgeTrace"] = dict(trace, **change)
                    with self.assertRaises(RuntimeError):
                        lab.verify(*args, no_shovel=True)
                rows[1]["compactEdgeTrace"] = trace
                with self.assertRaisesRegex(RuntimeError, "starting inventory"):
                    lab.verify(*args)
                self.assertEqual(lab.KIT["iron_shovel"], 1)

    def test_failed_acceleration_precedes_handoff_and_input_cursors(self):
        with patch.object(lab, "setup") as setup, patch.object(lab.mq, "ctl") as ctl, \
             patch.object(lab.mq, "call") as call, \
             patch.object(lab.qa_speed, "accelerate", side_effect=RuntimeError("not synced")) as speed:
            with self.assertRaisesRegex(RuntimeError, "not synced"):
                lab.trial(None, "epoch", 2, "fan", True)
            setup.assert_called_once_with(None, "epoch", 2, "fan", True)
            speed.assert_called_once_with(call)
            ctl.assert_not_called()
            call.assert_not_called()


    def test_unchanged_fan_plug_retains_crosshair_swing_and_separate_timestamps(self):
        turn=0
        cells=fixture(turn)
        for p in lab.STOPS:
            cells[lab.at(turn,*p)]="stone"
        plug=lab.at(turn,1,-1,0)
        cells[plug]="dirt"
        cells[lab.at(turn,2,-1,0)]="water"
        state=dict(world=lab.lab.WORLD,gamemode="survival",ticks=268,dimension=lab.stair.OVER,
                   player=dict(position=[-28.67,156,-0.52],sneaking=True),
                   looking_at=dict(kind="block",block=dict(pos=plug)),mining=dict(progress=.2))
        row=dict(tick=260,cursor=78,phase="speedcasting",items={"bucket":2},
                 compactEdgeTrace=dict(status="active",stage="removePlug",tick=265,index=2))
        prior=dict(row)
        with patch.object(lab,"observe",return_value=cells), patch.object(lab.mq,"ctl",return_value=state) as ctl:
            row.update(lab.shore_read(turn,"fan",row,prior,{},[]))
            ctl.assert_called_once_with("state")
        result=dict(action="edge.break",reply=dict(swing=plug))
        ctx=lab.opening_context(turn,row,dict(row),result)
        self.assertEqual((ctx["tick"],ctx["statusTick"],ctx["shoreReadTick"]),(260,265,268))
        self.assertEqual(ctx["swing"],plug)
        self.assertEqual(ctx["observation"]["plug"],"dirt")
        self.assertEqual(ctx["observation"]["block"]["pos"],plug)
        self.assertEqual(ctx["observation"]["mining"],dict(progress=.2))
        self.assertEqual(ctx["buckets"]["bucket"],2)
        self.assertFalse(ctx["leftCasting"])

    def test_terminal_trace_survives_replan_once_even_without_terrain_change(self):
        _,(_,live,_,_),_,_=evidence()
        prior=dict(live,compactEdgeTrace=dict(status="active",index=2,stage="receipt"))
        for trace in (None,dict(status="actionRejected",index=2),dict(status="stopped",index=3,stage="programEnd")):
            row=dict(live,phase="exploring",compactEdgeTrace=trace)
            ctx=lab.opening_context(0,row,prior,dict(reply=dict(error="changed")))
            self.assertEqual(ctx["priorTrace"],prior["compactEdgeTrace"])
            self.assertEqual(ctx["error"],"changed")
            self.assertTrue(ctx["leftCasting"])
            self.assertIsNone(lab.opening_context(0,row,row,{}))
        later=dict(live,compactEdgeTrace=dict(status="active",index=20))
        self.assertIsNone(lab.opening_context(0,later,prior,{}))

    def test_only_audited_crossing_can_invalidate_a_terrain_read(self):
        _,(_,live,lit,_),changes,_ = evidence()
        end = dict(world=lab.lab.WORLD,gamemode="survival",ticks=507,dimension=lab.stair.NETHER)
        row = dict(lit,tick=499)
        with patch.object(lab,"observe",return_value={}), patch.object(lab.mq,"ctl",return_value=end), \
                patch.object(lab.stair,"audit") as audit, patch.object(lab,"emit"):
            for case in ("grade","fan"):
                self.assertIsNone(lab.shore_read(0,case,row,lit,{},changes))
                audit.assert_called_with({},changes)
                for sample,prior,events in ((row,lit,[]),(row,live,changes),
                        (dict(row,tick=503),lit,changes),(dict(row,hp=19),lit,changes)):
                    with self.assertRaises(RuntimeError):
                        lab.shore_read(0,case,sample,prior,{},events)
                end["dimension"] = lab.stair.OVER
                with self.assertRaisesRegex(RuntimeError,"Collateral|Missing shore"):
                    lab.shore_read(0,case,row,lit,{},[])
                end["dimension"] = lab.stair.NETHER

    def test_paired_fan_pickups_must_match_measured_inventory_and_terrain_window(self):
        _,rows,*_ = fan_evidence(0)
        clicks = {}
        for i,t in enumerate((634,641,722,730)):
            step = rows[15+i*2]["compactEdgeTrace"]["clicks"][-1]
            clicks[t] = dict(step,tick=t,observedTick=t+2,emptyBefore=2-i%2,
                             emptyAfter=1-i%2,lavaBefore=i%2,lavaAfter=1+i%2)
        a = dict(rows[14],tick=609)
        b = dict(rows[17],tick=633,shoreReadTick=643,items={"lava_bucket":2})
        self.assertEqual(len(lab.fan_proof(0,[a,b],clicks)["observedOblique"]),2)
        for bad in (dict(b,shoreReadTick=642),dict(b,shoreReadTick=650),
                    dict(b,lava=rows[15]["lava"]),dict(b,items={"lava_bucket":1})):
            with self.assertRaises(RuntimeError):
                lab.fan_proof(0,[a,bad],clicks)
        # Fan 23 began a poll before the first pickup but both independent
        # observations started after it. Only the second scoop is witnessed.
        middle = dict(rows[15],tick=626,bucketReadTick=637,shoreReadTick=640,
                      items={"lava_bucket":1,"bucket":1})
        last = dict(b,tick=642,bucketReadTick=645,shoreReadTick=648)
        proof = lab.fan_proof(0,[middle,last],clicks)
        self.assertEqual(proof["observedOblique"],[tuple(clicks[641]["lostSources"][0])])
        for bad in (dict(middle,bucketReadTick=626),dict(middle,bucketReadTick=625),
                    dict(middle,bucketReadTick=641),dict(middle,items={"bucket":2})):
            with self.assertRaises(RuntimeError):
                lab.fan_proof(0,[bad,last],clicks)
        with self.assertRaises(RuntimeError):
            lab.fan_proof(0,[middle,dict(last,shoreReadTick=678)],clicks)
        clicks[641]["lavaBefore"] = 0
        with self.assertRaises(RuntimeError):
            lab.fan_proof(0,[a,b],clicks)

    def test_confirmed_fan_click_can_be_reobserved_until_native_retirement(self):
        _,rows,*_ = fan_evidence(2)
        sample = rows[15]["compactEdgeTrace"]["clicks"][-1]
        early = dict(sample,tick=467,observedTick=470)
        final = dict(early,observedTick=471)
        for seq in ([early,final],[final,early],[early,final,early,final]):
            traces = [dict(clicks=[c]) for c in seq]
            self.assertEqual(lab.pickup_receipts(traces,450,900),{467:final})
        next_click = dict(early,tick=474,observedTick=478)
        with self.assertRaisesRegex(RuntimeError, "Overlapping lava"):
            lab.pickup_receipts([dict(clicks=[early,next_click,dict(final,observedTick=475)])],450,900)
        for change in (dict(observedTick=466),dict(observedTick=900),dict(observedTick=470.0),
                       dict(observedTick=472),dict(emptyAfter=True),dict(lavaBefore=1),
                       dict(target=[1,2,3]),dict(unloadedSources=1),dict(lostSources=[]),
                       dict(feet=[]),dict(extra=1)):
            with self.assertRaises(RuntimeError):
                lab.pickup_receipts([dict(clicks=[final,dict(early,**change)])],450,900)

    def test_fan_window_must_include_latest_confirmation_even_with_a_burst(self):
        _,rows,*_ = fan_evidence(2)
        before,after = rows[14:16]
        receipts = [rows[i]["compactEdgeTrace"]["clicks"][-1] for i in (15,17,19,21)]
        first = receipts[0]
        late = dict(first,observedTick=first["tick"]+4)
        for seq in ([late,*receipts],[*receipts,late]):
            clicks = lab.pickup_receipts([dict(clicks=seq)],0,400)
            after = dict(after,tick=first["tick"]+3)
            with self.assertRaisesRegex(RuntimeError, "No independent oblique"):
                lab.fan_proof(2,[before,after],clicks)
            proof = lab.fan_proof(2,[before,dict(after,shoreReadTick=late["observedTick"])],clicks)
            self.assertEqual(proof["observedOblique"],[tuple(first["target"])])

    def test_fast_fan_burst_restores_an_evicted_receipt_and_independent_source_pair(self):
        for turn in range(4):
            _,rows,changes,events,case = fan_evidence(turn)
            # Six scoops before the slow audit, three still in the native
            # history afterwards. Only one independently seen oblique scoop.
            previous, before, after, last = rows[13], rows[14], rows[15], rows[-3]
            previous["shoreReadTick"] = previous["tick"]+2
            last.update(bucketReadTick=346,shoreReadTick=350)
            frames = rows[:14]+rows[-3:]
            def verify():
                return lab.verify(turn,frames,changes,events,case)
            with self.assertRaisesRegex(RuntimeError, "Missing ten"):
                verify()
            trace = after["compactEdgeTrace"]
            last["fanBurst"] = dict(traces=[trace],reads=[])
            with self.assertRaisesRegex(RuntimeError, "No independent oblique"):
                verify()
            pair = [dict(tick=r["tick"],bucketReadTick=r["tick"],shoreReadTick=r["tick"]+1,
                         items=r["items"],lava=r["lava"]) for r in (before,after)]
            last["fanBurst"]["reads"] = pair
            proof = verify()
            self.assertEqual(len(proof["pickupSources"]),10)
            self.assertEqual(proof["observedOblique"], [tuple(trace["clicks"][-1]["target"])])
            for change in (dict(shoreReadTick=288),dict(shoreReadTick=347),
                           dict(items=before["items"]),dict(lava=before["lava"]),
                           dict(bucketReadTick=230)):
                last["fanBurst"]["reads"] = [pair[0],dict(pair[1],**change)]
                with self.assertRaises(RuntimeError):
                    verify()
            last["fanBurst"]["reads"] = pair
            bad = dict(trace["clicks"][-1],lavaBefore=2)
            last["fanBurst"]["traces"].append(dict(clicks=[bad]))
            with self.assertRaisesRegex(RuntimeError,"Conflicting"):
                verify()

    def test_fast_fan_burst_checks_each_measured_interval_and_solo_inventory(self):
        cells = fixture(0)
        for stop in lab.STOPS:
            cells[lab.at(0,*stop)] = "stone"
        for p in sorted(lab.pool(0))[:-8]:
            del cells[p]
        start = dict(world=lab.lab.WORLD,gamemode="survival",dimension=lab.stair.OVER,
                     ticks=210,screen="playing",player={"health":20})
        prior = dict(shoreReadTick=201,gate=[],phase="speedcasting",scaffold=[0]*10,lava=[0]*9)
        done = lab.Event()
        def control(key):
            self.assertEqual(key, "state")
            done.set()
            return start
        status = dict(active=True,creativeSeen=False,respawns=0,
                      compactEdgeTrace=dict(clicks=[dict(kind="collectLava",confirmed=True),
                                                     dict(kind="collectLava",confirmed=False)]))
        with patch.object(lab.mq,"ctl",side_effect=control), patch.object(lab,"observe",return_value=cells), \
             patch.object(lab.field,"counts",return_value={"bucket":1,"lava_bucket":1}) as counts, \
             patch.object(lab.mq,"call",return_value=status) as call:
            with lab.fan_window(0,prior,True,True) as burst:
                lab.fan_trace(burst)
                self.assertTrue(done.wait(2))
            call.assert_called_once_with("agent.campaign_status")
            self.assertEqual(len(burst["traces"][0]["clicks"]),1)
            sample, = burst["reads"]
            self.assertEqual((sample["bucketReadTick"],sample["shoreReadTick"]),(201,210))
            self.assertEqual(len(sample["lava"]),8)
            self.assertEqual(sample["items"],{"bucket":1,"lava_bucket":1})
            for change in (dict(dimension=lab.stair.NETHER),dict(ticks=196),dict(player={"health":18})):
                with patch.object(lab.mq,"ctl",return_value=dict(start,**change)):
                    with self.assertRaisesRegex(RuntimeError,"Unsafe fan"):
                        lab.fan_snapshots(0,201,lab.Event(),True)
            counts.return_value = {"iron_shovel":1}
            with self.assertRaisesRegex(RuntimeError,"shovel entered"):
                lab.fan_snapshots(0,201,lab.Event(),True)
            status["creativeSeen"] = True
            with self.assertRaisesRegex(RuntimeError,"Lost active"):
                lab.fan_trace(burst)

    def test_fan_reads_are_bracketed_before_and_after_both_snapshots(self):
        start = dict(world=lab.lab.WORLD,gamemode="survival",dimension=lab.stair.OVER,ticks=100)
        row = dict(tick=90)
        with patch.object(lab.mq,"ctl",return_value=start), patch.object(lab,"observe",return_value={}), \
                patch.object(lab.field,"counts",return_value={"bucket":2}), \
                patch.object(lab,"read_scene",return_value={}):
            paired = lab.fan_observe(0,row)
            self.assertEqual(row["items"],{"bucket":2})
            start["ticks"] = 105
            lab.shore_read(0,"fan",row,{},{},[],paired)
            self.assertEqual((row["bucketReadTick"],row["shoreReadTick"]),(100,105))
            start["ticks"] = 99
            with self.assertRaisesRegex(RuntimeError,"Changed shoreline"):
                lab.shore_read(0,"fan",row,{},{},[],paired)
            start["ticks"] = 85
            with self.assertRaisesRegex(RuntimeError,"Changed fan"):
                lab.fan_observe(0,row)

    def irregular(self, turn, case):
        cells = fixture(turn)
        for p in lab.pool(turn):
            cells[p] = "stone"
        for p in lab.pool(turn, case):
            cells[p] = "lava"
        lab.validate_start(turn, cells, case)
        first = dict(tick=1, items=lab.KIT, **lab.read_scene(turn, cells))
        center = lab.at(turn, 2, -1, 0)
        below = lab.at(turn, 2, -2, 0)
        donors = sorted(lab.at(turn, x, -1, z) for z in range(1, 6) for x in range(4)
                        if not (z == 1 and x in (1, 2)) and cells[lab.at(turn, x, -1, z)] == "lava")
        salvage = case == "salvage"
        pickups = [center] + donors if salvage else donors[:10]
        clicks = []
        rows = [first]
        if not salvage:
            cells[below] = "obsidian"
        cells[center] = "water"
        for i, point in enumerate(pickups):
            if point != center:
                cells[point] = "air"
            clicks.append(dict(kind="collectLava", target=point, tick=i*10+4, observedTick=i*10+6,
                               confirmed=True, unloadedSources=0, lostSources=[point],
                               emptyBefore=1, emptyAfter=0, lavaBefore=0, lavaAfter=1))
            trace = dict(salvageRim=salvage, salvaged=salvage, deepDrain=not salvage,
                         drainCooled=not salvage, clicks=clicks[-3:])
            rows.append(dict(tick=i*10+7, items=dict(lava_bucket=1), compactEdgeTrace=trace,
                             **lab.read_scene(turn, cells)))
        cells[center] = "obsidian"
        return turn, case, rows, dict(tick=180, **lab.read_scene(turn, cells))

    def test_irregular_sources_in_every_rotation(self):
        for turn in range(4):
            for case in ("salvage", "deep"):
                proof = lab.irregular_receipts(*self.irregular(turn, case))
                self.assertEqual(proof["recoveredCenter"], case == "salvage")
                self.assertEqual(len(set(proof["pickupSources"])), 10)

    def test_refuse_missing_duplicate_or_ambiguous_receipts(self):
        for change in [dict(confirmed=False), dict(emptyAfter=1), dict(lavaAfter=0),
                       dict(lostSources=[]), dict(unloadedSources=1),
                       dict(lostSources=[lab.at(0, 2, -1, 0)])]:
            args = self.irregular(0, "salvage")
            args[2][-1]["compactEdgeTrace"]["clicks"][-1].update(change)
            with self.assertRaises(RuntimeError):
                lab.irregular_receipts(*args)

    def test_require_independent_salvage_inventory_and_buried_obsidian(self):
        for case in ("salvage", "deep"):
            args = self.irregular(0, case)
            for row in args[2][1:]:
                row["items" if case == "salvage" else "cooled"] = {}
            with self.assertRaises(RuntimeError):
                lab.irregular_receipts(*args)

    def test_both_shore_walks_blocked_in_every_rotation(self):
        for turn in range(4):
            cells = fixture(turn)
            for stop in lab.STOPS:
                cells[lab.at(turn,*stop)] = "stone"
            lab.validate_start(turn,cells,"fan")
            lab.read_scene(turn,cells,"fan")
            proof = lab.verify(*fan_evidence(turn))
            self.assertEqual(len(proof["obliqueSources"]),4)
            self.assertEqual(len(proof["observedOblique"]),4)
            self.assertEqual(proof["arrival"],[0,66,0])
            del cells[lab.at(turn,*lab.STOPS[0])]
            with self.assertRaises(RuntimeError):
                lab.validate_start(turn,cells,"fan")
            with self.assertRaises(RuntimeError):
                lab.read_scene(turn,cells,"fan")

    def test_fan_requires_oblique_rays_inventory_confirmation_and_actual_entry(self):
        for fault in ("base","plan","direct","wrong_target","no_gain","no_cost","no_loss","no_entry","no_trace","unfunded"):
            args = fan_evidence(2)
            rows = args[1]
            click = rows[-3]["compactEdgeTrace"]["clicks"][-1]
            if fault=="base":
                rows[1]["plan"]["base"] = [0,0,0]
            elif fault=="plan":
                rows[1]["plan"]["fanDonors"] = 0
            elif fault=="direct":
                click["feet"] = lab.at(2,4,0,3)
            elif fault=="wrong_target":
                click["target"] = lab.at(2,1,-1,0)
            elif fault=="no_gain":
                for row in rows[2:-2]:
                    row["items"] = dict(row["items"],lava_bucket=1)
            elif fault=="no_cost":
                for row in rows[2:-2]:
                    row["items"] = dict(row["items"],bucket=1)
            elif fault=="unfunded":
                for row in rows:
                    if row.get("compactEdgeTrace"):
                        row["compactEdgeTrace"]["fanDonors"] = 0
            elif fault=="no_loss":
                for row in rows[2:-2]:
                    row["lava"] = rows[1]["lava"]
            elif fault=="no_trace":
                for row in rows:
                    row.pop("compactEdgeTrace",None)
            else:
                args[2].clear()
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                lab.verify(*args)

    def test_paired_grade_before_water_in_every_rotation(self):
        for turn in range(4):
            proof = lab.verify(*grade_evidence(turn))
            self.assertEqual(proof["cutTicks"],[25,45])
            self.assertEqual(proof["compactStartTick"],50)
            self.assertEqual(proof["protectedCells"],24)
            self.assertEqual(proof["arrival"],[0,66,0])

    def test_first_grade_receipt_can_share_a_poll_with_the_second_authorized_swing(self):
        for turn in range(4):
            args = grade_evidence(turn)
            rows = args[1]
            del rows[2]  # tick 34 now observes the first cut AND the second swing
            self.assertEqual(lab.verify(*args)["cutTicks"], [34,45])
            rows[2]["gradeSoil"] = list(lab.GRADE.values())
            with self.assertRaisesRegex(RuntimeError,"Unverified or collateral swing"):
                lab.verify(*args)
            rows[2]["gradeSoil"] = ["air","coarse_dirt"]
            del rows[1]  # second swing can never stand in for the first
            with self.assertRaisesRegex(RuntimeError,"Cap missing before swing"):
                lab.verify(*args)

    def test_reject_early_pour_collateral_swing_and_unconfirmed_handoff(self):
        for index,change in [(0,dict(gradeSoil=["air","air"])),(1,dict(gradeSwing=[9,9,9])),
                             (1,dict(action="game.get_state")), (1,dict(gradeSoil=["air","air"])),
                             (2,dict(water=[[1,2,3]])), (2,dict(lava=[])), (3,dict(pos=[0,0,0])),
                             (3,dict(compactEdgeTrace=dict(confirmedCuts=2))),(3,dict(gradeSwing=None)),
                             (4,dict(gradeSoil=["dirt","air"])), (4,dict(items=dict(lab.KIT,lava_bucket=1))),
                             (5,dict(compactEdgeTrace=None)), (6,dict(plan=dict(kind="speedcast",compactEdge=True))),
                             (7,dict(protectedCells=23)),(8,dict(dim=lab.stair.OVER))]:
            args = grade_evidence(1)
            args[1][index].update(change)
            with self.subTest(index=index,change=change), self.assertRaises(RuntimeError):
                lab.verify(*args)

    def test_grade_protects_all_adjacent_witnesses_and_footing(self):
        cells = fixture(0)
        for p,name in (lab.GRADE|lab.WITNESSES).items():
            cells[lab.at(0,*p)] = name
        for p in [*lab.WITNESSES,(1,-1,-2),(2,-1,-1),(-1,-1,-3)]:
            changed = dict(cells)
            del changed[lab.at(0,*p)]
            with self.assertRaisesRegex(RuntimeError,"Collateral"):
                lab.read_scene(0,changed,"grade")

    def test_no_discount_without_exhausted_stock_and_water_contact(self):
        for turn in range(4):
            lake = lab.at(turn, 2, -1, 2)
            rim = lab.at(turn, 1, -1, 0)
            before = dict(items={}, water=[lab.at(turn, 2, 0, 2)], scaffold=[])
            after = dict(items={}, water=[], scaffold=[lake, rim])
            self.assertEqual(lab.scaffold_counts(turn, [before, after]), (1, 1))
            for change in [dict(items={"cobblestone":1}), dict(water=[]), dict(items={"dirt":1})]:
                self.assertEqual(lab.scaffold_counts(turn, [dict(before, **change), after]), (2, 0))

    def test_accelerated_donor_reads_require_simultaneous_water_and_cobble(self):
        for turn in range(4):
            point = lab.at(turn,3,-1,2)
            above = lab.at(turn,3,0,2)
            raw = [[*point, "minecraft:cobblestone"], [*above, "minecraft:water[level=5]"]]
            with patch.object(lab.mq,"ctl",return_value=dict(blocks=raw)) as ctl:
                self.assertEqual(lab.wet_donors(turn), ({point},{(point,above)}))
                ctl.assert_called_once_with("blocks", *lab.box(turn,(0,-1,1),(3,0,5)), timeout=3)
                raw[0][-1] = "minecraft:dirt"
                self.assertEqual(lab.wet_donors(turn), (set(),set()))
                raw.append([*point,"minecraft:cobblestone"])
                with self.assertRaisesRegex(RuntimeError,"Conflicting"):
                    lab.wet_donors(turn)

    def test_transient_donor_witness_never_survives_a_removed_block(self):
        previous = dict(shoreReadTick=100,dim=lab.stair.OVER,items={},gate=[],cooled=[None]*10)
        p, q = lab.at(0,0,-1,1), lab.at(0,0,0,1)
        for remains in (True, False):
            seen = lab.Event()
            def probe(turn):
                if not seen.is_set() and read.call_count == 1:
                    return {p}, {(p,q)}
                seen.set()
                return ({p} if remains else set()), set()
            with patch.object(lab,"wet_donors",side_effect=probe) as read:
                with lab.cooling_window(0,previous,5) as pairs:
                    self.assertTrue(seen.wait(2))
                self.assertEqual(pairs,{(p,q)} if remains else set())
        with patch.object(lab,"wet_donors") as read:
            for row,rate in [(previous,1), (dict(previous,items={"cobblestone":1}),5),
                             (dict(previous,shoreReadTick=None),5), (dict(previous,gate=[p]),5)]:
                with lab.cooling_window(0,row,rate) as pairs:
                    self.assertFalse(pairs)
            read.assert_not_called()

    def test_accelerated_donor_window_keeps_full_mould_and_inventory_guards(self):
        for turn in range(4):
            point, above = lab.at(turn,3,-1,2), lab.at(turn,3,0,2)
            rim = lab.at(turn,2,-1,0)
            before = dict(items={},dim=lab.stair.OVER,shoreReadTick=820,water=[],scaffold=[])
            window = dict(since=820,wetPairs=[(point,above),(rim,lab.at(turn,2,0,0))])
            after = dict(before,tick=829,donorWindow=window)
            cells = {point:"cobblestone",rim:"cobblestone"}
            end = dict(world=lab.lab.WORLD,gamemode="survival",ticks=855,dimension=lab.stair.OVER)
            with patch.object(lab.mq,"ctl",return_value=end):
                after.update(lab.shore_read(turn,"standard",after,before,{},[],
                                            (cells,lab.stair.OVER),cooling=True))
            self.assertEqual(lab.scaffold_counts(turn,[before,after]), (1,1))
            for altered in [dict(after,items={"dirt":1}), dict(after,items={"cobblestone":1}),
                            dict(after,donorWindow=dict(window,stillCobble=[])),
                            dict(after,donorWindow=dict(window,wetPairs=[(point,lab.at(turn,3,0,1))]))]:
                self.assertEqual(lab.scaffold_counts(turn,[before,altered]),(2,0))
            for changed in [dict(after,shoreReadTick=854),dict(after,dim=lab.stair.NETHER),
                            dict(after,tick=819),dict(after,donorWindow=dict(window,since=821))]:
                with self.assertRaisesRegex(RuntimeError,"Invalid donor"):
                    lab.scaffold_counts(turn,[before,changed])

    def test_transient_water_does_not_extend_the_mould_budget(self):
        turn,rows,changes,events=evidence()
        _,live,lit,_=rows
        live["items"].pop("cobblestone")
        lit["items"].pop("cobblestone")
        live.update(shoreReadTick=75)
        cells = [lab.at(0,x,y,-1) for x in range(5) for y in range(3)]
        p = lab.at(0,3,-1,2)
        lit.update(scaffold=cells[:14]+[p],shoreReadTick=420,
                   donorWindow=dict(since=75,through=420,wetPairs=[(p,lab.at(0,3,0,2))],stillCobble=[p]))
        self.assertEqual(lab.verify(turn,rows,changes,events)["peakScaffold"],14)
        for extra in (cells[-1],lab.at(0,0,0,-5)):
            lit["scaffold"].append(extra)
            with self.assertRaisesRegex(RuntimeError,"Excessive or distant"):
                lab.verify(turn,rows,changes,events)
            lit["scaffold"].pop()

    def test_returned_plug_requires_no_intervening_click(self):
        before = dict(items={"cobblestone":1}, water=[lab.at(0,2,0,2)], scaffold=[],
                      beforeClicks=40, action="game.get_state")
        after = dict(before, scaffold=[lab.at(0,2,-1,2)], afterClicks=40)
        self.assertEqual(lab.scaffold_counts(0, [before, after]), (0, 1))
        for change in [dict(afterClicks=41), dict(afterClicks=None), dict(action="world.use_block"),
                       dict(items={})]:
            self.assertEqual(lab.scaffold_counts(0, [before, dict(after, **change)]), (1, 0))

    def test_confirmed_pickup_is_not_a_placement(self):
        click = dict(kind="recoverWater", tick=1070, observedTick=1074, confirmed=True)
        before = dict(items={"cobblestone":1, "water_bucket":1}, water=[lab.at(0,2,0,2)], scaffold=[],
                      beforeClicks=37, action="player.use_item", tick=1070, compactEdgeTrace=dict(clicks=[click]))
        after = dict(before, tick=1079, action="game.get_state", scaffold=[lab.at(0,2,-1,2)], afterClicks=37)
        self.assertEqual(lab.scaffold_counts(0, [before, after]), (0, 1))
        for change in [dict(afterClicks=38), dict(compactEdgeTrace=None), dict(tick=1073)]:
            self.assertEqual(lab.scaffold_counts(0, [before, dict(after, **change)]), (1, 0))
        for change in [dict(tick=1060), dict(confirmed=False), dict(kind="place")]:
            click2 = dict(click, **change)
            pair = [dict(r, compactEdgeTrace=dict(clicks=[click2])) for r in (before, after)]
            self.assertEqual(lab.scaffold_counts(0, pair), (1, 0))

    def test_rotations_and_proof_of_real_transit(self):
        for turn in range(4):
            lab.validate_start(turn, fixture(turn))
            result = lab.verify(*evidence(turn))
            self.assertEqual(result["ignitionTicks"], 390)
            self.assertEqual(result["entryTicks"], 500)
            self.assertEqual(result["entrySeconds"], 25)
            self.assertEqual(len(result["frame"]), 10)
            self.assertEqual(len(result["portal"]), 6)
            self.assertEqual(result["peakScaffold"], 1)
            self.assertNotEqual(lab.pool(turn), lab.pool((turn+1) % 4))

    def test_bad_fixture_and_interference(self):
        for block in ["obsidian", "water", "nether_portal", "dirt"]:
            cells = fixture(1)
            cells[lab.at(1, 0, 1, -1)] = block
            with self.subTest(block=block), self.assertRaises(RuntimeError):
                lab.validate_start(1, cells)
        for block in ["flowing_lava", "air", "obsidian"]:
            cells = fixture(2)
            cells[lab.at(2, 3, -1, 4)] = block
            with self.subTest(block=block), self.assertRaises(RuntimeError):
                lab.validate_start(2, cells)

    def test_ambiguous_or_indirect_cast_fails(self):
        for case in ("conventional", "wide", "large", "dry", "fake", "no_lava", "no_depletion",
                     "no_water_return", "lost_bucket", "wrong_side", "missing_rim", "no_growth"):
            turn, rows, changes, events = evidence()
            first, live, lit, last = rows
            if case == "conventional":
                live["plan"]["compactEdge"] = False
            elif case == "wide":
                live["scaffold"].append(lab.at(0, 0, 0, -5))
            elif case == "large":
                live["scaffold"] = [lab.at(0, x, y, 0) for x in range(5) for y in range(3)]
            elif case == "dry":
                live["water"].clear()
            elif case == "fake":
                live["water"] = [lab.at(0, 6, 1, 1)]
            elif case == "no_lava":
                del live["items"]["lava_bucket"]
            elif case == "no_depletion":
                lit["lava"] = first["lava"]
            elif case == "no_water_return":
                del last["items"]["water_bucket"]
            elif case == "lost_bucket":
                del last["items"]["bucket"]
            elif case == "wrong_side":
                for field in ("cooled", "gate"):
                    lit[field] = [(x, y, z+1) for x, y, z in lit[field]]
            elif case == "missing_rim":
                lit["cooled"].remove(lab.at(0, 1, 3, 0))
            elif case == "no_growth":
                live["cooled"].clear()
            with self.subTest(case=case), self.assertRaises(RuntimeError):
                lab.verify(turn, rows, changes, events)

    def test_untrusted_or_incomplete_history_fails(self):
        for case in ("obsidian", "diamond_pickaxe", "netherite_pickaxe", "hp", "gap", "death",
                     "acquire", "menu", "transfer", "late", "clock", "no_arrival"):
            turn, rows, changes, events = evidence(2)
            if case in lab.FORBIDDEN:
                rows[1]["items"][case] = 1
            elif case == "hp":
                rows[1]["hp"] = 19
            elif case == "gap":
                events.pop()
            elif case == "death":
                events[0]["type"] = "player_died"
            elif case == "acquire":
                events[0].update(type="mission_step_started", data=dict(tool="baritone.mine"))
            elif case == "menu":
                rows[-1]["screen"] = "loading"
            elif case == "transfer":
                changes.clear()
            elif case == "late":
                changes[0]["tick"] = rows[-2]["tick"]
            elif case == "clock":
                rows[1]["seconds"] = 100
            elif case == "no_arrival":
                rows[-1]["dim"] = lab.stair.OVER
            with self.subTest(case=case), self.assertRaises(RuntimeError):
                lab.verify(turn, rows, changes, events)

    def test_trial_issues_only_observations_between_start_and_cancel(self):
        turn, rows, changes, events = evidence()
        actions = []
        states = iter(rows[1:-1])

        def native(tool, **kwargs):
            actions.append(tool)
            if tool == "agent.campaign_start":
                return {"active": True}
            if tool == "agent.campaign_cancel":
                return {"active": False}
            if tool == "agent.campaign_status":
                row = next(states)
                return {"phase": row["phase"], "lastResult": {"next": row["plan"]}}
            if tool == "agent.wait":
                return dict(epoch="test", truncated=False, cursor=15, events=events)
            self.fail(tool)

        def control(key, *args):
            self.assertIn(key, ("events", "input-log"))
            return dict(last=0)

        def audit(_cursors, seen):
            if "agent.campaign_cancel" in actions:
                seen.extend(changes)

        with patch.object(lab, "setup"), patch.object(lab, "emit"), patch.object(lab.time, "sleep") as sleep, \
             patch.object(lab.qa_speed, "accelerate", return_value=dict(rate=100, multiplier=5)) as speed, \
             patch.object(lab.stair, "sample", side_effect=[dict(r) for r in rows]), \
             patch.object(lab.stair, "audit", side_effect=audit), \
             patch.object(lab.field, "counts", side_effect=[r["items"] for r in rows]), \
             patch.object(lab, "observe"), patch.object(lab, "read_scene", return_value={}), \
             patch.object(lab.mq, "call", side_effect=native), patch.object(lab.mq, "ctl", side_effect=control):
            result = lab.trial(None, "test", turn)
            self.assertEqual(result["entryTicks"], 500)
            self.assertEqual(result["speed"], dict(rate=100, multiplier=5))
            speed.assert_called_once_with(lab.mq.call)
            self.assertEqual(sleep.call_count, 3)
            self.assertTrue(all(c.args == (.012,) for c in sleep.call_args_list))
        self.assertEqual(actions, ["agent.campaign_start", "agent.campaign_status", "agent.campaign_status",
                                   "agent.wait", "agent.campaign_cancel"])

    def test_refuse_unrelated_client(self):
        with patch.object(lab.field, "INSTANCE", "unrelated"), patch.object(lab.lab, "launch") as launch:
            with self.assertRaises(RuntimeError):
                lab.run("unused", 0)
            launch.assert_not_called()


if __name__ == "__main__":
    unittest.main()
