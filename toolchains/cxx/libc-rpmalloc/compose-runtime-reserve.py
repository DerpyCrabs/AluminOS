"""Compose only the reviewed reserve libc members into the pinned JS runtime.

No compilation, guest launch, default update or acceptance is performed.
"""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess

HERE=Path(__file__).resolve().parent
def load(name,path):
    spec=importlib.util.spec_from_file_location(name,path)
    module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
isolated=load('reserve_isolation',HERE/'isolated-reserve-commit.py')
runtime=load('reserve_runtime',HERE.parent/'gc-root-diagnostic/package_runtime.py')
context=runtime.context
RUNTIME='cb26a4377a1fe6315e9c70902d36140ffdf5c9586cc6da1e8184a7d66a393411'
RESERVE='a809f323dfa9ec3a79dd6a3ef5804e287674cc5a90fc76a118e6bb4762addc42'
BASELINE=isolated.PARENT_SHA
MEMBERS=isolated.MEMBERS
sha=isolated.digest


def leaves(descriptor):
    return descriptor['archives']+[descriptor['bridge'],descriptor['resources']]


def runtime_delta(before,after,allowed):
    if [r['name'] for r in before]!=[r['name'] for r in after]:
        raise ValueError('runtime inventory/order changed')
    changed={a['name'] for a,b in zip(before,after) if a['sha256']!=b['sha256']}
    if changed!=allowed:raise ValueError('unexpected runtime delta')


def reserve_delta(before,after,proof):
    if [r['name'] for r in before]!=[r['name'] for r in after]:
        raise ValueError('libc member inventory/order changed')
    if proof['parent_descriptor_sha256']!=BASELINE or set(proof['changed_members'])!=MEMBERS:
        raise ValueError('reviewed reserve proof required')
    replacements={}
    for name in MEMBERS:
        indices=[i for i,r in enumerate(before) if r['name']==name]
        if len(indices)!=1:raise ValueError('unique allocator member occurrence required')
        i=indices[0]
        if before[i]['sha256']!=proof['parent_member_sha256'].get(name) or after[i]['sha256']!=proof['new_member_sha256'].get(name):
            raise ValueError('reserve member proof mismatch')
        replacements[i]=(before[i]['sha256'],after[i]['body'])
    context.validate_delta(before,after,replacements)
    return replacements


def compose(parent,donor,baseline,sdk,output,identity):
    if not re.fullmatch(r'[A-Za-z0-9_-]+',identity):raise ValueError('simple candidate identity required')
    isolated.admit(platform.node(),platform.machine(),HERE.parents[2],output)
    if any(output.is_relative_to(p) for p in (parent,donor,baseline,sdk)):
        raise ValueError('separate owned output required')
    descriptor,rows=runtime.authenticated(parent,RUNTIME)
    donated,_=runtime.authenticated(donor,RESERVE)
    original,_=runtime.authenticated(baseline,BASELINE)
    if sha(parent/'libc.a')!=sha(baseline/'libc.a'):
        raise ValueError('runtime libc must exactly equal reviewed d931 baseline')
    runtime_delta(leaves(original),leaves(donated),{'libc.a'})
    before=context.context.members(parent/'libc.a')
    donor_members=context.context.members(donor/'libc.a')
    proof=json.loads((donor/'reserve-commit-proof.json').read_text())
    if proof['parent_libc_sha256']!=sha(baseline/'libc.a'):
        raise ValueError('reserve baseline libc changed')
    if proof['compiler_sha256']!=isolated.COMPILER_SHA or proof['upstream_archive_sha256']!=isolated.ARCHIVE_SHA:
        raise ValueError('reserve compiler/upstream provenance changed')
    replacements=reserve_delta(before,donor_members,proof)
    ar=sdk/'host/usr/lib/llvm-19/bin/llvm-ar'
    if sha(ar)!=context.AR:raise ValueError('pinned archive tool required')
    output.mkdir(parents=True)
    for row in rows:shutil.copyfile(parent/row['name'],output/row['name'])
    archive=output/'libc.a'
    archive.write_bytes(context.replace_payloads(archive.read_bytes(),replacements))
    command=[str(ar),'sD',str(archive)]
    subprocess.run(command,env=dict(os.environ,LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu')),check=True)
    after=context.context.members(archive)
    context.validate_delta(before,after,replacements)
    for row in leaves(descriptor):
        if row['name']!='libc.a' and sha(output/row['name'])!=row['sha256']:
            raise ValueError('unrelated cb26 runtime input changed')
    def record(name,value):(output/name).write_text(json.dumps(value,indent=2)+'\n')
    for prefix,source in [('runtime',parent),('donor',donor),('baseline',baseline)]:
        shutil.copyfile(source/'descriptor.json',output/('reserve-'+prefix+'-descriptor.json'))
    shutil.copyfile(donor/'reserve-commit-proof.json',output/'reserve-donor-proof.json')
    member_rows=lambda members:[{k:v for k,v in r.items() if k!='body'} for r in members]
    evidence=dict(runtime_parent=RUNTIME,reserve_donor=RESERVE,baseline=BASELINE,
        baseline_libc_sha256=sha(baseline/'libc.a'),runtime_libc_matches_baseline=True,
        changed_runtime_inputs=['libc.a'],changed_members=sorted(MEMBERS),
        replacement_occurrences=sorted(replacements),before=member_rows(before),after=member_rows(after),
        untouched_runtime_inputs=[r for r in leaves(descriptor) if r['name']!='libc.a'],
        symbols_command=command,archive_tool_sha256=sha(ar),recipe_sha256=sha(__file__),
        collector_instrumented=False,default_changed=False,accepted=False,
        qualification='Exact composition only; new matched Memory05 workflow and source review remain required.')
    record('reserve-runtime-composition.json',evidence)
    manifest=json.loads((output/'archive-manifest.json').read_text());manifest['directory']=str(output)
    for row in manifest['archives']:row.update(source=str(output/row['name']),sha256=sha(output/row['name']))
    record('archive-manifest.json',manifest)
    derivative=json.loads((output/'os-derivative.json').read_text())
    derivative.update(parent_descriptor_sha256=RUNTIME,reserve_donor_sha256=RESERVE,
        reserve_commit=True,accepted=False,os_only=False,ladybird_archives_unchanged=False)
    record('os-derivative.json',derivative)
    audit=json.loads((output/'audit-summary.json').read_text());audit.update(complete=False,accepted=False)
    audit['provenance']['manifest_sha256']=sha(output/'archive-manifest.json')
    audit['uncovered'].append(dict(reason=evidence['qualification']));record('audit-summary.json',audit)
    def row(name):return dict(name=name,sha256=sha(output/name),bytes=(output/name).stat().st_size)
    descriptor.update(id=identity,accepted=False,diagnostic_profile=False,os_only=False,packager_sha256=sha(__file__))
    descriptor['archives']=[row(r['name']) for r in descriptor['archives']]
    names=[r['name'] for r in descriptor['evidence']]+[
        'reserve-runtime-descriptor.json','reserve-donor-descriptor.json','reserve-baseline-descriptor.json',
        'reserve-donor-proof.json','reserve-runtime-composition.json']
    if len(names)!=len(set(names)):raise ValueError('duplicate composition evidence')
    descriptor['evidence']=[row(name) for name in names]
    record('descriptor.json',descriptor)
    runtime_delta(leaves(json.loads((parent/'descriptor.json').read_text())),leaves(descriptor),{'libc.a'})
    for path in output.iterdir():path.chmod(0o444)
    output.chmod(0o555)
    return identity+'@'+sha(output/'descriptor.json')


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ['parent','donor','baseline','sdk','output']:parser.add_argument(name,type=Path)
    parser.add_argument('identity');args=parser.parse_args()
    paths=[getattr(args,n).resolve(strict=n!='output') for n in ['parent','donor','baseline','sdk','output']]
    print(compose(*paths,args.identity))
