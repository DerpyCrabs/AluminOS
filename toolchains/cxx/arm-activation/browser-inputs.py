#!/usr/bin/env python3
"""Freeze exactly 76 genuine ARM archives, the ARM allocator bridge and resources."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
SOURCE = Path('/home/crab/Projects/AluminOS-cxx-arm-activation')
ARCHIVES = SOURCE / 'inputs-14'
BRIDGE = ARCHIVES / 'allocator-bridge.o'
RESOURCES = SOURCE / 'resources.tar'


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def inputs(archive_root=ARCHIVES, bridge=BRIDGE, resources=RESOURCES):
    lock_path = HERE / 'activation.lock.json'
    lock = json.loads(lock_path.read_text())
    if (lock['schema'], lock['architecture'], lock['archive_count'], lock['link_count']) != (1, 'aarch64', 76, 77):
        raise ValueError('unexpected ARM activation schema/count')
    provenance = {str(lock_path.relative_to(ROOT)): digest(lock_path)}
    for relative, expected in lock['sources'].items():
        path = ROOT / relative
        if digest(path) != expected:
            raise ValueError(f'ARM activation source/manifest changed: {relative}')
        provenance[relative] = expected
    archives = json.loads((HERE / 'archives.lock.json').read_text())
    original = json.loads((ROOT / 'toolchains/cxx/arm-browser/derivative14/evidence/inputs-manifest.json').read_text())
    identity = lambda records: [(r['name'], r['sha256']) for r in records]
    if len(archives) != 76 or identity(archives) != identity(original):
        raise ValueError('ARM archive order/identity differs from genuine derivative')
    records = [dict(r, kind='archive', recorded_source=r['source'], source=str(archive_root / r['name'])) for r in archives]
    for kind, record, source in [('object', lock['bridge'], bridge), ('resources', lock['resources'], resources)]:
        records.append(dict(record, kind=kind, source=str(source), recorded_source=str(source)))
    return records, provenance


def freeze(output, archive_root=ARCHIVES, bridge=BRIDGE, resources=RESOURCES):
    output = Path(output)
    records, provenance = inputs(Path(archive_root), Path(bridge), Path(resources))
    if output.is_symlink() or (output.exists() and (not output.is_dir() or any(output.iterdir()))):
        raise ValueError('output must be new or empty')
    names = set()
    for record in records:
        name = record['name']
        if not name or Path(name).name != name or name in {'.', '..'} or name in names:
            raise ValueError('unsafe or duplicate input basename')
        names.add(name)
        source = Path(record['source'])
        if not source.is_file() or digest(source) != record['sha256']:
            raise ValueError(f'input SHA256 mismatch or missing file: {source}')
        if 'bytes' in record and source.stat().st_size != record['bytes']:
            raise ValueError(f'input size mismatch: {source}')
    output.mkdir(parents=True, exist_ok=True)
    manifest = []
    for record in records:
        destination = output / record['name']
        with Path(record['source']).open('rb') as source, destination.open('xb') as target:
            shutil.copyfileobj(source, target)
        if digest(destination) != record['sha256']:
            raise ValueError(f'copied input changed: {destination}')
        destination.chmod(0o444)
        manifest.append(dict(record, bytes=destination.stat().st_size))
    link_names = [r['name'] for r in records if r['kind'] != 'resources']
    if len(link_names) != 77 or len(set(link_names)) != 77:
        raise ValueError('wrong link input count')
    (output / 'link-inputs.txt').write_text(''.join(name + '\n' for name in link_names))
    (output / 'inputs-manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
    (output / 'provenance.json').write_text(json.dumps(dict(schema=1, architecture='aarch64', archive_count=76, link_count=77, evidence_sha256=provenance), indent=2) + '\n')
    for path in output.iterdir():
        path.chmod(0o444)
    output.chmod(0o555)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    parser.add_argument('--archive-root', type=Path, default=ARCHIVES)
    parser.add_argument('--bridge-object', type=Path, default=BRIDGE)
    parser.add_argument('--resources-archive', type=Path, default=RESOURCES)
    args = parser.parse_args()
    freeze(args.output, args.archive_root, args.bridge_object, args.resources_archive)
