# SPDX-License-Identifier: MIT
"""Derive a libc archive with the mlibc large-read and large-write corrections."""
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess

HERE = Path(__file__).resolve().parent
RECORDED = '/home/crab/Projects/AluminOS-cxx-entry'
MEMBER = 'options_ansi_generic_file-io.cpp.o'
SOURCE = 'native-source/mlibc/options/ansi/generic/file-io.cpp'
PATCH = HERE/'mlibc-bulk-read.patch'

def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()

def derive(archive, entry, output, frg_include):
    archive, entry, output = (Path(p).resolve() for p in (archive, entry, output))
    source = entry/SOURCE
    database = entry/'build/x86_64-libc/compile_commands.json'
    rows = [r for r in json.loads(database.read_text()) if r['output'] == 'libc.a.p/'+MEMBER]
    if len(rows) != 1:
        raise ValueError('missing or ambiguous mlibc compile recipe')
    recipe = HERE.parents[2]/'personality/libc/native-entry/evidence/sections-x86_64/04'/('compile-'+MEMBER+'.command.json')
    argv = json.loads(recipe.read_text())['argv']
    frg_include = Path(frg_include).resolve()
    if not argv or Path(argv[argv.index('-c')+1]).name != 'file-io.cpp':
        raise ValueError('unexpected mlibc source recipe')
    argv = [v.replace(RECORDED, str(entry)) for v in argv]
    compiler = entry/'host/usr/lib/llvm-19/bin/clang++'
    ar = compiler.with_name('llvm-ar')
    objcopy = compiler.with_name('llvm-objcopy')
    if Path(argv[0]) != compiler or '--target=x86_64-unknown-aluminos' not in argv or '-mcmodel=kernel' not in argv:
        raise ValueError('unexpected mlibc compiler')
    identity = {str(p):sha(p) for p in (archive, source, database, recipe, compiler, ar, objcopy, PATCH, Path(__file__), HERE/'test_mlibc_bulk_read.py', HERE/'test-mlibc-bulk-read.cpp')}
    identity['frg_include'] = str(frg_include)
    manifest = output/'mlibc-bulk-read.json'
    if manifest.exists():
        previous = json.loads(manifest.read_text())
        if previous['identity'] == identity and sha(output/'libc.a') == previous['archive_sha256'] and all(Path(p).is_file() and sha(p)==h for p,h in previous.get('dependencies',{}).items()):
            return output/'libc.a', manifest
    output.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, LD_LIBRARY_PATH=str(entry/'host/usr/lib/aarch64-linux-gnu'))
    for key in ('CPATH', 'C_INCLUDE_PATH', 'CPLUS_INCLUDE_PATH', 'LIBRARY_PATH'):
        env.pop(key, None)
    cwd = database.parent
    def run(label, command, capture=False):
        command = list(map(str, command))
        (output/(label+'.command.json')).write_text(json.dumps(dict(argv=command, cwd=str(cwd)), indent=2)+'\n')
        result = subprocess.run(command, cwd=cwd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        (output/(label+'.log')).write_bytes(result.stdout)
        if result.returncode:
            raise RuntimeError(label+': '+result.stdout.decode(errors='replace')[-3000:])
        return result.stdout if capture else None
    # patch --fuzz=0 rejects drift in the actual source, without touching it.
    derived = output/'file-io.cpp'
    shutil.copyfile(source, derived)
    run('source-patch', ['patch', '--fuzz=0', derived, PATCH])
    options = ['-I'+str(frg_include)]
    skip = {'-o', '-c', '-MF', '-MT', '-MQ'}
    i = 1
    while i < len(argv):
        if argv[i] in skip: i += 2
        elif argv[i] in ('-MD', '-MMD'): i += 1
        else: options.append(argv[i]); i += 1
    control, candidate = output/'control.o', output/MEMBER
    run('behavior', ['python3', HERE/'test_mlibc_bulk_read.py', '--source', source, '--corrected', derived, '--output', output/'tests', '--compiler', compiler])
    original_argument=argv[argv.index('-c')+1]
    run('control', [compiler, *options, '-MD', '-MF', output/'control.d', '-c', original_argument, '-o', control])
    run('extract', [ar, 'p', archive, MEMBER])
    base = output/'base.o'
    base.write_bytes((output/'extract.log').read_bytes())
    for name, path in (('control',control), ('base',base)):
        run('strip-'+name, [objcopy, '--strip-debug', path, output/(name+'.stripped')])
    if (output/'control.stripped').read_bytes() != (output/'base.stripped').read_bytes():
        raise RuntimeError('unpatched control differs from archive member')
    run('corrected', [compiler, *options, '-MD', '-MF', output/'corrected.d', '-c', derived, '-o', candidate])
    destination = output/'libc.a'
    shutil.copyfile(archive, destination)
    destination.chmod(0o644)
    before = run('members-before', [ar, 't', archive], True).splitlines()
    if MEMBER.encode() not in before: raise ValueError('missing mlibc archive member')
    run('archive', [ar, 'rDs', destination, candidate])
    if run('members-after', [ar, 't', destination], True).splitlines() != before:
        raise RuntimeError('archive topology changed')
    for name in before:
        if name.decode() == MEMBER: continue
        if run('base-'+name.decode(), [ar,'p',archive,name.decode()], True) != run('new-'+name.decode(), [ar,'p',destination,name.decode()], True):
            raise RuntimeError('unselected archive member changed: '+name.decode())
    dependencies={}
    for dep in ('control.d','corrected.d'):
        text=(output/dep).read_text().replace('\\\n',' ')
        for name in shlex.split(text.split(':',1)[1]):
            path=(cwd/name).resolve();dependencies[str(path)]=sha(path)
    manifest.write_text(json.dumps(dict(schema=1, identity=identity, dependencies=dependencies, member=MEMBER,
        base_sha256=sha(archive), member_sha256=sha(candidate), archive_sha256=sha(destination),
        source_sha256=sha(derived), recipe=dict(compiler=str(compiler), options=options, control_source=original_argument, corrected_source=str(derived))), indent=2)+'\n')
    return destination, manifest
