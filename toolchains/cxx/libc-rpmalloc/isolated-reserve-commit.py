#!/usr/bin/env python3
"""Build an opt-in two-member reserve/commit derivative in the Spark1 lane.

The historical Spark2 build/Spark3 package recipes remain unchanged. This recipe
authenticates and copies its parent before compilation and writes only below the
allocated checkout's ignored output. It never promotes a default candidate.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shlex
import shutil
import subprocess

PARENT_SHA = 'd9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c'
COMPILER_SHA = '4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
ARCHIVE_SHA = '085182699f556b8aa303bd99592e21a04e4348b36ff30045bb694cc7ff151410'
MEMBERS = {'rpmalloc-rpmalloc.o', 'rpmalloc-native.o'}


def digest(path):
    with Path(path).open('rb') as source:
        return hashlib.file_digest(source, 'sha256').hexdigest()


def admit(host, architecture, project, output):
    project, output = Path(project).resolve(), Path(output).resolve()
    if host != 'spark-13c3' or architecture != 'aarch64':
        raise ValueError('only the assigned ARM Spark1 runner is admitted')
    if project.parent != Path('/home/crab/Projects') or not re.fullmatch(r'AluminOS-perf-20261031-t3-[a-f0-9]+', project.name):
        raise ValueError('allocated isolated performance checkout required')
    if not any(output.is_relative_to(project/name) for name in ('target', 'artifacts')):
        raise ValueError('owned ignored output required')
    if output.exists():
        raise ValueError('refuse to reuse build output')


def plan(record, sdk, source, output, project, headers=None):
    argv = list(record['argv'])
    old = argv[0].split('/host/', 1)
    if len(old) != 2 or old[1] != 'usr/lib/llvm-19/bin/clang++':
        raise ValueError('unexpected recorded compiler')
    sdk, output, project = map(Path, (sdk, output, project))
    argv = [value.replace(old[0]+'/', str(sdk)+'/') for value in argv]
    recorded_cwd = Path(record['cwd'].replace(old[0]+'/', str(sdk)+'/'))
    # Spark1's authenticated SDK subset need not contain the old build directory.
    # Preserve relative include meaning, but run/write only in this fresh output.
    for index, value in enumerate(argv):
        if value.startswith('-I') and value != '-I' and not Path(value[2:]).is_absolute():
            argv[index] = '-I'+str((recorded_cwd/value[2:]).resolve())
    if argv.count('-DENABLE_DECOMMIT=0') != 1 or '-DENABLE_DECOMMIT=1' in argv:
        raise ValueError('expected authenticated eager parent flags')
    argv[argv.index('-DENABLE_DECOMMIT=0')] = '-DENABLE_DECOMMIT=1'
    member = Path(record['argv'][record['argv'].index('-o')+1]).name
    if member not in MEMBERS:
        raise ValueError('only the two allocator-port members may change')
    argv[argv.index('-c')+1] = str(source)
    argv[argv.index('-o')+1] = str(output/member)
    if '-MF' in argv:
        argv[argv.index('-MF')+1] = str(output/(member+'.d'))
    argv[1:1] = ['-I'+str(project/'personality/libc/include'), '-I'+str(headers or Path(source).parent),
                 '-DALUMINOS_RPMALLOC_RESERVE_COMMIT=1']
    return argv, str(output)


def member_hashes(archive):
    names = subprocess.check_output(['ar', 't', str(archive)], text=True).splitlines()
    if len(names) != len(set(names)):
        raise ValueError('ambiguous duplicate archive members')
    return {name: hashlib.sha256(subprocess.check_output(['ar', 'p', str(archive), name])).hexdigest()
            for name in names}


def verify_member_delta(old, new):
    if old.keys() != new.keys() or {name for name in old if old[name] != new[name]} != MEMBERS:
        raise ValueError('archive delta exceeds the two allocator-port members')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('parent', type=Path)
    parser.add_argument('sdk', type=Path)
    parser.add_argument('archive', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--name', default='osreservecommit-perf01')
    args = parser.parse_args()
    source = Path(__file__).resolve().parent
    project = source.parents[2]
    parent, sdk, archive, output = [path.resolve(strict=name != 'output') for name, path in
                                  [('parent', args.parent), ('sdk', args.sdk), ('archive', args.archive), ('output', args.output)]]
    admit(platform.node(), platform.machine(), project, output)
    if not re.fullmatch(r'[a-zA-Z0-9_-]+', args.name):
        raise ValueError('simple candidate name required')
    if digest(parent/'descriptor.json') != PARENT_SHA or digest(archive) != ARCHIVE_SHA:
        raise ValueError('parent or upstream archive differs from reviewed pins')
    descriptor = json.loads((parent/'descriptor.json').read_text())
    compiler = sdk/'host/usr/lib/llvm-19/bin/clang++'
    if digest(compiler) != COMPILER_SHA:
        raise ValueError('compiler differs from reviewed pin')
    if any(path.is_symlink() for path in parent.rglob('*')):
        raise ValueError('parent must be a self-contained regular bundle')
    for record in descriptor['archives']+[descriptor['bridge'], descriptor['resources']]+descriptor['evidence']:
        if digest(parent/record['name']) != record['sha256']:
            raise ValueError('parent bundle changed: '+record['name'])
    output.mkdir()
    frozen = output/'frozen-parent'
    shutil.copytree(parent, frozen)
    records = json.loads((frozen/'os-derivative.json').read_text())['commands']
    prepared = output/'prepared'
    subprocess.run(['python3', str(source/'prepare.py'), str(archive), str(prepared)], check=True)
    rpmalloc = prepared/'rpmalloc-beef233c176b235587c0145f765e4316e5ca60d1/rpmalloc'
    env = dict(os.environ, LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu'))
    commands = []
    for member, src in [('rpmalloc-rpmalloc.o', rpmalloc/'rpmalloc.c'), ('rpmalloc-native.o', source/'native.c')]:
        matched = [record for record in records if '-c' in record['argv'] and
                   '-o' in record['argv'] and Path(record['argv'][record['argv'].index('-o')+1]).name == member]
        if len(matched) != 1:
            raise ValueError('missing/ambiguous parent compilation for '+member)
        argv, cwd = plan(matched[0], sdk, src, output, project, headers=rpmalloc)
        with (output/(member+'.log')).open('wb') as log:
            result = subprocess.run(argv, cwd=cwd, env=env, stdout=log, stderr=subprocess.STDOUT, timeout=60)
        commands.append(dict(argv=argv, cwd=cwd, exit=result.returncode))
        (output/'commands.json').write_text(json.dumps(commands, indent=2)+'\n')
        result.check_returncode()
        dependencies = (output/(member+'.d')).read_text().replace('\\\n', ' ')
        _, separator, body = dependencies.partition(':')
        if not separator:
            raise ValueError('missing compiler dependency closure')
        paths = [Path(value) if Path(value).is_absolute() else Path(cwd)/value for value in shlex.split(body)]
        commands[-1]['dependency_sha256'] = {str(path.resolve()):digest(path) for path in paths}
    old = member_hashes(frozen/'libc.a')
    if not MEMBERS <= old.keys():
        raise ValueError('parent does not contain both original allocator members')
    for member in sorted(MEMBERS):
        (output/('parent-'+member)).write_bytes(subprocess.check_output(['ar', 'p', str(frozen/'libc.a'), member]))
        nm = compiler.with_name('llvm-nm')
        undefined = lambda path: sorted(line.split()[-1] for line in subprocess.check_output([str(nm), '-u', str(path)], env=env, text=True).splitlines() if line.strip())
        before, after = undefined(output/('parent-'+member)), undefined(output/member)
        added = set(after)-set(before)
        if not added <= {'aluminos_libc_v1_AnonReserve', 'aluminos_libc_v1_AnonCommit', 'aluminos_libc_v1_AnonRelease'}:
            raise ValueError('unexpected new undefined imports: '+str(sorted(added)))
        commands.append(dict(member=member, parent_undefined=before, new_undefined=after))
    candidate = output/'candidates'/args.name
    candidate.parent.mkdir()
    shutil.copytree(frozen, candidate)
    candidate.chmod(0o755)
    for path in candidate.iterdir():
        if path.is_file():
            path.chmod(0o644)
    subprocess.run(['ar', 'rD', str(candidate/'libc.a'), *[str(output/name) for name in sorted(MEMBERS)]], check=True)
    new = member_hashes(candidate/'libc.a')
    verify_member_delta(old, new)
    for record in descriptor['archives']:
        if record['name'] != 'libc.a' and digest(candidate/record['name']) != record['sha256']:
            raise ValueError('unrelated archive changed')
    def write(name, value):
        (candidate/name).write_text(json.dumps(value, indent=2)+'\n')
    for name in ('descriptor.json', 'audit-summary.json', 'os-derivative.json'):
        shutil.copyfile(frozen/name, candidate/('reserve-parent-'+name))
    proof = dict(parent_descriptor_sha256=PARENT_SHA, parent_libc_sha256=digest(frozen/'libc.a'),
                 changed_members=sorted(MEMBERS), parent_member_sha256={name:old[name] for name in MEMBERS},
                 new_member_sha256={name:new[name] for name in MEMBERS}, commands=commands,
                 compiler_sha256=COMPILER_SHA, upstream_archive_sha256=ARCHIVE_SHA,
                 inputs={str(path.relative_to(project)):digest(path) for path in
                         [source/'prepare.py', source/'native.c', Path(__file__).resolve(), project/'personality/libc/include/aluminos/runtime-v1.h']},
                 scope='Opt-in reservation plus on-demand commit; decommit still refuses. No workload acceptance or default promotion.')
    write('reserve-commit-proof.json', proof)
    manifest = json.loads((candidate/'archive-manifest.json').read_text())
    manifest['directory'] = str(candidate)
    for record in manifest['archives']:
        record.update(source=str(candidate/record['name']), sha256=digest(candidate/record['name']))
    write('archive-manifest.json', manifest)
    write('os-derivative.json', dict(parent_descriptor_sha256=PARENT_SHA, os_only=True,
                                   ladybird_archives_unchanged=True, accepted=False, changes=proof, libc_member_hashes=new))
    audit = json.loads((frozen/'audit-summary.json').read_text())
    audit.update(complete=False, accepted=False, parent_audit_sha256=digest(frozen/'audit-summary.json'))
    audit['uncovered'].append(dict(reason=proof['scope']))
    audit['provenance']['manifest_sha256'] = digest(candidate/'archive-manifest.json')
    write('audit-summary.json', audit)
    def record(name):
        return dict(name=name, sha256=digest(candidate/name), bytes=(candidate/name).stat().st_size)
    descriptor.update(id=args.name, accepted=False, os_only=True, diagnostic_profile=False, packager_sha256=digest(Path(__file__)))
    descriptor['archives'] = [record(row['name']) for row in descriptor['archives']]
    evidence = list(dict.fromkeys([row['name'] for row in descriptor['evidence']]+
                                 ['reserve-parent-descriptor.json', 'reserve-parent-audit-summary.json', 'reserve-parent-os-derivative.json', 'reserve-commit-proof.json']))
    descriptor['evidence'] = [record(name) for name in evidence]
    write('descriptor.json', descriptor)
    for path in candidate.iterdir():
        if path.is_file():
            path.chmod(0o444)
    candidate.chmod(0o555)
    print(args.name+'@'+digest(candidate/'descriptor.json'))


if __name__ == '__main__':
    main()
