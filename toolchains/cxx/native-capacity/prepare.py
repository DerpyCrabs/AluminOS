#!/usr/bin/env python3
"""Reproduce two first-party adapter objects without editing the authenticated SDK."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
sys.dont_write_bytecode = True

COMPILER = '4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
DATABASE = '618b8a2fed59a45cb8dea27a8329104615532868b4713c422d7e36c5229c60c1'
ENTRY_COMMAND = 'f48332cc9ee7d705859f3f1dbc9b1a2e637d08600c29766aeda324472da4b44f'
LAYOUT = 'c6affe9560248cbbeffc49eecf35caa6f9acad580cf806b389acb99c5d017836'
INTERACTION = '36e0f8b4e91be6bded5aa35e05ae083e30a10dd654d8164de34f5b242232c83c'
ENTRY_HEADER = '65a9c6e2d257f4fe68a0715be10c63924a5964d391ece4e0cdda0f65dfa055c2'
COMPATIBILITY = '009e3879b9b74c54748c58bf8b2c41cedeae225c618d216c0acb6eb3e8525cc8'
SOURCES = {
    'nativeview': ('NativeView.cpp', 'NativeView.cpp.o', '71d8f69f805181ddcc6fdb6ba5ea5e199d87a3f3984b2ad9cb6fbf1a4c41d5d0', '492aff7a0d20c08082f063eeb3fed0fd524b75b0a0f0800264425211b16df75c'),
    'entry': ('entry.cpp', 'entry.o', 'e8a0611af66c08f46a06a1db0cedc33e7dd46160c8104a500250ed2fa8005e64', '0f0cce55514610ca248b972930ae7ff378dc59383f370524f90dc9346da6c142'),
}
TRANSFORMS = {
    'nativeview': [
        ('#include <AK/ScopeGuard.h>', '#include <AK/ScopeGuard.h>\n#include <AK/NumericLimits.h>'),
        ('edits.count <= 8', 'edits.count <= NumericLimits<ptrdiff_t>::max() / sizeof(AluminosInteractionEdit)'),
        ('            if (m_undo.size() == 64) m_undo.remove(0);\n', ''),
        ('        if (destination.size() == 64) destination.remove(0);\n', ''),
    ],
    'entry': [
        ('#include "entry.h"', '#include "entry.h"\n#include <AK/NumericLimits.h>'),
        ('w <= 8192 && h <= 8192', 'w <= NumericLimits<int>::max() && h <= NumericLimits<int>::max()'),
        ('length > 8192', 'length > NumericLimits<ptrdiff_t>::max()'),
        ('    if (queue.size() >= 256)\n        return ALUMINOS_BROWSER_ENTRY_QUEUE_FULL;\n', ''),
        ('    if (count > 64) return ALUMINOS_BROWSER_ENTRY_ARGUMENT;\n', ''),
    ],
}

def sha(path): return hashlib.sha256(Path(path).read_bytes()).hexdigest()
def write(path, value): Path(path).write_text(json.dumps(value, indent=2)+'\n')
def transform(component, text):
    if component == 'entry':
        assert text.count('#include "compatibility.h"') == 1
        assert text.count('    AluminOSBrowser::configure_web_compatibility();') == 1
    for old, new in TRANSFORMS[component]:
        assert text.count(old) == 1, 'literal transform must match exactly once: '+repr(old)
        text = text.replace(old, new)
    return text

def elf(data):
    assert len(data) >= 64 and data[:6] == b'\x7fELF\x02\x01'
    assert data[16:20] == b'\x01\x00\x3e\x00', 'expected little-endian x86_64 ET_REL'

def inputs(sdk, component):
    layout = sdk/'build/x86_64-browser-system-input-02/source/Libraries'
    original = layout/'AluminOSBrowser/NativeView.cpp' if component == 'nativeview' else sdk/'build/x86_64-browser-compatibility-01/source/entry.cpp'
    paths = {'original.cpp': (original, SOURCES[component][2]),
        'NativeView.h': (layout/'AluminOSBrowser/NativeView.h', LAYOUT),
        'interaction-v1.h': (layout/'AluminOSBrowser/include/aluminos/interaction-v1.h', INTERACTION)}
    if component == 'entry':
        paths.update({'entry.h': (original.with_name('entry.h'), ENTRY_HEADER),
            'compatibility.h': (original.with_name('compatibility.h'), COMPATIBILITY)})
    for path, expected in paths.values(): assert not path.is_symlink() and sha(path) == expected
    return paths

def command(sdk, component, source, obj):
    compiler = sdk/'host/usr/lib/llvm-19/bin/clang++'
    assert sha(compiler) == COMPILER
    if component == 'nativeview':
        database = sdk/'build/x86_64-browser/compile_commands.json'
        assert sha(database) == DATABASE
        records = [r for r in json.loads(database.read_text()) if r['file'].endswith('/AluminOSBrowser/NativeView.cpp')]
        assert len(records) == 1
        original = shlex.split(records[0]['command'])
    else:
        database = sdk/'build/x86_64-browser-interaction/compile-entry.command.json'
        assert sha(database) == ENTRY_COMMAND
        original = json.loads(database.read_text())
    return command_from_original(sdk,component,source,obj,original), database

def command_from_original(sdk,component,source,obj,original):
    compiler=sdk/'host/usr/lib/llvm-19/bin/clang++'
    assert original[0] == str(compiler)
    assert original.count('-c') == original.count('-o') == 1
    flags = []; index = 1
    while index < len(original):
        if original[index] in ('-c', '-o'): index += 2
        else: flags.append(original[index]); index += 1
    layout = sdk/'build/x86_64-browser-system-input-02/source/Libraries'
    extra = ['-ffunction-sections', '-fdata-sections'] if component == 'nativeview' else []
    result = [str(compiler), '-I'+str(layout), '-I'+str(layout/'AluminOSBrowser/include'),
        *flags, *extra, '-c', str(source), '-o', str(obj)]
    validate_target(result)
    return result

def validate_target(args):
    assert [a for a in args if a.startswith('--target=')] == ['--target=x86_64-unknown-aluminos']
    assert all(a in args for a in ('-ffreestanding','-mno-red-zone','-mcmodel=kernel','-march=x86-64'))
    assert not any(a.startswith(('-Wl,','-Xlinker','--wrap')) for a in args)

def authenticate(sdk, component, compiled):
    paths = inputs(sdk, component)
    source, obj, _, transformed = SOURCES[component]
    expected = transform(component, paths['original.cpp'][0].read_text())
    assert (compiled/source).read_text() == expected and sha(compiled/source) == transformed
    args, database = command(sdk, component, compiled/source, compiled/obj)
    assert json.loads((compiled/'command.json').read_text()) == args, 'exact authenticated compiler command required'
    for name in ('entry.h','compatibility.h'):
        if name in paths: assert sha(compiled/name) == paths[name][1]
    record = json.loads((compiled/'provenance.json').read_text())
    assert record['compiler'] == COMPILER and record['parent_source'] == SOURCES[component][2]
    assert record['source'] == transformed and record['object'] == sha(compiled/obj)
    elf((compiled/obj).read_bytes())
    return dict(component=component, architecture='x86_64', source=source, member=obj,
        original_source_sha256=SOURCES[component][2], source_sha256=transformed,
        object_sha256=sha(compiled/obj), compiler_sha256=COMPILER,
        command=args, command_sha256=sha(compiled/'command.json'),
        database_sha256=sha(database), original_command_sha256=ENTRY_COMMAND if component=='entry' else None,
        headers={name: expected for name,(_,expected) in paths.items() if name!='original.cpp'})

def prepare(sdk, component, output):
    assert not output.exists() and not output.is_relative_to(sdk)
    paths = inputs(sdk, component); output.mkdir(parents=True)
    name, obj, original, transformed = SOURCES[component]
    (output/name).write_text(transform(component, paths['original.cpp'][0].read_text()))
    assert sha(output/name) == transformed
    for header in ('entry.h','compatibility.h'):
        if header in paths: (output/header).write_bytes(paths[header][0].read_bytes())
    args, database = command(sdk, component, output/name, output/obj)
    write(output/'command.json',args)
    env=dict(os.environ, LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu'))
    for key in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'): env.pop(key,None)
    with (output/'compile.log').open('wb') as log:
        subprocess.run(args,cwd=sdk/'build/x86_64-browser',env=env,stdout=log,stderr=subprocess.STDOUT,check=True)
    write(output/'provenance.json',dict(compiler=COMPILER,parent_source=original,source=transformed,object=sha(output/obj),
        database_sha256=sha(database), recipe_sha256=sha(Path(__file__))))
    authenticate(sdk,component,output)
    print(sha(output/obj))

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('sdk',type=Path);parser.add_argument('component',choices=SOURCES);parser.add_argument('output',type=Path)
    args=parser.parse_args();prepare(args.sdk.resolve(strict=True),args.component,args.output.resolve())
