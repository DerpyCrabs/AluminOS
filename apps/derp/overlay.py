"""Apply exact, ordered compatibility overlays to an isolated source copy."""
import hashlib
import json
from pathlib import Path
import shutil
import subprocess

HERE = Path(__file__).resolve().parent
HELPERS = {
    'native-open': 'src/desktop/aluminos-native-open.ts',
    'native-shortcuts': 'src/desktop/aluminos-native-shortcuts.ts',
    'native-paste': 'src/desktop/aluminos-native-paste.ts',
    'native-admin-feed': 'src/lib/api/aluminos-native-feed.ts',
    'native-admin-stream': 'src/lib/api/aluminos-native-stream.ts',
}


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def apply(reference, here=HERE):
    reference = reference.resolve()
    manifest = json.loads((here / 'overlays/manifest.json').read_text())
    paths = manifest['files'] + list(manifest['unchanged']) + list(HELPERS.values())
    for name in paths:
        path = reference / name
        if path.is_symlink() or not path.resolve().is_relative_to(reference):
            raise ValueError(f'copied input escapes source: {name}')
    actual = {name: digest(reference / name) for name in manifest['files']}
    stage = next((i for i, expected in enumerate(manifest['stages']) if actual == expected), None)
    if stage is None:
        raise ValueError('source differs from every pinned overlay stage; use a fresh pinned copy')
    for name, expected in manifest['unchanged'].items():
        if digest(reference / name) != expected:
            raise ValueError(f'upstream source differs: {name}')
    for name, destination in HELPERS.items():
        source = here / f'frontend/{name}.ts'
        if digest(source) != manifest['helpers'][name]:
            raise ValueError(f'helper differs from manifest: {name}')
        target = reference / destination
        if target.exists() and target.read_bytes() != source.read_bytes():
            raise ValueError(f'unexpected existing helper: {destination}')
    for name in manifest['patches']:
        if digest(here / 'overlays' / name) != manifest['patchHashes'][name]:
            raise ValueError(f'patch differs from manifest: {name}')
    for i in range(stage, len(manifest['patches'])):
        patch = here / 'overlays' / manifest['patches'][i]
        subprocess.run(['patch', '--dry-run', '--batch', '--fuzz=0', '-p1', '-i', str(patch)], cwd=reference, check=True)
        subprocess.run(['patch', '--batch', '--fuzz=0', '-p1', '-i', str(patch)], cwd=reference, check=True)
        actual = {name: digest(reference / name) for name in manifest['files']}
        if actual != manifest['stages'][i + 1]:
            raise ValueError(f'overlay postimage mismatch: {patch.name}')
    for name, destination in HELPERS.items():
        shutil.copyfile(here / f'frontend/{name}.ts', reference / destination)
    return manifest
