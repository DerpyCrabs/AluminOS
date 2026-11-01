"""Actual entry pump/runtime/outer tick composition; deterministic mind-only host."""
import hashlib
import json
import os
import resource
import signal
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[2]
HERE=Path(__file__).resolve().parent

def function(text,anchor):
    if text.count(anchor)!=1:raise ValueError('unique actual function required: '+anchor)
    start=text.index(anchor);body=text.index('{',start);depth=1;end=body+1
    while depth:
        depth+=(text[end]=='{')-(text[end]=='}');end+=1
    return text[start:end]+'\n'

def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()

class Pump(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if socket.gethostname()!='lunarempire':raise RuntimeError('actual runtime executable requires mind')
        resource.setrlimit(resource.RLIMIT_CORE,(0,0))
        base=ROOT/'target/shell-retirement';base.mkdir(parents=True,exist_ok=True)
        cls.out=Path(tempfile.mkdtemp(prefix='pump-composition-',dir=base));print('Retained pump composition:',cls.out,flush=True)
        source=cls.out/'src';source.mkdir()
        entry=ROOT/'personality/libc/browser-entry/entry.cpp';embedding=ROOT/'personality/browser-shell/Embedding.cpp'
        shell=ROOT/'kernel/src/shell_native.rs';guest=ROOT/'kernel/src/browser_guest.rs'
        (source/'entry-pump.inc').write_text(function(entry.read_text(),'extern "C" uint32_t aluminos_browser_entry_v1_pump('))
        boundary=''.join(function(embedding.read_text(),a)for a in ('extern "C" uint32_t aluminos_shell_v1_retirement_due()', 'extern "C" [[clang::disable_tail_calls]] void aluminos_shell_v1_collect_retired_at_boundary()'))
        diagnostic='''#include "'''+str(ROOT/'toolchains/cxx/libc-memory-latency/retention-log.h')+'''"
unsigned retirement_diagnostic_records=0,retirement_diagnostic_due_state=~0u,retirement_diagnostic_collections=0;
'''+function(embedding.read_text(),'void retirement_phase(')
        (source/'retirement-diagnostic.inc').write_text(diagnostic)
        wake='''    // Return to this outer boundary even when the engine has no other work.
    // The callback carries no view/GC root and never collects on its stack.
    if (!retirement_wake_pending && retirement_barriers.size()<retired_views.size()) {
        retirement_wake_pending=true;
        aluminos_browser_v1_enqueue_after(250,AluminOSBrowser::owned_task([] {
            retirement_wake_pending=false;
            retirement_phase(7);
        }));
        retirement_phase(6);
    }
'''
        assert boundary.count(wake)==1
        (source/'retirement-boundary.inc').write_text(boundary)
        (source/'old-retirement-boundary.inc').write_text(boundary.replace(wake,'').replace(' && !retirement_wake_pending',''))
        owned=ROOT/'personality/libc/browser/OwnedTask.h'
        (source/'owned-task.inc').write_text(function(owned.read_text(),'template<typename F>\nAluminosBrowserTask owned_task('))
        (source/'tick.inc').write_text(function(shell.read_text(),'pub fn tick()'))
        g=guest.read_text();anchor='        let result = unsafe {aluminos_browser_entry_v1_pump(1)};';assert g.count(anchor)==1
        start=g.index(anchor);end=g.index('crate::shell_native::tick();',start)+len('crate::shell_native::tick();')
        (source/'outer.inc').write_text('{\n'+g[start:end]+'\nresult\n}\n')
        for old,new in [('pump.cpp','pump.cpp'),('pump.rs','main.rs')]:shutil.copyfile(HERE/'fixtures'/old,source/new)
        (cls.out/'Cargo.toml').write_text('[package]\nname="retirement-pump-composition"\nversion="0.0.0"\nedition="2024"\n[workspace]\n[features]\ndefault=["test-browser-shell"]\ntest-browser-shell=[]\n[dependencies]\naluminos-browser-runtime={path='+json.dumps(str(ROOT/'personality/browser-runtime'))+'}\n')
        compiler=Path(shutil.which('c++')).resolve();tool=Path('/home/crab/Projects/AluminOS-mind/target/rust-nightly-2026-10-26/bin')
        cls.env=dict(os.environ,CARGO_HOME='/home/crab/Projects/AluminOS-mind/target/cargo-home',CARGO_BUILD_JOBS='2',CARGO_NET_OFFLINE='true',RUSTC=str(tool/'rustc'),RUSTDOC=str(tool/'rustdoc'))
        for key in ('RUSTFLAGS','CARGO_ENCODED_RUSTFLAGS','LD_PRELOAD','LD_AUDIT'):cls.env.pop(key,None)
        paths=[ROOT/'toolchains/cxx/libc-memory-latency/retention-log.h',ROOT/'personality/libc/include/aluminos/runtime-v1.h',entry,embedding,shell,guest,owned,ROOT/'personality/libc/browser/include/aluminos/browser-v1.h',ROOT/'personality/browser-runtime/src/lib.rs',ROOT/'personality/browser-runtime/src/exports.rs',ROOT/'services/executor/src/lib.rs',ROOT/'services/executor/src/queue.rs',ROOT/'personality/libc/browser-entry/entry.h',ROOT/'personality/libc/browser/include/aluminos/interaction-v1.h',compiler,tool/'cargo',tool/'rustc',HERE/'fixtures/pump.cpp',HERE/'fixtures/pump.rs',Path(__file__)]
        (cls.out/'inputs.json').write_text(json.dumps({str(p):sha(p)for p in paths},sort_keys=True,indent=2)+'\n')
        cls.binaries={}
        for variant in ('old','production'):
            obj=cls.out/(variant+'.o')
            commands=[[str(compiler),'-std=c++23','-O0','-fno-exceptions','-fno-rtti',*(['-DOLD_BOUNDARY']if variant=='old'else[]),'-I'+str(ROOT/'personality/libc/include'),'-I'+str(ROOT/'personality/libc/browser-entry'),'-I'+str(ROOT/'personality/libc/browser/include'),'-c',str(source/'pump.cpp'),'-o',str(obj)], [str(tool/'cargo'),'rustc','--offline','--manifest-path',str(cls.out/'Cargo.toml'),'--target-dir',str(cls.out/('build-'+variant)),'--','-C','link-arg='+str(obj),'-C','link-arg=-lstdc++']]
            (cls.out/(variant+'-commands.json')).write_text(json.dumps(commands,indent=2)+'\n')
            for i,argv in enumerate(commands):
                with(cls.out/f'{variant}-build-{i}.log').open('xb')as log:subprocess.run(argv,env=cls.env,stdout=log,stderr=subprocess.STDOUT,check=True,timeout=90)
            cls.binaries[variant]=cls.out/('build-'+variant)/'debug/retirement-pump-composition'
        assert {str(p):sha(p)for p in paths}==json.loads((cls.out/'inputs.json').read_text())

    def case(self,name,expected=0,variant='production'):
        with(self.out/(variant+'-'+name+'.log')).open('xb')as log:result=subprocess.run([str(self.binaries[variant]),name],env=self.env,stdout=log,stderr=subprocess.STDOUT,timeout=5)
        self.assertEqual(result.returncode,expected,(variant,name,self.out))
        if variant=='production' and expected==0 and name in ('progress','rearm','dedup'):
            lines=(self.out/(variant+'-'+name+'.log')).read_text().splitlines()
            phases=[int(line.split(' phase=')[1].split()[0])for line in lines if 'AluminOS-shell-retirement-phase phase='in line]
            self.assertLessEqual(len(phases),64)
            self.assertEqual(phases.count(3),phases.count(4))
            self.assertEqual(phases.count(3),phases.count(5))
            self.assertEqual(phases.count(6),phases.count(7))
            self.assertLess(phases.index(3),phases.index(4))
            self.assertLess(phases.index(4),phases.index(5))


    def test_old_idle_host_poll_and_wake_strand_later_boundary(self):self.case('idle-old',44,'old')
    def test_old_runnable_and_timer_controls_reach_boundary(self):
        for name in ('runnable-old','timer-old'):self.case(name,0,'old')
    def test_actual_product_wake_returns_to_due_outer_collection(self):self.case('progress')
    def test_pending_wake_deduplicates_early_outer_ticks(self):self.case('dedup-early')
    def test_pending_wake_survives_intervening_long_callback(self):self.case('dedup')
    def test_rearm_only_while_retirement_still_pending(self):self.case('rearm')
    def test_empty_or_all_barriers_queued_does_not_arm(self):
        for name in ('empty','all-barriers'):self.case(name)
    def test_shutdown_discards_capture_and_cannot_resume_entry_pump(self):self.case('shutdown')
    def test_collection_from_callback_or_destructor_is_rejected(self):
        for name in ('collect-in-callback','collect-in-destructor'):self.case(name,-signal.SIGABRT)

if __name__=='__main__':unittest.main()
