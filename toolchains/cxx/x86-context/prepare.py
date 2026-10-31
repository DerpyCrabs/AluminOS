"""Authenticate and rebuild x86 constant-slot callers outside the read-only SDK."""
import argparse
import concurrent.futures
import importlib.util
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


presentation = load('context_x86_presentation', HERE.parent/'x86-presentation/package.py')
x86 = presentation.prepare
context = load('context_x86_shared', HERE.parent/'gc-root-diagnostic/context_initialization.py')
occurrences = load('context_x86_occurrences', HERE.parent/'gc-root-diagnostic/package_context.py')
sha, record = x86.sha, x86.record
PARENT = '2e4d7def9ae98fc917ede672a3f130f46fa66d6f25bfbe41859c26237783bab9'
ARCHIVE = '0d506b6c55026a4f6beeb4e129b49031e520ab453bd76932e87adcebe91e6b4d'


def authenticate(sdk, parent):
    presentation.verify(parent, PARENT)
    for path, expected in ((parent/'liblagom-js.a', ARCHIVE),
                           (sdk/'host/usr/lib/llvm-19/bin/clang++', x86.COMPILER),
                           (sdk/'host/usr/lib/llvm-19/bin/llvm-ar', x86.AR),
                           (sdk/'build/x86_64-browser/compile_commands.json', x86.DATABASE),
                           (sdk/'native-source/ladybird/Libraries/LibJS/Runtime/ExecutionContext.h', context.HEADER)):
        if sha(path) != expected:
            raise ValueError('pinned x86 context input changed: '+str(path))


def actual_command(rows, source, compiler):
    matches = [row for row in rows if row['file'] == str(source)]
    if len(matches) != 1:
        raise ValueError('one actual source command required')
    row = matches[0]
    args = shlex.split(row['command'])
    if args[0] != str(compiler) or args.count('-c') != 1 or args.count('-o') != 1 or args[args.index('-c')+1] != str(source):
        raise ValueError('actual compiler/source/output required')
    if not all(flag in args for flag in ('--target=x86_64-unknown-aluminos', '-mno-red-zone', '-mcmodel=kernel')) or any('aarch64' in flag or flag.startswith('-mtp=') for flag in args):
        raise ValueError('actual x86 ABI required')
    if any(flag in args for flag in ('-MD', '-MMD', '-MF', '-MT')):
        raise ValueError('unexpected dependency flags')
    return row, args


def compile_one(relative, sdk, parent, output, rows, before, env):
    source = sdk/'native-source/ladybird'/relative
    if sha(source) != context.SOURCES[relative]:
        raise ValueError('caller source changed')
    row, original = actual_command(rows, source, sdk/'host/usr/lib/llvm-19/bin/clang++')
    run = output/source.stem
    run.mkdir()
    record(run/'original-command.json', original)
    command = original.copy()
    command[command.index('-o')+1] = str(run/'base.o')
    record(run/'base-command.json', command)
    before_deps = x86.dependencies(command, row['directory'], run, env)
    with (run/'base.log').open('wb') as log:
        subprocess.run(command, cwd=row['directory'], env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
    if any(sha(Path(path)) != info['sha256'] for path, info in before_deps.items()):
        raise ValueError('original dependency changed during compilation')
    name = source.name+'.o'
    old = sha(run/'base.o')
    indices = [i for i, member in enumerate(before) if member['name'] == name and member['sha256'] == old]
    if len(indices) != 1:
        raise ValueError('rebuilt caller must equal exactly one predecessor occurrence')
    record(run/'base-dependencies.json', before_deps)
    command = original.copy()
    command.insert(1, '-I'+str(output/'include'))
    command[command.index('-o')+1] = str(run/name)
    record(run/'command.json', command)
    fixed_deps = x86.dependencies(command, row['directory'], run, env)
    overlay = str(output/'include/LibJS/Runtime/ExecutionContext.h')
    header = str((sdk/'native-source/ladybird/Libraries/LibJS/Runtime/ExecutionContext.h').resolve())
    if overlay not in fixed_deps or header in fixed_deps:
        raise ValueError('initialized header overlay must replace original dependency')
    expected = {path: info for path, info in before_deps.items() if path != header}
    actual = {path: info for path, info in fixed_deps.items() if path != overlay}
    if expected != actual:
        raise ValueError('only context header dependency may change')
    with (run/'compile.log').open('wb') as log:
        subprocess.run(command, cwd=row['directory'], env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
    if any(sha(Path(path)) != info['sha256'] for path, info in fixed_deps.items()):
        raise ValueError('fixed dependency changed during compilation')
    if sha(run/name) == old:
        raise ValueError('nonzero-constant caller must change')
    record(run/'dependencies.json', fixed_deps)
    proof = dict(source=relative, source_sha256=sha(source), member=name, index=indices[0], predecessor=old,
                 object=sha(run/name), dependency_count=len(fixed_deps),
                 original_command_sha256=sha(run/'original-command.json'), command_sha256=sha(run/'command.json'),
                 dependencies_sha256=sha(run/'dependencies.json'), base_dependencies_sha256=sha(run/'base-dependencies.json'))
    record(run/'proof.json', proof)
    print(json.dumps(proof), flush=True)
    return proof


def prepare(sdk, parent, output):
    if output.exists() or any(output.is_relative_to(path) for path in (sdk, parent)):
        raise ValueError('fresh external output required')
    authenticate(sdk, parent)
    native = sdk/'native-source/ladybird'
    inventory = context.audit_callers(native)
    rows = json.loads((sdk/'build/x86_64-browser/compile_commands.json').read_text())
    before = context.members(parent/'liblagom-js.a')
    output.mkdir(parents=True)
    header = native/'Libraries/LibJS/Runtime/ExecutionContext.h'
    overlay = output/'include/LibJS/Runtime/ExecutionContext.h'
    overlay.parent.mkdir(parents=True)
    overlay.write_text(context.transform(header.read_text()))
    (output/'original.h').write_bytes(header.read_bytes())
    (output/'executed-prepare.py').write_bytes(Path(__file__).read_bytes())
    env = dict(os.environ, LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu'))
    for key in ('CPATH', 'C_INCLUDE_PATH', 'CPLUS_INCLUDE_PATH', 'LIBRARY_PATH'):
        env.pop(key, None)
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as workers:
        proofs = list(workers.map(lambda relative: compile_one(relative, sdk, parent, output, rows, before, env), context.SOURCES))
    authenticate(sdk, parent)
    record(output/'provenance.json', dict(architecture='x86_64', header=context.HEADER, initialized_header=sha(overlay),
        parent=PARENT, archive=ARCHIVE, compiler=x86.COMPILER, database=x86.DATABASE, llvm_ar=x86.AR,
        recipe=sha(__file__), transform=sha(HERE.parent/'gc-root-diagnostic/context_initialization.py'),
        inventory=inventory, objects=proofs, accepted=False, guest_acceptance=False))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('sdk', 'parent', 'output'):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    prepare(args.sdk.resolve(strict=True), args.parent.resolve(strict=True), args.output.resolve())
