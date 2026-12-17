"""Regression checks for the S21 capture and dry escape evidence."""
import hashlib
import unittest

import beach_forage_lab as lab


def evidence():
    rows = [dict(pos=list(lab.at(0,int(z>=5),z)),ground=True,wet=False,tick=z*6,
                 hp=20,air=300,cursor=2 if z else 0,
                 strategy="leave_forage_pocket" if z<4 else "surface_forage")
            for z in range(9)]
    return rows,dict(epoch="E",cursor=2,truncated=False,events=[
        dict(id=1,type="campaign_started"),
        dict(id=2,type="mission_ended",data=dict(next=dict(kind="forage")))])


class Beach(unittest.TestCase):
    def test_capture(self):
        cells = lab.fixture()
        canonical = "\n".join(f"{x-lab.ORIGIN[0]},{y-lab.ORIGIN[1]},{z-lab.ORIGIN[2]} {block}"
                              for (x,y,z),block in sorted(cells.items()))
        self.assertEqual(hashlib.sha256(canonical.encode()).hexdigest(), "ec8457cea1ad94b7adf66a337646c13ba3da6952b8a94b087f6c563666dcf1d9")
        self.assertEqual(cells[lab.ORIGIN],"leaf_litter[facing=south,segment_amount=3]")
        self.assertEqual(sum("seagrass" in b for b in cells.values()),43)
        self.assertEqual(sum("litter" in b for b in cells.values()),17)
        self.assertEqual(sum(b=="water[level=0]" for b in cells.values()),601)
        self.assertEqual(sum("oak_leaves" in b for b in cells.values()),54)
        self.assertEqual(len(lab.KIT),24)
        self.assertEqual(lab.KIT["cooked_mutton"],1)
        self.assertEqual(lab.KIT["cobblestone"],116)

    def test_commands_preserve_the_whole_crop(self):
        cells = lab.fixture()
        world = {}
        for (x,y,z),(a,b,c),state in lab.layout(cells):
            for i in range(x,a+1):
                for j in range(y,b+1):
                    for k in range(z,c+1):
                        self.assertNotIn((i,j,k),world)
                        world[i,j,k]=state
        for x in range(-10,11):
            for y in range(-6,6):
                for z in range(-10,11):
                    p = lab.at(x,y,z)
                    self.assertEqual(cells.get(p),world.get(p))

    def test_timed_exit(self):
        rows,page = evidence()
        proof = lab.verify(rows,"E",page)
        self.assertTrue(proof["emergency"])
        self.assertEqual(proof["distance"],8)
        for r in rows:
            r["strategy"]="surface_forage"
        self.assertFalse(lab.verify(rows,"E",page)["emergency"])

    def test_failure_modes(self):
        for key,bad in dict(pos=list(lab.at(0,-1,-5)), hp=19, wet=True, air=299,
                            ground=False, tick=420, cursor=0).items():
            rows,page = evidence()
            rows[-1][key]=bad
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                lab.verify(rows,"E",page)
        rows,page=evidence()
        with self.assertRaises(RuntimeError):
            lab.verify(rows[:-1],"E",page)
        for r in rows:
            r["tick"]*=6
        with self.assertRaises(RuntimeError):
            lab.verify(rows,"E",page)

    def test_reject_edits_and_wrong_campaign(self):
        for kind in ("block_mined","block_placed","disconnected","campaign_ended","player_hurt"):
            rows,page=evidence()
            page["events"].append(dict(type=kind,id=3))
            page["cursor"]=3
            with self.assertRaises(RuntimeError):
                lab.verify(rows,"E",page)
        rows,page=evidence()
        page["events"][1]["data"]["next"]["kind"]="scout"
        with self.assertRaises(RuntimeError):
            lab.verify(rows,"E",page)


if __name__=="__main__":
    unittest.main()
