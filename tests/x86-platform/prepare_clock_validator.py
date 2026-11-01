"""Explicit mind-only host-tool preparation; never builds an image or starts QEMU."""
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess

ROOT=Path(__file__).resolve().parents[2]
def load(name,path):
    spec=importlib.util.spec_from_file_location(name,path);m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m);return m
mode=load('clock_prepare_mind',ROOT/'tests/x86-platform/kvm_modes.py');observer=load('clock_prepare_observer',ROOT/'tests/x86-platform/clock_observer.py')
def main():
    mode.x86.require_mind_lane()
    out=ROOT/'target/kvm-clock-validator';out.mkdir(parents=True,exist_ok=False)
    sources=observer.tool_sources();toolchain=Path('/home/crab/Projects/AluminOS-mind/target/rust-nightly-2026-10-26/bin')
    env=dict(os.environ,CARGO_HOME='/home/crab/Projects/AluminOS-mind/target/cargo-home',CARGO_BUILD_JOBS='2',RUSTC=str(toolchain/'rustc'))
    for key in ('LD_PRELOAD','LD_AUDIT','LD_LIBRARY_PATH','RUSTFLAGS','CARGO_ENCODED_RUSTFLAGS','RUSTC_WRAPPER','RUSTC_WORKSPACE_WRAPPER','CARGO_BUILD_TARGET'):env.pop(key,None)
    command=[str(toolchain/'cargo'),'build','--locked','-p','xtask','--target-dir',str(out/'build')]
    (out/'command.json').write_text(json.dumps(command,indent=2)+'\n')
    with(out/'build.log').open('wb')as log:subprocess.run(command,cwd=ROOT,env=env,stdout=log,stderr=subprocess.STDOUT,check=True)
    if sources!=observer.tool_sources():raise ValueError('validator sources changed during build')
    shutil.copyfile(out/'build/debug/xtask',out/'xtask');(out/'xtask').chmod(0o555)
    data=(out/'xtask').read_bytes();
    if data[:6]!=b'\x7fELF\x02\x01' or data[18:20]!=b'\x3e\x00':raise ValueError('native x86 validator required')
    manifest=dict(sources=sources,binary_sha256=observer.sha(out/'xtask'),compiler_sha256=observer.sha(toolchain/'rustc'),cargo_sha256=observer.sha(toolchain/'cargo'),command=command)
    (out/'manifest.json').write_text(json.dumps(manifest,indent=2)+'\n');(out/'manifest.json').chmod(0o444)
    print(json.dumps(dict(binary=str(out/'xtask'),sha256=manifest['binary_sha256']),indent=2))
if __name__=='__main__':main()
