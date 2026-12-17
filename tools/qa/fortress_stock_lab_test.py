import unittest

from fortress_hunt_lab_test import replay
from fortress_stock_lab import FILLER, GOAL, WAVES, prove


class StockTest(unittest.TestCase):
    def setUp(self):
        self.rows=replay("gallery")
        for i,r in enumerate(self.rows):
            r.update(ids=[1] if i>=6 else [],menu=False,free=2,pearls=4,powder=0,eyes=0,complete=False)
        self.rows.append(dict(self.rows[-1],tick=160,rods=1,free=1,ids=[2]))
        self.rows.append(dict(self.rows[-1],tick=180,rods=2,free=1,ids=[]))
        self.rows.append(dict(self.rows[-1],tick=200,rods=0,free=2,pearls=0,eyes=4,complete=True))
        self.scores=dict(kills=2,rods=2,powder=4,eyes=4)

    def test_exact_accounting(self):
        self.assertEqual(len(FILLER),27)
        self.assertTrue(prove("gallery",self.rows,self.scores,True)["eye"])
        self.assertNotIn("LootTable",WAVES)
        self.assertEqual(GOAL["goal"],"eyes")
        self.assertFalse(set(GOAL)&{"x","y","z","destination","target"})

    def test_receipt_mismatch(self):
        for k in self.scores:
            with self.assertRaises(RuntimeError):
                prove("gallery",self.rows,{**self.scores,k:self.scores[k]-1},True)

    def test_no_credit_for_supplied_or_incomplete_gains(self):
        for i,key,val in [(0,"rods",1),(0,"free",4),(0,"powder",1),(-1,"complete",False),
                          (-1,"pearls",1),(-3,"ids",[1])]:
            rows=self.rows.copy()
            rows[i]=dict(rows[i],**{key:val})
            with self.assertRaises(RuntimeError):
                prove("gallery",rows,self.scores,True)
