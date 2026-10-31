#!/usr/bin/env python3
"""Compile actual adapter method bodies; positive and old-policy negative controls.

Run only on a Spark, with a fresh ignored/external output directory. These model
fixtures exercise extracted ownership/queue/history logic, not a live DOM or VM.
"""
import argparse
import json
from pathlib import Path
import subprocess
import sys
sys.dont_write_bytecode=True

ROOT=Path(__file__).resolve().parents[3]

def method(source,signature):
    start=source.index(signature);brace=source.index('{',start);end=brace+1;depth=1
    while depth:
        depth+=(source[end]=='{')-(source[end]=='}');end+=1
    return source[start:end]

def run(component,source,out,include,expected):
    out.mkdir(parents=True,exist_ok=False);text=source.read_text()
    if component=='nativeview':
        (out/'actual-valid.inc').write_text(method(text,'static bool valid('))
        (out/'actual-history.inc').write_text(method(text,'uint32_t history(bool redo)'))
        commit=method(text,'uint32_t edit_document(');start=commit.index('if (before != after)')
        (out/'actual-commit.inc').write_text(method(commit[start:],'if (before != after)'))
        fixture=Path(__file__).with_name('fixtures')/'history.cpp'
    else:
        (out/'actual-entry.inc').write_text('\n'.join(method(text,s) for s in ('bool dimensions(','uint32_t enqueue(','extern "C" uint32_t aluminos_browser_entry_v1_pump(')))
        fixture=Path(__file__).with_name('fixtures')/'entry.cpp'
    command=['c++','-std=c++20','-O0','-Wall','-Wextra','-Werror',*('-I'+str(p) for p in include),'-I'+str(out),str(fixture),'-o',str(out/'test')]
    (out/'command.json').write_text(json.dumps(command,indent=2)+'\n')
    with (out/'compile.log').open('wb') as log:subprocess.run(command,stdout=log,stderr=subprocess.STDOUT,check=True)
    with (out/'run.log').open('wb') as log:result=subprocess.run([str(out/'test')],cwd=out,stdout=log,stderr=subprocess.STDOUT)
    assert (result.returncode==0)==expected, f'{component} expected success={expected}, actual exit={result.returncode}; {out}'

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('sdk',type=Path);parser.add_argument('nativeview',type=Path);parser.add_argument('entry',type=Path);parser.add_argument('output',type=Path)
    args=parser.parse_args();sdk=args.sdk.resolve(strict=True);output=args.output.resolve();assert not output.exists()
    layout=sdk/'build/x86_64-browser-system-input-02/source/Libraries/AluminOSBrowser'
    headers=[layout/'include',sdk/'build/x86_64-browser-compatibility-01/source']
    for component,current,baseline in [('nativeview',args.nativeview/'NativeView.cpp',layout/'NativeView.cpp'),('entry',args.entry/'entry.cpp',sdk/'build/x86_64-browser-compatibility-01/source/entry.cpp')]:
        run(component,current.resolve(strict=True),output/(component+'-new'),headers,True)
        run(component,baseline,output/(component+'-old'),headers,False)
    print('PASS new adapters; old history/entry policies rejected by actual-body controls')

if __name__=='__main__':main()
