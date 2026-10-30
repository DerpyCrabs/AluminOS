#!/usr/bin/env python3
"""Freeze the real quit-aware x86 Ladybird closure and owned resource archive."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil

ROOT = Path(__file__).resolve().parents[2]
ENTRY = Path('/home/crab/Projects/AluminOS-cxx-entry')
BRIDGE = Path('/home/crab/Projects/AluminOS-libc-runtime-0058/evidence/allocator-bridge.o')


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def inputs(entry_root, bridge):
    directory = ROOT / 'personality/libc/browser-entry'
    integration = directory / 'quit-integration.lock.json'
    provenance = {str(integration.relative_to(ROOT)): digest(integration)}
    for record in json.loads(integration.read_text()):
        path = ROOT / record['path']
        if digest(path) != record['sha256']:
            raise ValueError(f'quit layer changed: {path}')
        provenance[record['path']] = record['sha256']
    archives = directory / 'archives-quit.lock.json'
    command = directory / 'evidence/quit/strict.command.json'
    extra = ROOT / 'toolchains/cxx/browser-inputs.lock.json'
    bridge_pin = ROOT / 'personality/libc/runtime/evidence/bridge-object.sha256'
    pins = {r['path']: r['sha256'] for r in json.loads(archives.read_text())}
    additional = json.loads(extra.read_text())
    entry = additional['entry']
    pins[entry['path']] = entry['sha256']
    argv = json.loads(command.read_text())
    group = argv[argv.index('--start-group') + 1:argv.index('--end-group')]
    if group[0] != str(ENTRY / entry['path']):
        raise ValueError('unexpected browser entry archive')
    relative = [str(Path(path).relative_to(ENTRY)) for path in group]
    if len(set(relative)) != len(relative) or set(relative) != set(pins):
        raise ValueError('recorded link group differs from archive pins')
    records = [dict(name=Path(path).name, kind='archive', source=str(entry_root / path),
                    recorded_source=str(ENTRY / path), sha256=pins[path]) for path in relative]
    layer = ROOT / 'toolchains/cxx/browser-interaction/render.lock.json'
    derivative = json.loads(layer.read_text())
    selection = ROOT / 'toolchains/cxx/browser-interaction/x86-sources.lock.json'
    provenance.update(verify_sources(ROOT, derivative['sources'], json.loads(selection.read_text())))
    provenance[str(selection.relative_to(ROOT))] = digest(selection)
    records = apply_derivative(records, entry_root, derivative['replacements'])
    provenance[str(layer.relative_to(ROOT))] = digest(layer)
    compatibility = ROOT / 'toolchains/cxx/browser-compatibility/x86-entry.lock.json'
    records, sources = apply_compatibility(records, entry_root, json.loads(compatibility.read_text()), ROOT)
    provenance.update(sources)
    provenance[str(compatibility.relative_to(ROOT))] = digest(compatibility)
    sha, name = bridge_pin.read_text().split()
    if name != BRIDGE.name:
        raise ValueError('unexpected allocator bridge')
    records.append(dict(name=name, kind='object', source=str(bridge), recorded_source=str(BRIDGE), sha256=sha))
    resource = additional['resources']
    records.append(dict(name='resources.tar', kind='resources', source=str(entry_root / resource['path']),
                        recorded_source=str(ENTRY / resource['path']), sha256=resource['sha256']))
    for path in (archives, command, extra, bridge_pin):
        provenance[str(path.relative_to(ROOT))] = digest(path)
    return records, provenance


def verify_sources(root, sources, snapshots):
    """Select explicitly pinned historical source; never silently bless current drift.

    Archive hashes and their original source hashes remain unchanged. Provenance
    names the actual selected file, not a newer shared file with different bytes.
    """
    if set(snapshots) - set(sources):
        raise ValueError('snapshot has no matching frozen source')
    provenance = {}
    for relative, expected in sources.items():
        selected = relative
        if relative in snapshots:
            record = snapshots[relative]
            selected = record['path']
            if record['sha256'] != expected:
                raise ValueError('snapshot changes frozen source identity')
        path = Path(selected)
        if path.is_absolute() or '..' in path.parts or path == Path('.'):
            raise ValueError('source must remain inside frozen root')
        path = root / path
        if path.is_symlink() or not path.is_file() or digest(path) != expected:
            raise ValueError(f'browser interaction/render source changed: {selected}')
        provenance[selected] = expected
    return provenance


def apply_derivative(records, entry_root, replacements):
    expected = {'libaluminos-browser-entry.a', 'liblagom-web.a', 'liblagom-webview.a'}
    if len(replacements) != 3 or {r['name'] for r in replacements} != expected:
        raise ValueError('incomplete browser interaction/render derivative')
    result = [dict(r) for r in records]
    for replacement in replacements:
        relative = Path(replacement['path'])
        if relative.is_absolute() or '..' in relative.parts:
            raise ValueError('derivative must remain in the recorded entry root')
        matches = [r for r in result if r['name'] == replacement['name']]
        if len(matches) != 1 or matches[0]['sha256'] != replacement['base_sha256']:
            raise ValueError('derivative base identity mismatch')
        record = matches[0]
        record.update(base_source=record['recorded_source'], base_sha256=record['sha256'],
                      source=str(entry_root / relative), recorded_source=str(ENTRY / relative),
                      sha256=replacement['sha256'])
    return result


def apply_compatibility(records, entry_root, layer, root):
    path = Path(layer['path'])
    if path.is_absolute() or '..' in path.parts:
        raise ValueError('compatibility archive must remain in the entry root')
    sources = verify_sources(root, layer['sources'], {})
    result = [dict(r) for r in records]
    matches = [r for r in result if r['name'] == 'libaluminos-browser-entry.a']
    if len(matches) != 1 or matches[0]['sha256'] != layer['base_sha256']:
        raise ValueError('compatibility entry base identity mismatch')
    record = matches[0]
    record.update(compatibility_base_source=record['recorded_source'], compatibility_base_sha256=record['sha256'],
                  source=str(entry_root / path), recorded_source=str(ENTRY / path), sha256=layer['sha256'])
    return result, sources


def freeze_files(output, records, provenance):
    if output.is_symlink() or (output.exists() and (not output.is_dir() or any(output.iterdir()))):
        raise ValueError('output must be new or empty')
    names = set()
    # Validate the whole set before copying. Copy hashes also catch input changes.
    for record in records:
        name = record['name']
        if not name or Path(name).name != name or name in {'.', '..'} or name in names:
            raise ValueError('unsafe or duplicate input basename')
        names.add(name)
        source = Path(record['source'])
        if not source.is_file() or digest(source) != record['sha256']:
            raise ValueError(f'input SHA256 mismatch or missing file: {source}')
    output.mkdir(parents=True, exist_ok=True)
    manifest = []
    for record in records:
        destination = output / record['name']
        with Path(record['source']).open('rb') as source, destination.open('xb') as target:
            shutil.copyfileobj(source, target)
        if digest(destination) != record['sha256']:
            raise ValueError(f'copied input changed: {destination}')
        manifest.append(dict(record, bytes=destination.stat().st_size))
        destination.chmod(0o444)
    (output / 'link-inputs.txt').write_text(''.join(r['name'] + '\n' for r in records if r['kind'] != 'resources'))
    (output / 'inputs-manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
    (output / 'provenance.json').write_text(json.dumps(dict(schema=1, architecture='x86_64',
                                                         evidence_sha256=provenance), indent=2) + '\n')
    for path in output.iterdir():
        path.chmod(0o444)
    output.chmod(0o555)


def freeze(output, entry_root=ENTRY, bridge=BRIDGE):
    records, provenance = inputs(entry_root, bridge)
    freeze_files(output, records, provenance)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    parser.add_argument('--entry-root', type=Path, default=ENTRY)
    parser.add_argument('--bridge-object', type=Path, default=BRIDGE)
    args = parser.parse_args()
    freeze(args.output, args.entry_root, args.bridge_object)
