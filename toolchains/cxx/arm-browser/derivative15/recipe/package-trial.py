#!/usr/bin/env python3
"""Package a fresh, explicitly unaccepted Spark2 build for Spark3 guest trials."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import socket

def sha(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('prepared', type=Path)
    parser.add_argument('audit', type=Path)
    parser.add_argument('resources', type=Path)
    parser.add_argument('id')
    args = parser.parse_args()
    assert socket.gethostname().split('.')[0] == 'spark-a862', 'Spark2 only'
    assert re.fullmatch(r'[a-zA-Z0-9_-]+', args.id)
    root = args.prepared.resolve(strict=True)
    audit = args.audit.resolve(strict=True)
    assert audit.is_relative_to(root/'closure-audit')
    report = json.loads(audit.read_text())
    assert report['failures'] == [] and report['accepted'] is False
    state = root/'closure-build'
    manifest = json.loads((state/'archive-manifest.json').read_text())
    policy = json.loads((state/'build-policy.json').read_text())
    arm_isa = policy.get('arm_isa', 'armv8-a')
    assert arm_isa in ('armv8-a', 'armv8-a+lse'), 'unsupported build ISA'
    assert report['normal_ram'] == policy['normal_ram']
    assert report['provenance']['manifest_sha256'] == sha(state/'archive-manifest.json')
    assert report['provenance']['policy'] == policy
    scripts = root/'recipe-snapshot/toolchains/cxx'
    expected = json.loads((scripts/'arm-browser/derivative15/inventory.json').read_text())['accepted_archives']
    assert [r['name'] for r in manifest['archives']] == [r['name'] for r in expected]
    compiler = root/'work/host/usr/lib/llvm-19/bin/clang++'
    assert sha(compiler) == '4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
    assert sha(args.resources) == '113fa361647b353fddf55648e16510b2cadc6208c7e02634278efe2299edf7ed'
    source = Path(manifest['directory']).resolve(strict=True)
    assert source.is_relative_to(state)
    out = root/'trial-bundle'
    out.mkdir()  # Never overwrite an earlier package or failed attempt.
    def copy(path, name):
        assert Path(name).name == name and name not in ('.', '..')
        target = out/name
        with path.open('rb') as src, target.open('xb') as dst:
            shutil.copyfileobj(src, dst)
        digest = sha(target)
        assert digest == sha(path), str(path)
        return dict(name=name, sha256=digest, bytes=target.stat().st_size)
    records = []
    for row in manifest['archives']:
        record = copy(source/row['name'], row['name'])
        assert record['sha256'] == row['sha256']
        records.append(record)
    bridge = copy(source/'allocator-bridge.o', 'allocator-bridge.o')
    assert bridge['sha256'] == manifest['allocator_bridge_sha256']
    resources = copy(args.resources, 'resources.tar')
    evidence = [copy(path, name) for path, name in (
        (state/'build-policy.json', 'build-policy.json'),
        (root/'preparation-manifest.json', 'preparation-manifest.json'),
        (state/'archive-manifest.json', 'archive-manifest.json'),
        (audit, 'audit-summary.json'),
    )]
    comparison = root/'ladybird-source-comparison.json'
    if arm_isa != 'armv8-a':
        source_comparison = json.loads(comparison.read_text())
        assert source_comparison['unchanged'] is True and source_comparison['files'] > 0
        evidence.append(copy(comparison, comparison.name))
    # Preserve diagnosed corrective commands and failed attempts as well as
    # the original driver recipe. Neither successful collection nor packaging
    # rewrites an earlier failure into a pass.
    attempts = []
    for attempt in sorted(state.glob('*.attempt.*')):
        record = dict(attempt=attempt.name)
        for name in ('command', 'command.json', 'status'):
            path = attempt/name
            if path.is_file():
                record[name] = path.read_text()
        log = attempt/'output.log'
        if log.is_file():
            record['output_sha256'] = sha(log)
        attempts.append(record)
    stages = out/'build-stage-records.json'
    stages.write_text(json.dumps(attempts, indent=2)+'\n')
    evidence.append(dict(name=stages.name, sha256=sha(stages), bytes=stages.stat().st_size))
    descriptor = dict(schema=2 if 'arm_isa' in policy else 1, architecture='aarch64', accepted=False,
        id=args.id, normal_ram=int(policy['normal_ram']), compiler_sha256=sha(compiler),
        archives=records, bridge=bridge, resources=resources, evidence=evidence,
        packager_sha256=sha(Path(__file__)))
    if 'arm_isa' in policy:
        descriptor['arm_isa'] = arm_isa
    (out/'descriptor.json').write_text(json.dumps(descriptor, indent=2)+'\n')
    for path in out.iterdir():
        path.chmod(0o444)
    out.chmod(0o555)
    print(args.id+'@'+sha(out/'descriptor.json'))

if __name__ == '__main__':
    main()
