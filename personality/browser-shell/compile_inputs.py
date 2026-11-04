"""Authenticated native frontend compile inputs; host and guest ISA are distinct."""
import hashlib
import json
from pathlib import Path
import shlex

COMPILER_SHA256='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
TARGETS={'aarch64':'aarch64-unknown-aluminos','x86_64':'x86_64-unknown-aluminos'}

def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()

def target(flags,expected=None):
    selected=[flag.removeprefix('--target=') for flag in flags if flag.startswith('--target=')]
    if len(selected)!=1 or selected[0] not in TARGETS.values():
        raise ValueError('one supported AluminOS compiler target required')
    arch=next(arch for arch,triple in TARGETS.items() if triple==selected[0])
    if expected is not None and expected!=arch:raise ValueError('compile database target differs from requested guest')
    if arch=='x86_64' and not all(flag in flags for flag in ('-mno-red-zone','-mcmodel=kernel','-march=x86-64')):
        raise ValueError('pinned x86 kernel ABI flags required')
    return arch

def load(commands,expected=None):
    commands=Path(commands)
    entries=[entry for entry in json.loads(commands.read_text()) if entry['file'].endswith('/AluminOSBrowser/NativeView.cpp')]
    if len(entries)!=1:raise ValueError('exactly one NativeView compile command required')
    entry=entries[0]
    flags=shlex.split(entry['command'])
    arch=target(flags,expected)
    return entry,flags,arch

def authenticate(flags):
    compiler=Path(flags[0])
    if not compiler.is_absolute() or sha(compiler)!=COMPILER_SHA256:
        raise ValueError('compiler differs from pinned frontend compiler')
    # Both accepted databases are produced by the ARM-hosted cross compiler.
    # This host library path never follows the guest target/sysroot architecture.
    libraries=compiler.parents[2]/'aarch64-linux-gnu'
    if not libraries.is_dir():raise ValueError('pinned compiler host libraries missing')
    return compiler,libraries

# Public headers used by the pinned x86 interaction/quit derivative, rather than
# obsolete base-SDK declarations. No engine source/object or layout is changed.
X86_HEADERS={
 'personality/libc/browser/NativeView.h':('AluminOSBrowser/NativeView.h','c6affe9560248cbbeffc49eecf35caa6f9acad580cf806b389acb99c5d017836'),
 'personality/libc/browser/include/aluminos/interaction-v1.h':('aluminos/interaction-v1.h','36e0f8b4e91be6bded5aa35e05ae083e30a10dd654d8164de34f5b242232c83c'),
 'personality/libc/browser/include/aluminos/browser-v1.h':('aluminos/browser-v1.h','d47999c9abdb955175820b6e45cd2b5e10806f6d21101757a68178314666e8f9'),
}

def stage_headers(root,output,arch):
    if arch!='x86_64':return None,{}
    import shutil
    include=Path(output)/'headers'
    records={}
    for relative,(name,expected) in X86_HEADERS.items():
        source=Path(root)/relative
        if sha(source)!=expected:raise ValueError('pinned x86 native frontend header changed: '+relative)
        copied=include/name;copied.parent.mkdir(parents=True,exist_ok=True)
        shutil.copyfile(source,copied);records[relative]=expected
    return include,records
