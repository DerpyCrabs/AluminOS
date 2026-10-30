#!/usr/bin/env python3
"""Build only the entry configuration derivative on Spark-2; preserve the engine.

The original entry source and final NativeView layout are authenticated before
compilation. Output is a new external archive directory, never a source tree.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess

ROOT=Path(__file__).resolve().parents[3]
ENTRY=Path('/home/crab/Projects/AluminOS-cxx-entry')

def sha(path): return hashlib.sha256(Path(path).read_bytes()).hexdigest()

def build(out):
    if socket.gethostname().split('.')[0] != 'spark-a862': raise ValueError('Spark-2 build only')
    out.mkdir(parents=True,exist_ok=False)
    baseline=ENTRY/'build/x86_64-browser-system-input-02'
    base_archive=baseline/'libaluminos-browser-interaction-entry.a'
    assert sha(base_archive)=='ba82485e8bdf5350cf54a69ba7c2192e91becd19f331744bdf6845d9e159b136'
    frozen=ROOT/'toolchains/cxx/browser-interaction/fixtures'
    selection=json.loads((frozen.parent/'x86-sources.lock.json').read_text())
    source=out/'source';source.mkdir()
    for name in ['entry.cpp','entry.h']:
        pin=selection[f'personality/libc/browser-entry/{name}']['sha256']
        assert sha(frozen/f'x86-{name}')==pin
        shutil.copyfile(frozen/f'x86-{name}',source/name)
    layout=baseline/'source/Libraries'
    provenance=json.loads((baseline/'provenance.json').read_text())
    for name in ['NativeView.h','NativeView.cpp','Engine.cpp','include/aluminos/interaction-v1.h']:
        relative='source/Libraries/AluminOSBrowser/'+name
        assert sha(baseline/relative)==provenance['source'][relative]
    cpp=(source/'entry.cpp').read_text()
    needle='    view = result.release_value();\n'
    assert cpp.count(needle)==1
    cpp='#include "compatibility.h"\n'+cpp.replace(needle,needle+'    AluminOSBrowser::configure_web_compatibility();\n')
    (source/'entry.cpp').write_text(cpp)
    shutil.copyfile(Path(__file__).with_name('compatibility.h'),source/'compatibility.h')
    original=json.loads((ENTRY/'build/x86_64-browser-interaction/compile-entry.command.json').read_text())
    args=[];i=1
    while i<len(original):
        if original[i] in ['-c','-o']: i+=2
        else: args.append(original[i]);i+=1
    commands=[ [original[0],'-I'+str(layout),'-I'+str(layout/'AluminOSBrowser/include'),
                *args,'-c',str(source/'entry.cpp'),'-o',str(out/'entry.o')],
               [str(ENTRY/'host/usr/lib/llvm-19/bin/llvm-ar'),'rDs',
                str(out/'libaluminos-browser-interaction-entry.a'),str(out/'entry.o')] ]
    shutil.copyfile(base_archive,out/base_archive.name);(out/base_archive.name).chmod(0o644)
    env={**os.environ,'LD_LIBRARY_PATH':str(ENTRY/'host/usr/lib/aarch64-linux-gnu')}
    for index,command in enumerate(commands):
        (out/f'command-{index}.json').write_text(json.dumps(command,indent=2)+'\n')
        with (out/f'command-{index}.log').open('wb') as log:
            subprocess.run(command,cwd=ENTRY/'build/x86_64-browser',env=env,stdout=log,stderr=subprocess.STDOUT,check=True)
    record=dict(base_sha256=sha(base_archive),sha256=sha(out/base_archive.name),
                path=str((out/base_archive.name).relative_to(ENTRY)),
                sources={str(p.relative_to(ROOT)):sha(p) for p in [Path(__file__).resolve(),Path(__file__).with_name('compatibility.h')]},
                compiler_sha256=sha(original[0]), layout_manifest_sha256=sha(baseline/'provenance.json'))
    (out/'provenance.json').write_text(json.dumps(record,indent=2)+'\n')
    print(json.dumps(record,indent=2))

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('output',type=Path)
    build(parser.parse_args().output.resolve())
