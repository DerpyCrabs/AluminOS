"""Prepare a header-only constant-initialization change in its native callers.

SDK files stay immutable. Original caller objects must reproduce their exact
archive occurrence before an external include overlay is admitted.
"""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shlex
import subprocess

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('context_prepare', HERE/'prepare.py')
base = importlib.util.module_from_spec(spec)
spec.loader.exec_module(base)
HEADER = 'e399bde50ef47333aa555b2886e72e6aaa2c3d05cb72e8860b663cce322d8792'
PARENT = 'c7526e62d5e19de1920c9a044a937ad596624409afa88214089acf5bbfae4674'
ARCHIVE = '07923eeadc2c2ac07144d760f60fa89a91ea01a16a45a367d742599495b116d4'
SOURCES = {
    'Libraries/LibJS/Bytecode/Interpreter.cpp': '3bee9385b5a703d82979e5dac53318c1517264a949610ba37c2eb87769007c9d',
    'Libraries/LibJS/SourceTextModule.cpp': 'c2754b2076bc72b4092b1bbb324eab2f4f99867e4c038d0ce7bcd4b57387a177',
    'Libraries/LibJS/Runtime/AbstractOperations.cpp': 'c5edb30ad0efa0b193a4f1c9b01e6647689160b282eb2d4fd4dbb28e11de9a01',
    'Libraries/LibJS/Runtime/ExecutionContext.cpp': '7b6c19130a557908d3dd784fb239ed25ae0f5c7eb7153146f2e00928e22f05f2',
}
ZERO_CONSTANT_CALLERS = {
    'Libraries/LibJS/SyntheticModule.cpp': '3d1345c35d035f753b616173159e4784941819611d2ca350d9e444b2ec2a8824',
    'Libraries/LibWeb/HTML/Scripting/ModuleScript.cpp': '6337b8c41b1256a15e9a6582048979b47d981a4eb4c40996c499db015719f789',
    'Libraries/LibWeb/Bindings/MainThreadVM.cpp': '291771bb66feb55f5cea12343eecd31ed0240e1b71df41626041a9037fc3ccdf',
}


def transform(source):
    old = '''    //     We only initialize registers and locals to empty, since constants are copied in right after.'''
    new = '''    //     Constants also need safe values before this context can be published.
    //     Calls and instance initialization may trigger GC before bytecode entry.'''
    loop = 'for (size_t i = 0; i < registers_and_locals_count; ++i)'
    if source.count(old) != 1 or source.count(loop) != 1:
        raise ValueError('exact context constructor required')
    return source.replace(old, new).replace(loop,
        'for (size_t i = 0; i < registers_and_locals_and_constants_count; ++i)')


def members(path):
    """Read GNU ar bodies in occurrence order, including duplicate basenames."""
    data = path.read_bytes()
    if data[:8] != b'!<arch>\n': raise ValueError('GNU archive required')
    offset, names, rows = 8, b'', []
    while offset < len(data):
        header = data[offset:offset+60]
        if len(header) != 60 or header[58:] != b'`\n': raise ValueError('archive header')
        size = int(header[48:58].strip())
        begin, end = offset+60, offset+60+size
        if size < 0 or end > len(data): raise ValueError('archive payload')
        name = header[:16].decode('ascii').strip()
        body = data[begin:end]
        if name == '//': names = body
        elif name not in ('/', '/SYM64/'):
            if name.startswith('/'):
                index = int(name[1:])
                name = names[index:names.index(b'/\n', index)].decode()
            else: name = name.removesuffix('/')
            if Path(name).name != name or name in ('', '.', '..'): raise ValueError('archive member name')
            rows.append(dict(name=name, sha256=hashlib.sha256(body).hexdigest(), body=body))
        offset = end + (size & 1)
    if offset != len(data): raise ValueError('archive extent')
    return rows


def audit_callers(source):
    expected = set(SOURCES) - {'Libraries/LibJS/Runtime/ExecutionContext.cpp'} | set(ZERO_CONSTANT_CALLERS)
    actual = {str(path.relative_to(source)) for path in (source/'Libraries').rglob('*.cpp')
              if 'ALLOCATE_EXECUTION_CONTEXT_ON_NATIVE_STACK' in path.read_text()}
    if actual != expected: raise ValueError('context macro caller inventory changed')
    for relative, expected_sha in ZERO_CONSTANT_CALLERS.items():
        path = source/relative
        if base.sha(path) != expected_sha: raise ValueError('zero-constant caller changed')
        calls = re.findall(r'ALLOCATE_EXECUTION_CONTEXT_ON_NATIVE_STACK\([^;]+;', path.read_text())
        if len(calls) != 1 or not re.fullmatch(r'ALLOCATE_EXECUTION_CONTEXT_ON_NATIVE_STACK\(\w+, 0, 0, 0\);', calls[0]):
            raise ValueError('excluded caller must have no constants')
    return dict(changed_callers=SOURCES, zero_constant_callers=ZERO_CONSTANT_CALLERS,
                allocation_factory='Libraries/LibJS/Runtime/ExecutionContext.cpp')


def prepare(sdk, parent, output):
    if output.exists() or any(output.is_relative_to(p) for p in (sdk, parent)):
        raise ValueError('fresh external output required')
    native = sdk/'native-source/ladybird'
    header = native/'Libraries/LibJS/Runtime/ExecutionContext.h'
    database = sdk/'build/aarch64-browser/compile_commands.json'
    compiler = sdk/'host/usr/lib/llvm-19/bin/clang++'
    archive = parent/'liblagom-js.a'
    for path, expected in [(header, HEADER), (database, base.DATABASE), (compiler, base.COMPILER),
                           (parent/'descriptor.json', PARENT), (archive, ARCHIVE)]:
        if base.sha(path) != expected: raise ValueError('context initialization input changed: '+str(path))
    inventory = audit_callers(native)
    output.mkdir(parents=True)
    overlay = output/'include/LibJS/Runtime/ExecutionContext.h'
    overlay.parent.mkdir(parents=True)
    overlay.write_text(transform(header.read_text()))
    (output/'original.h').write_bytes(header.read_bytes())
    rows = json.loads(database.read_text())
    previous = members(archive)
    env = dict(os.environ, LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu'))
    for key in ('CPATH', 'C_INCLUDE_PATH', 'CPLUS_INCLUDE_PATH', 'LIBRARY_PATH'):
        env.pop(key, None)
    proofs = []
    for relative, expected_sha in SOURCES.items():
        source = native/relative
        if base.sha(source) != expected_sha: raise ValueError('caller source changed')
        matches = [row for row in rows if row['file'] == str(source)]
        if len(matches) != 1: raise ValueError('unique actual caller command required')
        row = matches[0]
        original = shlex.split(row['command'])
        if original[0] != str(compiler) or original.count('-o') != 1 or original.count('-c') != 1:
            raise ValueError('actual compiler/source/output required')
        if '--target=aarch64-unknown-aluminos' not in original or '-mtp=el1' not in original:
            raise ValueError('actual ARM ABI required')
        name = source.name+'.o'
        run = output/source.stem
        run.mkdir()
        command = original.copy()
        command[command.index('-o')+1] = str(run/'base.o')
        base.record(run/'original-command.json', original)
        base.record(run/'base-command.json', command)
        with (run/'base.log').open('wb') as log:
            subprocess.run(command, cwd=row['directory'], env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
        old = base.sha(run/'base.o')
        occurrences = [index for index, member in enumerate(previous) if member['name'] == name and member['sha256'] == old]
        if len(occurrences) != 1: raise ValueError('rebuilt caller must match one exact predecessor occurrence')
        command = original.copy()
        command.insert(1, '-I'+str(output/'include'))
        command[command.index('-o')+1] = str(run/name)
        if any(flag in original for flag in ('-MD', '-MMD', '-MF', '-MT')):
            raise ValueError('unexpected dependency flags in original command')
        command += ['-MD', '-MF', str(run/'headers.d'), '-MT', name]
        base.record(run/'command.json', command)
        with (run/'compile.log').open('wb') as log:
            subprocess.run(command, cwd=row['directory'], env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
        dependencies = shlex.split((run/'headers.d').read_text().replace('\\\n', ' '))[1:]
        if str(overlay) not in dependencies or str(header) in dependencies:
            raise ValueError('only the initialized context header must be included')
        base.record(run/'headers.json', [dict(path=path, sha256=base.sha(Path(path))) for path in dependencies])
        proofs.append(dict(source=relative, source_sha256=expected_sha, member=name, index=occurrences[0],
                           predecessor=old, object=base.sha(run/name), directory=str(run)))
    base.record(output/'provenance.json', dict(header=HEADER, initialized_header=base.sha(overlay),
        parent=PARENT, archive=ARCHIVE, compiler=base.COMPILER, database=base.DATABASE,
        recipe=base.sha(__file__), inventory=inventory, objects=proofs,
        scope='initialize constant slots before context publication; arguments, root decoding and marking unchanged'))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('sdk', 'parent', 'output'): parser.add_argument(name, type=Path)
    args = parser.parse_args()
    prepare(args.sdk.resolve(strict=True), args.parent.resolve(strict=True), args.output.resolve())
