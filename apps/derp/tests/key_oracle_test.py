#!/usr/bin/env python3
import sys,json,unittest
sys.dont_write_bytecode=True
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
import key_oracle as oracle
class KeyBoundary(unittest.TestCase):
 def value(self):return {'overflow':False,'rows':[['v',True,False,False,False,'BODY',True,False]],'active':['TR',False,'old',None]}
 def line(self,value):return 'Derp close callback rejected for view 4: DERP-KEY-SNAPSHOT '+json.dumps(value)
 def test_exact_native_view_and_scalar_target(self):
  value=self.value();self.assertEqual(oracle.snapshot(self.line(value)),{'view':4,**value})
  self.assertEqual(oracle.snapshot(self.line(dict(value,rows=[])))['rows'],[])
 def test_incomplete_or_ambiguous_cannot_establish_missing_window_key(self):
  variants=[dict(self.value(),overflow=True),dict(self.value(),view=30),dict(self.value(),rows=[[]]),dict(self.value(),active=['TR','false','old',None])]
  for value in variants:self.assertIsNone(oracle.snapshot(self.line(value)))
  line=self.line(self.value());self.assertIsNone(oracle.snapshot(line[:-1]));self.assertIsNone(oracle.snapshot(line.replace('view 4:','view 4x:')))
  self.assertIsNone(oracle.snapshot(line.replace('"overflow": false','"overflow": true,"overflow":false')))
  payload=json.dumps(self.value());payload=payload[:-1]+' '*(8192-len(payload))+'}'
  self.assertIsNone(oracle.snapshot('Derp close callback rejected for view 4: DERP-KEY-SNAPSHOT '+payload))
if __name__=='__main__':unittest.main()
