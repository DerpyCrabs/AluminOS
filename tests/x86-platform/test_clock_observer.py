"""Executable observer/cleanup controls; no guest or QMP connection."""
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest

ROOT=Path(__file__).resolve().parents[2]
def load(name,path):
 spec=importlib.util.spec_from_file_location(name,path);m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m);return m
clock=load('test_owned_clock',Path(__file__).with_name('clock_observer.py'))
policy=load('test_owned_policy',Path(__file__).with_name('clock_policy.py'))
LINE=b'AluminOS-kvm-wall-clock source=kvm-clock-pairing status=0 unix-ns=1450000000000 paired-ns=457000000000 received-ns=457000000001 origin-ns=7000000000 reason=2\n'
class Observations(unittest.TestCase):
 def initial(self):
  c=clock.Collector();c.feed(b'',100,101,0,1,(1,2),0);return c
 def test_offsets_and_partial_line_use_original_read_bounds(self):
  c=self.initial();c.bind(('owned',));c.feed(LINE[:25],110,111,10,11,(1,2),25);c.feed(LINE[25:],120,121,20,21,(1,2),len(LINE));r=c.finish()[0]
  self.assertEqual((r['begin'],r['end']),(0,len(LINE)));self.assertEqual((r['before_ns'],r['after_ns']),(100,121));self.assertEqual((r['lower_poll'],r['upper_poll']),(0,2))
 def test_backlog_gaps_replacement_truncation_and_partial_reject(self):
  c=clock.Collector()
  with self.assertRaises(clock.ObservationError):c.feed(LINE,100,101,0,1,(1,2),len(LINE))
  for change in ('gap','inode','backlog','backward'):
   c=self.initial();args=[LINE,110,111,10,11,(1,2),len(LINE)]
   if change=='gap':args[4]=clock.LIMIT+1
   if change=='inode':args[5]=(1,3)
   if change=='backlog':args[6]=clock.MAX_READ+1
   if change=='backward':args[1]=99
   with self.assertRaises(clock.ObservationError):c.feed(*args)
  c=self.initial();c.feed(LINE,110,111,10,11,(1,2),len(LINE))
  with self.assertRaises(clock.ObservationError):c.feed(b'',120,121,20,21,(1,2),0)
  c=self.initial();c.feed(LINE[:20],110,111,10,11,(1,2),20)
  with self.assertRaises(clock.ObservationError):c.finish()
  with self.assertRaises(clock.ObservationError):c.feed(LINE[20:],clock.LIMIT+120,clock.LIMIT+121,clock.LIMIT+20,clock.LIMIT+21,(1,2),len(LINE))
 def test_producer_identity_is_immutable(self):
  c=self.initial();c.bind((1,'a'))
  with self.assertRaises(clock.ObservationError):c.bind((1,'b'))
 def test_real_serial_producer_without_qmp(self):
  base=ROOT/'target/clock-observer-controls';base.mkdir(parents=True,exist_ok=True)
  out=Path(tempfile.mkdtemp(prefix='producer-',dir=base));serial=out/'serial.log';o=clock.SerialObserver(serial,out);o.start();process=None
  try:
   with serial.open('wb')as stream:
    o.wait_ready();process=subprocess.Popen([sys.executable,'-u','-c','import sys,time; time.sleep(.15); print('+repr(LINE.decode().strip())+'); sys.stdout.flush(); time.sleep(3)'],stdout=stream)
    o.bind(process.pid);deadline=time.monotonic()+2
    while not o.collector.records and not o.error and time.monotonic()<deadline:time.sleep(.02)
    result=o.stop();self.assertIsNone(result['error']);self.assertEqual(len(result['records']),1)
    record=result['records'][0];self.assertLessEqual(record['mono_after_ns']-record['mono_before_ns'],clock.LIMIT)
    self.assertEqual(serial.read_bytes()[record['begin']:record['end']],LINE)
  finally:
   if process is not None:process.terminate();process.wait()
   o.stop()
 def test_qualification_failure_never_prevents_quit_or_reap(self):
  with tempfile.TemporaryDirectory()as temporary:
   path=Path(temporary)/'result.json';calls=[]
   def fail():calls.append('qualify');raise ValueError('native evidence rejected')
   with self.assertRaises(clock.ObservationError):clock.quit_and_reap(fail,lambda:calls.append('quit'),lambda:calls.append('reap')or 0,path)
   self.assertEqual(calls,['qualify','quit','reap']);self.assertIn('qualification',json.loads(path.read_text())['errors'])
   def broken():raise RuntimeError('quit transport failed')
   with self.assertRaises(clock.ObservationError):clock.quit_and_reap(fail,broken,lambda:7,path)
   self.assertEqual(set(json.loads(path.read_text())['errors']),{'qualification','qmp_quit','reap'})
 def test_qualifier_interrupt_still_quits_reaps_and_propagates(self):
  with tempfile.TemporaryDirectory()as temporary:
   calls=[]
   def interrupt():raise KeyboardInterrupt()
   with self.assertRaises(KeyboardInterrupt):clock.quit_and_reap(interrupt,lambda:calls.append('quit'),lambda:calls.append('reap')or 0,Path(temporary)/'result.json')
   self.assertEqual(calls,['quit','reap'])
 def test_observer_cleanup_exception_cannot_mask_original_failure(self):
  class Gate:
   def close_quiet(self):raise ValueError('observer failed')
  class Child:
   def __init__(self):self.killed=False;self.reaped=False
   def poll(self):return None
   def kill(self):self.killed=True
   def wait(self,timeout):self.reaped=True;return 0
  with tempfile.TemporaryDirectory()as temporary:
   child=Child();result=clock.close_owned(child,None,Gate(),Path(temporary)/'cleanup.json',True)
   self.assertTrue(child.killed and child.reaped);self.assertIn('observer',result['errors'])
class Tool(unittest.TestCase):
 def test_validator_subprocess_is_bounded_before_owned_cleanup(self):
  from unittest.mock import patch
  with tempfile.TemporaryDirectory()as temporary:
   gate=clock.ClockGate.__new__(clock.ClockGate);gate.out=Path(temporary);gate.args=[];gate.tool=Path('/pinned/tool');gate.tool_proof={'proof':'pinned'}
   gate.prepared={'loader_prefix':[],'clock':{'stamp_realtime_ns':1,'stamp_monotonic_ns':1},'clock_policy':{'kind':'legacy-browser-450'},'bundle_manifest_sha256':'pinned'}
   cert={'notBefore':'Jan  1 00:00:00 2020 GMT','notAfter':'Jan  1 00:00:00 2030 GMT'}
   with patch.object(clock.ssl._ssl,'_test_decode_cert',return_value=cert),patch.object(clock,'verify_tool',return_value=(gate.tool,gate.tool_proof)),patch.object(clock.subprocess,'run',return_value=subprocess.CompletedProcess([],0))as run:
    gate._invoke('final',[])
    self.assertEqual(run.call_args.kwargs['timeout'],10)
 def test_binary_include_source_and_symlink_drift_reject_before_guest(self):
  with tempfile.TemporaryDirectory()as temporary:
   out=Path(temporary);(out/'xtask/src').mkdir(parents=True);(out/'target/kvm-clock-validator').mkdir(parents=True)
   for name in ('Cargo.lock','Cargo.toml','xtask/Cargo.toml'):(out/name).write_text('source')
   (out/'xtask/fixture.txt').write_text('included');(out/'xtask/src/main.rs').write_text('const X:&str=include_str!("../fixture.txt");')
   tool=out/'target/kvm-clock-validator/xtask';tool.write_bytes(b'unit-not-executed')
   manifest=tool.parent/'manifest.json';manifest.write_text(json.dumps(dict(sources=clock.tool_sources(out),binary_sha256=clock.sha(tool))))
   clock.verify_tool(out);(out/'xtask/fixture.txt').write_text('changed')
   with self.assertRaises(ValueError):clock.verify_tool(out)
   (out/'xtask/fixture.txt').write_text('included');tool.write_bytes(b'changed')
   with self.assertRaises(ValueError):clock.verify_tool(out)
   tool.write_bytes(b'unit-not-executed');target=tool.parent/'original';tool.rename(target);tool.symlink_to(target)
   with self.assertRaises(ValueError):clock.verify_tool(out)

class Policy(unittest.TestCase):
 def make(self,out,fresh):
  (out/'fat').mkdir();name='browser-kvm-clock-launch-contract.txt' if fresh else 'browser-gpu-launch-contract.txt';(out/'fat/launch-contract').write_bytes((ROOT/'board/qemu-q35'/name).read_bytes())
  pins=policy.FRESH_PINS if fresh else {'kernel/Cargo.toml':policy.LEGACY_CARGO};(out/'source-manifest.json').write_text(json.dumps({'files':pins}))
  features=['test-browser-gpu','test-browser-shell','test-browser-shell-input']+([policy.FRESH_FEATURE]if fresh else [])
  (out/'build-command.txt').write_text('cargo --target /frozen/x86_64-unknown-none.json '+ ' '.join('--features '+f for f in features))
 def test_policy_is_exact_contract_source_and_features(self):
  for fresh in (True,False):
   with tempfile.TemporaryDirectory()as temporary:
    out=Path(temporary);self.make(out,fresh);self.assertEqual(policy.select(out)['kind'],'fresh-kvm-pairing-v1'if fresh else'legacy-browser-450')
    command=out/'build-command.txt';command.write_text(command.read_text()+' --features unexpected')
    with self.assertRaises(ValueError):policy.select(out)
  with tempfile.TemporaryDirectory()as temporary:
   out=Path(temporary);self.make(out,True);m=json.loads((out/'source-manifest.json').read_text());m['files']['arch/x86_64/wall_clock.rs']='0'*64;(out/'source-manifest.json').write_text(json.dumps(m))
   with self.assertRaises(ValueError):policy.select(out)
 def test_contract_cannot_hide_feature_or_select_from_environment(self):
  import os
  from unittest.mock import patch
  with tempfile.TemporaryDirectory()as temporary:
   out=Path(temporary);self.make(out,False)
   with patch.dict(os.environ,{'ALUMINOS_X86_WALL_CLOCK':'kvm-pairing-v1'}):self.assertEqual(policy.select(out)['kind'],'legacy-browser-450')
   (out/'build-command.txt').write_text((out/'build-command.txt').read_text()+' --features '+policy.FRESH_FEATURE)
   with self.assertRaises(ValueError):policy.select(out)
if __name__=='__main__':unittest.main()
