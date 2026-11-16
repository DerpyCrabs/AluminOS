#!/usr/bin/env python3
"""Build the pinned Derp compatibility overlays in a dedicated copied checkout."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
from overlay import apply, digest, HELPERS

parser = argparse.ArgumentParser()
parser.add_argument('reference', type=Path)
parser.add_argument('--bun', type=Path, required=True)
args = parser.parse_args()
reference = args.reference.resolve()
bun = args.bun.resolve()
here = Path(__file__).resolve().parent
root = here.parents[1]
if not reference.is_relative_to(root / 'artifacts'):
    raise SystemExit('use a dedicated checkout-root artifacts copy, never the original reference')
manifest = apply(reference)
assets = reference / 'dist/client'
if assets.exists():
    archive = reference.parent / ('frontend-before-' + manifest['upstream'][:12])
    if not archive.exists():
        shutil.copytree(assets, archive)
env = dict(os.environ, DERP_TEST_REFERENCE=str(reference))
for case in ('native-open', 'native-paste', 'native-shortcuts', 'native-admin-feed',
             'native-admin-stream', 'native-admin-client', 'primary-feed-probe'):
    subprocess.run([str(bun), 'test', '--tsconfig-override', str(reference / 'tsconfig.json'),
                    str(here / f'tests/{case}.test.ts')], cwd=here, env=env, check=True)
# Upstream owns worker fallback and explorer focus regressions now.
subprocess.run([str(bun), 'test', 'tests/unit/sse-worker.test.ts',
                'tests/unit/explorer-downstream.test.ts'], cwd=reference, env=env, check=True)
subprocess.run([str(bun), 'run', 'build:client'], cwd=reference,
               env=dict(env, PATH=str(bun.parent) + ':' + os.environ['PATH']), check=True)
provenance = {
    'upstream': manifest['upstream'],
    'sources': {name: digest(reference / name) for name in manifest['files']},
    'helpers': {name: digest(reference / destination) for name, destination in HELPERS.items()},
    'bun': digest(bun),
    'assets': {str(p.relative_to(reference)): digest(p) for p in assets.rglob('*') if p.is_file()},
}
(reference.parent / 'frontend-compatibility-provenance.json').write_text(json.dumps(provenance, indent=2) + '\n')
