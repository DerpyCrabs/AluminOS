#!/usr/bin/env python3
import importlib.util,json,sys,unittest
sys.dont_write_bytecode=True
from pathlib import Path
p=Path(__file__).resolve().parents[1]/'scheduler_oracle.py';spec=importlib.util.spec_from_file_location('scheduler_oracle',p);oracle=importlib.util.module_from_spec(spec);spec.loader.exec_module(oracle)
class SchedulerSnapshot(unittest.TestCase):
 def record(self):return {'overflow':False,'count':3,'counts':{'dispatch-arm':1,'timeout-admit':1,'dispatch-armed':1},'timers':[2],'dispatchers':[1],'tail':[['dispatch-arm',1,0],['timeout-admit',2,0],['dispatch-armed',1,1]]}
 def line(self,value):return 'Derp close callback rejected for view 4: DERP-SCHED-SNAPSHOT '+json.dumps(value)
 def test_exact_view_and_finite_pending_admissions(self):
  data=self.record();self.assertEqual(oracle.snapshot(self.line(data)),{'view':4,**data});self.assertEqual(oracle.snapshots(self.line(data)+'\nnoise\n'),[{'view':4,**data}])
 def test_overflow_malformed_and_missing_counts_cannot_support_absence_inference(self):
  variants=[dict(self.record(),overflow=True),dict(self.record(),timerCallbacksObserved='false'),dict(self.record(),view=30),dict(self.record(),count=4096,counts={'dispatch-arm':4096}),dict(self.record(),count=4),dict(self.record(),timers=[2,2]),dict(self.record(),timers=[False]),dict(self.record(),tail=[['unknown',1,0]]),dict(self.record(),tail=[[[],1,0]]),dict(self.record(),tail=[['timeout-admit',1,-1]])]
  for value in variants:self.assertIsNone(oracle.snapshot(self.line(value)),value)
  self.assertIsNone(oracle.snapshot('Derp close callback rejected for view 4'))
  self.assertIsNone(oracle.snapshot(self.line(self.record()).replace('for view 4:','for view 4x:')))
  self.assertIsNone(oracle.snapshot(self.line(self.record()).replace('"overflow": false','"overflow": true, "overflow": false')))
 def test_unobserved_timer_metadata_is_preserved(self):
  value=dict(self.record(),timerCallbacksObserved=False)
  self.assertIs(oracle.snapshot(self.line(value))['timerCallbacksObserved'],False)
 def test_emitted_limit_and_truncated_json_never_prove_complete_snapshot(self):
  oversized=self.line(self.record())[:-1]+' '*9000+'}'
  self.assertIsNone(oracle.snapshot(oversized))
  self.assertIsNone(oracle.snapshot(oversized[:8192]))
  self.assertIsNone(oracle.snapshot(self.line(self.record())[:-1]))
 def test_entire_emitted_detail_includes_the_snapshot_prefix(self):
  line=self.line(self.record())
  payload=line[line.index('{'):]
  payload=payload[:-1]+' '*(8192-len(payload.encode()))+'}'
  self.assertEqual(len(payload.encode()),8192)
  self.assertIsNone(oracle.snapshot('Derp close callback rejected for view 4: DERP-SCHED-SNAPSHOT '+payload))
class NativeFocusAcknowledgement(unittest.TestCase):
 def test_only_completed_focus_can_authorize_following_content_input(self):
  focus='ViewFocus { window: Some(WindowId(NodeId(15))), active: true } result=Ok(Completed)\n'
  self.assertEqual(oracle.focused_window(focus),15)
  self.assertIsNone(oracle.focused_window(focus.replace('Completed','Busy')))
  self.assertIsNone(oracle.focused_window(focus+'ViewFocus { window: None, active: true } result=Ok(Completed)\n'))
  self.assertIsNone(oracle.focused_window(focus+focus.replace('active: true','active: false')))
  self.assertEqual(oracle.focused_window(focus+focus.replace('NodeId(15)','NodeId(150)')),150)

class DiagnosticVetoLifetime(unittest.TestCase):
 record=SchedulerSnapshot.record
 line=SchedulerSnapshot.line
 def serial(self):
  return '\n'.join(['https-admission cpp=17 path=/api/events/stream accepted-before=0',
   'https-admission cpp=17 native=19 accepted-after=1','browser-response id=19 headers=200 fields=7',
   'derp-feed delivery view=3 channel=1 epoch=3 kind=0',
   'https-admission cpp=49 path=/api/events/stream accepted-before=8',
   'https-admission cpp=49 native=51 accepted-after=9','browser-response id=51 headers=200 fields=7',
   self.line(self.record()),self.line(self.record()).replace('view 4:','view 3:'),
   'Shell application close view=4 request-status=6','Shell application close view=3 request-status=6'])
 def test_both_vetoed_views_and_actual_open_transport_lease_remain_live(self):
  serial=self.serial()
  self.assertEqual(oracle.live_diagnostic_veto(serial),{'producer_view':3,'producer_channel':1,'producer_lease':3,'primary_native':19,'app_native':51})
  for suffix in ('browser-response id=51 finish=6','Shell retirement cancel view=3','derp-native closed view=4 result=Ok(())','derp-feed delivery view=3 channel=1 epoch=3 kind=1','derp-feed delivery view=4 channel=4 epoch=7 kind=0'):
   self.assertIsNone(oracle.live_diagnostic_veto(serial+'\n'+suffix),suffix)
  self.assertIsNone(oracle.live_diagnostic_veto(serial.replace('view=3 request-status=6','view=30 request-status=6')))

if __name__=='__main__':unittest.main()
