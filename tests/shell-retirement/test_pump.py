"""Actual entry pump/runtime/outer tick composition; deterministic mind-only host."""
import hashlib
import json
import os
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
        base=ROOT/'target/shell-retirement';base.mkdir(parents=True,exist_ok=True)
        cls.out=Path(tempfile.mkdtemp(prefix='pump-composition-',dir=base));print('Retained pump composition:',cls.out,flush=True)
        source=cls.out/'src';source.mkdir()
        entry=ROOT/'personality/libc/browser-entry/entry.cpp';embedding=ROOT/'personality/browser-shell/Embedding.cpp'
        shell=ROOT/'kernel/src/shell_native.rs';guest=ROOT/'kernel/src/browser_guest.rs'
        (source/'entry-pump.inc').write_text(function(entry.read_text(),'extern "C" uint32_t aluminos_browser_entry_v1_pump('))
        (source/'retirement-boundary.inc').write_text(''.join(function(embedding.read_text(),a)for a in ('extern "C" uint32_t aluminos_shell_v1_retirement_due()', 'extern "C" [[clang::disable_tail_calls]] void aluminos_shell_v1_collect_retired_at_boundary()')))
        (source/'tick.inc').write_text(function(shell.read_text(),'pub fn tick()'))
        g=guest.read_text();anchor='        let result = unsafe {aluminos_browser_entry_v1_pump(1)};';assert g.count(anchor)==1
        start=g.index(anchor);end=g.index('crate::shell_native::tick();',start)+len('crate::shell_native::tick();')
        (source/'outer.inc').write_text('{\n'+g[start:end]+'\nresult\n}\n')
        for old,new in [('pump.cpp','pump.cpp'),('pump.rs','main.rs')]:shutil.copyfile(HERE/'fixtures'/old,source/new)
        (cls.out/'Cargo.toml').write_text('[package]\nname="retirement-pump-composition"\nversion="0.0.0"\nedition="2024"\n[workspace]\n[features]\ndefault=["test-browser-shell"]\ntest-browser-shell=[]\n[dependencies]\naluminos-browser-runtime={path='+json.dumps(str(ROOT/'personality/browser-runtime'))+'}\n')
        compiler=Path(shutil.which('c++')).resolve();tool=Path('/home/crab/Projects/AluminOS-mind/target/rust-nightly-2026-10-26/bin')
        cls.env=dict(os.environ,CARGO_HOME='/home/crab/Projects/AluminOS-mind/target/cargo-home',CARGO_BUILD_JOBS='2',CARGO_NET_OFFLINE='true',RUSTC=str(tool/'rustc'),RUSTDOC=str(tool/'rustdoc'))
        for key in ('RUSTFLAGS','CARGO_ENCODED_RUSTFLAGS','LD_PRELOAD','LD_AUDIT'):cls.env.pop(key,None)
        paths=[entry,embedding,shell,guest,ROOT/'personality/browser-runtime/src/lib.rs',ROOT/'personality/browser-runtime/src/exports.rs',ROOT/'services/executor/src/lib.rs',ROOT/'services/executor/src/queue.rs',ROOT/'personality/libc/browser-entry/entry.h',ROOT/'personality/libc/browser/include/aluminos/interaction-v1.h',compiler,tool/'cargo',tool/'rustc',HERE/'fixtures/pump.cpp',HERE/'fixtures/pump.rs',Path(__file__)]
        (cls.out/'inputs.json').write_text(json.dumps({str(p):sha(p)for p in paths},sort_keys=True,indent=2)+'\n')
        obj=cls.out/'pump.o'
        commands=[[str(compiler),'-std=c++23','-O0','-fno-exceptions','-fno-rtti','-I'+str(ROOT/'personality/libc/browser-entry'),'-I'+str(ROOT/'personality/libc/browser/include'),'-c',str(source/'pump.cpp'),'-o',str(obj)], [str(tool/'cargo'),'rustc','--offline','--manifest-path',str(cls.out/'Cargo.toml'),'--target-dir',str(cls.out/'build'),'--','-C','link-arg='+str(obj)]]
        (cls.out/'commands.json').write_text(json.dumps(commands,indent=2)+'\n')
        for i,argv in enumerate(commands):
            with(cls.out/f'build-{i}.log').open('xb')as log:subprocess.run(argv,env=cls.env,stdout=log,stderr=subprocess.STDOUT,check=True,timeout=90)
        cls.binary=cls.out/'build/debug/retirement-pump-composition'
        assert {str(p):sha(p)for p in paths}==json.loads((cls.out/'inputs.json').read_text())

    def case(self,name,expected):
        with(self.out/(name+'.log')).open('xb')as log:result=subprocess.run([str(self.binary),name],env=self.env,stdout=log,stderr=subprocess.STDOUT,timeout=5)
        self.assertEqual(result.returncode,expected,(name,self.out))

    def test_idle_host_poll_and_wake_do_not_reach_later_retirement_boundary(self):self.case('idle',44)
    def test_runnable_work_returns_to_due_outer_tick(self):self.case('runnable',0)
    def test_delayed_work_returns_to_due_outer_tick(self):self.case('timer',0)

if __name__=='__main__':unittest.main()
