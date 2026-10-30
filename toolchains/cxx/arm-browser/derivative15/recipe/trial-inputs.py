#!/usr/bin/env python3
"""Freeze one explicitly pinned, unaccepted ARM trial bundle; never fall back."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import socket

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[4]
STORE = Path('/home/crab/Projects/AluminOS-cxx-trials')
COMPILER_SHA256 = '4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
REQUIRED_EVIDENCE = {'build-policy.json', 'preparation-manifest.json', 'archive-manifest.json', 'audit-summary.json'}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def safe_name(name):
    require(isinstance(name, str) and name not in ('', '.', '..') and '/' not in name and '\\' not in name and '\x00' not in name, 'unsafe basename')
    return name


def sha(value):
    require(isinstance(value, str) and re.fullmatch('[0-9a-f]{64}', value) is not None, 'invalid SHA256')
    return value


def cpu_policy(descriptor, policy):
    """Legacy bundles are baseline-only; feature bundles declare an exact ISA."""
    schema = descriptor.get('schema')
    require(type(schema) is int and schema in (1, 2), 'unsupported candidate schema')
    isa = policy.get('arm_isa', 'armv8-a')
    require(isa in ('armv8-a', 'armv8-a+lse'), 'unsupported build ISA')
    if schema == 1:
        require(isa == 'armv8-a' and descriptor.get('arm_isa', 'armv8-a') == isa,
                'legacy candidate cannot require additional ISA features')
    else:
        require(descriptor.get('arm_isa') == isa and 'arm_isa' in policy,
                'candidate/build ISA mismatch')
    return isa


def allocated_store(host):
    value = os.environ.get('ALUMINOS_ARM_TRIAL_STORE')
    require(host != 'spark-13c3' or value is not None, 'Spark1 requires explicit trial store')
    store = Path(value) if value is not None else STORE
    require(store.is_absolute() and store.is_dir() and not store.is_symlink()
            and store.resolve() == store, 'trial store must be a real absolute allocated directory')
    return store


def freeze(output, selection):
    require(socket.gethostname().split('.')[0] in ('spark-13c3', 'spark-a862', 'spark-acb5'), 'allocated Spark only')
    match = re.fullmatch(r'([a-zA-Z0-9_-]+)@([0-9a-f]{64})', selection)
    require(match is not None, 'selection must be id@sha256')
    candidate, expected = match.groups()
    store = allocated_store(socket.gethostname().split('.')[0])
    bundle = store / candidate
    require(bundle.is_dir() and not bundle.is_symlink() and bundle.resolve() == bundle, 'candidate bundle must be a real directory')
    # Reject even unused escaping links: bundles are self-contained evidence.
    require(not any(p.is_symlink() for p in bundle.rglob('*')), 'candidate bundle contains a symlink')
    descriptor_path = bundle / 'descriptor.json'
    require(descriptor_path.is_file() and digest(descriptor_path) == expected, 'descriptor SHA256 mismatch')
    descriptor = json.loads(descriptor_path.read_text())
    require(descriptor.get('schema') in (1, 2) and descriptor.get('architecture') == 'aarch64' and descriptor.get('accepted') is False, 'unexpected candidate schema/architecture/acceptance')
    require(descriptor.get('id') == candidate, 'candidate ID mismatch')
    normal = descriptor.get('normal_ram')
    require(type(normal) is int and normal in (0, 1), 'normal_ram must be integer 0 or 1')
    require(descriptor.get('compiler_sha256') == COMPILER_SHA256, 'candidate compiler identity mismatch')
    accepted_dir = ROOT / 'toolchains/cxx/arm-activation'
    accepted_names = [row['name'] for row in json.loads((accepted_dir / 'archives.lock.json').read_text())]
    archives = descriptor.get('archives')
    require(isinstance(archives, list) and len(archives) == 76 and [r.get('name') for r in archives] == accepted_names, 'candidate archive names/order mismatch')
    bridge, resource = descriptor.get('bridge'), descriptor.get('resources')
    require(isinstance(bridge, dict) and bridge.get('name') == 'allocator-bridge.o', 'missing allocator bridge')
    require(isinstance(resource, dict) and resource.get('name') == 'resources.tar', 'missing resources')
    activation = json.loads((accepted_dir / 'activation.lock.json').read_text())
    require(resource.get('sha256') == activation['resources']['sha256'], 'resource differs from accepted resource pin')
    records = [dict(row, kind='archive') for row in archives] + [dict(bridge, kind='object'), dict(resource, kind='resources')]
    evidence = descriptor.get('evidence')
    require(isinstance(evidence, list), 'missing evidence list')
    evidence_names = [safe_name(row.get('name')) for row in evidence]
    require(REQUIRED_EVIDENCE <= set(evidence_names), 'required candidate evidence missing')
    names = [safe_name(row.get('name')) for row in records] + evidence_names + ['descriptor.json']
    require(len(names) == len(set(names)), 'duplicate bundle basename')
    for row in records + evidence:
        name = safe_name(row['name']); path = bundle / name
        require(path.is_file() and not path.is_symlink(), 'missing regular bundle file: ' + name)
        require(digest(path) == sha(row.get('sha256')), 'bundle SHA256 mismatch: ' + name)
        if row in records:
            require(type(row.get('bytes')) is int and row['bytes'] > 0 and path.stat().st_size == row['bytes'], 'bundle size mismatch: ' + name)
    policy = json.loads((bundle / 'build-policy.json').read_text())
    arm_isa = cpu_policy(descriptor, policy)
    require(str(policy.get('normal_ram')) == str(normal), 'build policy mismatch')
    audit = json.loads((bundle / 'audit-summary.json').read_text())
    require(audit.get('failures') == [] and audit.get('accepted') is False, 'candidate audit failed or claims acceptance')
    require(audit.get('complete') is False and isinstance(audit.get('uncovered'), list), 'audit must preserve incomplete coverage obligations')
    archive_manifest = json.loads((bundle / 'archive-manifest.json').read_text())
    require(str(audit.get('normal_ram')) == str(normal), 'audit policy mismatch')
    require(audit['provenance']['policy'] == policy, 'audit build policy identity mismatch')
    require(audit['provenance']['manifest_sha256'] == digest(bundle / 'archive-manifest.json'), 'audit artifact manifest mismatch')
    require(policy['preparation_manifest_sha256'] == digest(bundle / 'preparation-manifest.json'), 'prepared source identity mismatch')
    require(archive_manifest.get('accepted') is False, 'archive manifest claims acceptance')
    manifest_identity = [(row['name'], row['sha256']) for row in archive_manifest['archives']]
    require(manifest_identity == [(row['name'], row['sha256']) for row in archives], 'archive evidence identity mismatch')
    require(archive_manifest.get('allocator_bridge_sha256') == bridge['sha256'], 'bridge evidence identity mismatch')
    output = Path(output)
    require(not output.is_symlink() and not (output.exists() and (not output.is_dir() or any(output.iterdir()))), 'output must be new or empty')
    resolved_output = output.resolve()
    require(not resolved_output.is_relative_to(store), 'output must be outside the trial store')
    output.mkdir(parents=True, exist_ok=True)
    manifest = []
    # Copy only validated bytes with exclusive creation, then hash the copy.
    for row in records:
        name = row['name']; destination = output / name
        with (bundle / name).open('rb') as source, destination.open('xb') as target:
            shutil.copyfileobj(source, target)
        require(digest(destination) == row['sha256'], 'copied payload changed: ' + name)
        manifest.append(dict(name=name, kind=row['kind'], sha256=row['sha256'], bytes=destination.stat().st_size, source=str(bundle / name), recorded_source=str(bundle / name)))
    evidence_output = output / 'candidate-evidence'; evidence_output.mkdir()
    for row in evidence + [dict(name='descriptor.json', sha256=expected)]:
        destination = evidence_output / row['name']
        with (bundle / row['name']).open('rb') as source, destination.open('xb') as target:
            shutil.copyfileobj(source, target)
        require(digest(destination) == row['sha256'], 'copied evidence changed: ' + row['name'])
    link_names = [row['name'] for row in manifest if row['kind'] != 'resources']
    require(len(link_names) == 77 and len(set(link_names)) == 77, 'unexpected link count')
    (output / 'link-inputs.txt').write_text(''.join(name + '\n' for name in link_names))
    (output / 'arm-isa.txt').write_text(arm_isa + '\n')
    (output / 'inputs-manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
    provenance = dict(schema=1, architecture='aarch64', selection='candidate', accepted=False, id=candidate, normal_ram=normal, compiler_sha256=COMPILER_SHA256, descriptor_sha256=expected, archive_count=76, link_count=77, evidence_sha256={row['name']: row['sha256'] for row in evidence}, audit=dict(complete=audit['complete'], uncovered=audit['uncovered']), accepted_resource_sha256=activation['resources']['sha256'])
    provenance['arm_isa'] = arm_isa
    (output / 'provenance.json').write_text(json.dumps(provenance, indent=2) + '\n')
    for path in output.rglob('*'):
        if path.is_file():
            path.chmod(0o444)
    evidence_output.chmod(0o555); output.chmod(0o555)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    parser.add_argument('selection', help='candidate-id@descriptor-sha256')
    args = parser.parse_args()
    freeze(args.output, args.selection)
