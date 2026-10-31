#!/usr/bin/env python3
"""Deterministic scalar protocol controls; no synthetic performance evidence."""
import sys,unittest
from pathlib import Path
sys.dont_write_bytecode=True
from idle_diagnostic import COUNTERS,snapshots,interval

def line(index):
    values=dict.fromkeys(COUNTERS,0)
    values.update(Poll=20*index,Immediate=index,Native=index,Timer=2*index,Retired=4*index,Empty=10*index,Requested10ms=10*index,WaitEnter=10*index,Actual10ms=10*index,WaitReturn=10*index,WaitNs=100*index,Changed=2*index,Woken=index,TimedOut=7*index,SchedulerBudget=15*index,SchedulerIdle=500*index,Scheduler1ms=500*index,LegacyStallCalls=400*index,LegacyStallNs=20_000_000*index)
    return 'AluminOS: browser-native native-idle version=1 seq=%d ns=%d overflow=false dropped=0 '%(index,index*1_000_000_000)+' '.join(f'{key}={value}' for key,value in values.items())+' smp=false arch-idle-available=false\n'

class Controls(unittest.TestCase):
 def test_complete_actual_categories_and_bounded_delta(self):
    before=line(1);during=''.join(line(i) for i in range(2,12));result=interval(before,during)
    self.assertEqual(result['native_snapshot_seconds'],10);self.assertEqual(result['deltas']['LegacyStallCalls'],4000)
    self.assertEqual(result['deltas']['LegacyStallNs'],200_000_000);self.assertFalse(result['actual_park_count_available'])
    self.assertEqual(snapshots(line(1)+line(2)[:-1]),snapshots(line(1)), 'incomplete serial tail is excluded')
 def test_missing_disabled_corrupt_and_over_rate_snapshots_reject(self):
    for before,during in [('',line(1)),(line(1),''),(line(1),line(3)),(line(1),line(2).replace('ns=2000000000','ns=1500000000'))]:
     with self.assertRaises(ValueError):interval(before,during)
    for wrong in [line(1).replace('overflow=false','overflow=true'),line(1).replace('dropped=0','dropped=1'),line(1).replace('arch-idle-available=false','arch-idle-available=true'),line(1).replace('smp=false','smp=true'),line(1).replace('version=1','version=2'),line(1).replace(' Poll=20',' Poll=20 Poll=20'),line(1).replace('Poll=20','Poll=-1')]:
     with self.assertRaises(ValueError):snapshots(wrong)
 def test_result_buckets_retirement_and_stall_relationships(self):
    for old,new in [('WaitReturn=10','WaitReturn=9'),('WaitEnter=10','WaitEnter=14'),('Empty=10','Empty=11'),('Actual10ms=10','Actual10ms=9'),('Retired=4','Retired=5'),('LegacyStallCalls=400','LegacyStallCalls=501')]:
     with self.assertRaises(ValueError):snapshots(line(1).replace(old,new))
 def test_summary_cannot_hide_counter_regression(self):
    with self.assertRaises(ValueError):snapshots(line(1)+line(2).replace('Poll=40','Poll=19'))
    with self.assertRaises(ValueError):snapshots(line(1).replace('Poll=20','Poll=18446744073709551616'))
 def test_terminal_guard_precedes_diagnostic_host_access(self):
    source=(Path(__file__).resolve().parents[2]/'kernel/src/browser_guest.rs').read_text()
    dispatch=source.split('let result = require(scheduler.run(1));',1)[1]
    before_terminal=dispatch.split('if TERMINAL.load(Ordering::Acquire)',1)[0]
    self.assertNotIn('host.now_ns()',before_terminal)
    self.assertNotIn('browser_idle::',before_terminal)

if __name__=='__main__':unittest.main()
