# SPDX-License-Identifier: MIT
"""Freeze the game, native SDL and authenticated current libc runtime.

Game assets are deliberately outside this link closure and never packaged here.
"""
import importlib.util
import json
from pathlib import Path
import shutil

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location('current_freeze', ROOT/'toolchains/cxx/current/freeze.py')
freeze_module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(freeze_module)
sha = freeze_module.sha
RUNTIME = ('libc++.a', 'libc++abi.a', 'libc.a', 'allocator-bridge.o')


def runtime_inputs(manifest, expected):
    manifest = Path(manifest)
    if not manifest.is_absolute() or sha(manifest) != expected:
        raise ValueError('current runtime manifest digest mismatch')
    donor = json.loads(manifest.read_text())
    if donor.get('schema') != 1 or donor.get('kind') != 'aluminos-current-js-x86_64':
        raise ValueError('expected authenticated current runtime donor')
    bulk = donor.get('bulk_read_proof')
    if not isinstance(bulk, dict) or not Path(bulk.get('source', '')).is_absolute() \
            or not Path(bulk['source']).is_file() or sha(Path(bulk['source'])) != bulk.get('sha256'):
        raise ValueError('current runtime donor lacks verified bulk fread')
    proof = json.loads(Path(bulk['source']).read_text())
    if proof.get('schema') != 1 or proof.get('member') != 'options_ansi_generic_file-io.cpp.o' or proof.get('archive_sha256') != bulk.get('archive_sha256'):
        raise ValueError('bulk fread proof mismatch')
    records = []
    for name in RUNTIME:
        selected = [r for r in donor['inputs'] if r['name'] == name]
        if len(selected) != 1:
            raise ValueError('runtime input missing or duplicated: '+name)
        record = selected[0]
        source = Path(record['source'])
        if not source.is_absolute() or not source.is_file() or sha(source) != record['sha256']:
            raise ValueError('runtime input digest mismatch: '+name)
        if name == 'libc.a' and record['sha256'] != bulk['archive_sha256']:
            raise ValueError('bulk fread archive digest mismatch')
        records.append(record)
    return records


def package(manifest, expected, game, sdl, output, provenance):
    manifest, game, sdl, output = map(Path, (manifest, game, sdl, output))
    records = runtime_inputs(manifest, expected)
    for path, name in ((game, 'libAluminOSVkQuake.a'), (sdl, 'libSDL3.a')):
        if not path.is_absolute() or not path.is_file():
            raise ValueError('missing built game/SDL archive: '+str(path))
    records = [dict(name='libAluminOSVkQuake.a',source=str(game),sha256=sha(game)),
               dict(name='libSDL3.a',source=str(sdl),sha256=sha(sdl)), *records]
    output.mkdir(parents=True, exist_ok=False)
    frozen = []
    for record in records:
        destination = output/record['name']
        shutil.copyfile(record['source'], destination)
        if sha(destination) != record['sha256']:
            raise ValueError('input changed during copy: '+record['name'])
        destination.chmod(0o444)
        frozen.append(dict(record, source=str(destination)))
    data = dict(schema=1, kind='aluminos-native-x86_64', entry='vkquake', inputs=frozen,
                donor=dict(manifest=str(manifest), sha256=expected), game=provenance)
    result = output/'manifest.json'
    result.write_text(json.dumps(data, indent=2)+'\n')
    freeze_module.validate(result, sha(result))
    result.chmod(0o444)
    return result
