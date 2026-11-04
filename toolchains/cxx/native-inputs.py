#!/usr/bin/env python3
"""Freeze recorded native x86 archives plus the verified frg allocator derivative."""
import argparse
import hashlib
import json
from pathlib import Path

import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[0]))
import input_cache
import shutil

ROOT = Path(__file__).resolve().parents[2]
ENTRY = Path('/home/crab/Projects/AluminOS-cxx-entry')
BRIDGE = Path('/home/crab/Projects/AluminOS-libc-runtime-0058/evidence/allocator-bridge.o')
EVIDENCE = ROOT / 'personality/libc/native-entry/evidence'


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def inputs(entry_root, bridge):
    command = EVIDENCE / 'sections-x86_64/04/after.command.json'
    original = EVIDENCE / 'x86_64/hashes.json'
    replacements = EVIDENCE / 'sections-x86_64/04/artifacts.sha256'
    bridge_pin = ROOT / 'personality/libc/runtime/evidence/bridge-object.sha256'
    argv = json.loads(command.read_text())['argv']
    archives = argv[argv.index('--start-group') + 1:argv.index('--end-group')]
    if len(archives) != 12 or len({Path(p).name for p in archives}) != 12:
        raise ValueError('expected exactly twelve distinct recorded archives')
    pins = {r['path']: r['sha256'] for r in json.loads(original.read_text())}
    replacements_by_name = dict((line.split()[1], line.split()[0]) for line in replacements.read_text().splitlines())
    records = []
    for recorded in archives:
        relative = Path(recorded).relative_to(ENTRY)
        name = relative.name
        if relative.parent == Path('build/x86_64-native-entry-sections-04'):
            if name not in {'libc.a', 'liblagom-ak.a', 'libicuuc.a'}:
                raise ValueError('unexpected replacement archive')
            pin = replacements_by_name[name]
        else:
            pin = pins[recorded]
        records.append(dict(name=name, source=str(entry_root / relative), recorded_source=recorded, sha256=pin))
    pin, name = bridge_pin.read_text().split()
    if name != BRIDGE.name:
        raise ValueError('unexpected bridge pin')
    records.append(dict(name=name, source=str(bridge), recorded_source=str(BRIDGE), sha256=pin))
    provenance = {str(p.relative_to(ROOT)): digest(p) for p in (command, original, replacements, bridge_pin)}
    return records, provenance


def freeze(output, entry_root=ENTRY, bridge=BRIDGE):
    records, provenance = inputs(entry_root, bridge)
    from frg_reactivation import apply
    records, proof = apply(records, entry_root)
    provenance['frg_reactivation'] = digest(proof)
    input_cache.prepare(output)
    # Switching back from a current-engine probe restores the historical schema.
    (output / "current-engine-count.txt").unlink(missing_ok=True)
    for record in records:
        source = Path(record['source'])
        if not source.is_file() or digest(source) != record['sha256']:
            raise ValueError(f'input SHA256 mismatch or missing file: {source}')
        destination = output / record['name']
        input_cache.copy(Path(record['source']), destination, record['sha256'])
        record['bytes'] = destination.stat().st_size
        destination.chmod(0o444)
    input_cache.write(output / 'link-inputs.txt', ''.join(r['name'] + '\n' for r in records))
    input_cache.write(output / 'inputs-manifest.json', json.dumps(records, indent=2) + '\n')
    input_cache.write(output / 'provenance.json', json.dumps({'schema': 1, 'architecture': 'x86_64', 'evidence_sha256': provenance}, indent=2) + '\n')
    for path in output.iterdir():
        path.chmod(0o444)
    output.chmod(0o555)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    parser.add_argument('--entry-root', type=Path, default=ENTRY)
    parser.add_argument('--bridge-object', type=Path, default=BRIDGE)
    args = parser.parse_args()
    freeze(args.output, args.entry_root, args.bridge_object)
