"""Offline evidence validation for exact-stock portal repairs."""
import unittest
import ruined_portal_lab as lab


def evidence(turn=0,case="base"):
    rim,aperture,gaps=lab.geometry(turn,case)
    start=dict(pos=list(lab.ORIGIN),hp=20,flint_and_steel=1,screen="playing",
               dim=lab.stair.OVER,tick=10,cursor=1,obsidian=len(gaps))
    rows=[start,dict(start,tick=55,cursor=3,obsidian=0),
          dict(start,tick=160,cursor=4,obsidian=0,dim=lab.stair.NETHER,pos=[1,52,0])]
    lit=dict(lab.stair.gate(lab.chamber(turn,case,True,True)),tick=55,cursor=3)
    changes=[dict(event="dimension",tick=152,**{"from":lab.stair.OVER,"to":lab.stair.NETHER})]
    cells=[]
    for p in sorted(gaps)+sorted(rim-gaps):
        cell=dict(pos=p,block="minecraft:obsidian",observed="minecraft:obsidian",verified=True,
                  breakConfirmed=False,placementConfirmed=p in gaps,
                  original="minecraft:air" if p in gaps else "minecraft:obsidian")
        if p in gaps:
            dy=1 if case=="base" else -1
            cell.update(clickedSupport=[p[0],p[1]-dy,p[2]],clickedFace=[0,dy,0],
                        clickedFrom=lab.ORIGIN,clickedTick=15+len(cells),beforeCount=len(gaps)-len(cells))
        cells.append(cell)
    builder=dict(tool="baritone.build",finished=True,completed=True,cells=cells)
    events=[dict(id=2,type="campaign_started"),dict(id=3,type="builder_ended",data=builder),
            dict(id=4,type="stopped",data=dict(reason="dimension_changed"))]
    return turn,case,rows,lit,changes,events


class Repairs(unittest.TestCase):
    def test_all_orientations(self):
        for turn in range(4):
            for case in ("base","side"):
                result=lab.verify(*evidence(turn,case))
                self.assertEqual(len(result["repairs"]),2 if case=="base" else 1)
                self.assertIsNone(lab.stair.gate(lab.chamber(turn,case)))
                self.assertIsNone(lab.stair.gate(lab.chamber(turn,case,True)))

    def test_only_dimension_reset_at_transit(self):
        for reason in ("death","cancelled","world_left",None):
            args=evidence()
            args[-1][-1]["data"]["reason"]=reason
            with self.assertRaisesRegex(RuntimeError,"unexpected interruption"):
                lab.verify(*args)
        args=evidence()
        args[2].insert(-1,dict(args[2][1],cursor=4,tick=88))
        with self.assertRaisesRegex(RuntimeError,"dimension reset"):
            lab.verify(*args)
        for kind in ("stopped","campaign_started","mission_step_started","campaign_ended","block_mined"):
            args=evidence()
            args[2][-1]["cursor"]=5
            args[-1].append(dict(id=5,type=kind,data=dict(reason="dimension_changed",tool="baritone.mine")))
            with self.subTest(kind=kind),self.assertRaises(RuntimeError):
                lab.verify(*args)

    def test_bad_click(self):
        for key,val in dict(clickedSupport=[0,0,0],clickedFace=[0,-1,0],clickedTick=16,
                            clickedFrom=[0,0,0],beforeCount=3,verified=False,breakConfirmed=True,
                            placementConfirmed=False,original="minecraft:obsidian").items():
            args=evidence()
            args[-1][-2]["data"]["cells"][0][key]=val
            with self.subTest(key=key),self.assertRaises(RuntimeError):
                lab.verify(*args)

    def test_extra_stock_or_scaffold(self):
        args=evidence()
        args[2][0]["obsidian"]+=1
        with self.assertRaises(RuntimeError):
            lab.verify(*args)
        args=evidence()
        args[-1][-2]["data"]["cells"].append(dict(block="minecraft:cobblestone"))
        with self.assertRaises(RuntimeError):
            lab.verify(*args)

    def test_reject_wrong_gate_or_unconfirmed_entry(self):
        for index,field,value in ((3,"portal",[]),(3,"frame",[]),(3,"tick",152),(3,"cursor",1)):
            args=evidence()
            args[index][field]=value
            with self.assertRaises(RuntimeError):
                lab.verify(*args)
        for index in (4,5):
            args=evidence()
            args[index].pop()
            with self.assertRaises(RuntimeError):
                lab.verify(*args)


if __name__=="__main__":
    unittest.main()
