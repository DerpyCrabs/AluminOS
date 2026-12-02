#!/usr/bin/env python3
"""Freeze an explicitly selected current-engine closure by its manifest digest."""
import hashlib
import json
import shutil
from pathlib import Path
import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import input_cache
sys.path.insert(0, str(Path(__file__).resolve().parents[3]/'scripts'))
from build_stage import stage


def sha(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def validate(manifest, expected):
    if len(expected) != 64 or sha(manifest) != expected:
        raise ValueError('current engine manifest digest mismatch')
    data = json.loads(manifest.read_text())
    if data.get('schema') != 1 or data.get('kind') not in tuple(f'aluminos-{kind}-{arch}' for kind in ('current-js', 'native') for arch in ('x86_64', 'aarch64')):
        raise ValueError('unsupported current engine manifest')
    records = data['inputs']
    if not 2 <= len(records) <= 128:
        raise ValueError('current engine input count')
    names = [r['name'] for r in records]
    entry = data.get('entry', 'probe')
    if data['kind'].startswith('aluminos-native-'):
        application = {'ext4': ['libAluminOSFilesystemProgram.a', 'libsqlite3.a'],
                       'ext4-git': ['libAluminOSFilesystemProgram.a', 'libAluminOSGit.a', 'libz.a'],
                       'vkquake': ['libAluminOSVkQuake.a', 'libSDL3.a']}.get(entry)
        expected_names = [*(application or []), 'libc++.a', 'libc++abi.a', 'libc.a', 'allocator-bridge.o']
        if application is None or 'resources' in data or names != expected_names:
            raise ValueError('invalid native application closure')
    elif entry not in ('browser', 'probe', 'ext4-profile'):
        raise ValueError('unsupported current engine entry')
    if entry == 'ext4-profile' and ('resources' in data or 'libAluminOSCurrentStorageProbe.a' not in names):
        raise ValueError('storage entry requires its archive and no RAM resources')
    if entry == 'browser' and ('resources' not in data or 'libAluminOSCurrentBrowserEntry.a' not in names):
        raise ValueError('browser entry requires its archive and resources')
    if entry == 'browser':
        if data.get('presentation') not in ('cpu', 'gpu'):
            raise ValueError('browser entry requires explicit presentation')
        if (data['presentation'] == 'gpu') != ('libAluminOSCurrentGPU.a' in names):
            raise ValueError('browser presentation/GPU archive mismatch')
    if 'applications' in data or 'libAluminOSVkQuake.a' in names and entry == 'browser':
        applications = ['ladybird', 'vkquake'] + (['camera'] if 'libAluminOSCamera.a' in names else [])
        if data.get('applications') != applications or entry != 'browser' or data.get('presentation') not in ('cpu', 'gpu') \
                or 'libAluminOSVkQuake.a' not in names or 'libSDL3.a' not in names:
            raise ValueError('incomplete system application closure')
    if len(set(names)) != len(names) or names[-1] != 'allocator-bridge.o':
        raise ValueError('current engine duplicate names or missing bridge')
    for i, r in enumerate(records):
        name = r['name']
        if not name or '/' in name or '\\' in name or name in ('.', '..') or (i < len(records)-1 and not name.endswith('.a')):
            raise ValueError('invalid current engine input name')
        source = Path(r['source'])
        if not source.is_absolute() or not source.is_file() or sha(source) != r['sha256']:
            raise ValueError('current engine input digest mismatch: '+str(source))
    if 'resources' in data:
        resource = data['resources']
        source = Path(resource['source'])
        if not source.is_absolute() or not source.is_file() or source.stat().st_size > 32 * 1024 * 1024 or sha(source) != resource['sha256']:
            raise ValueError('current engine resources digest or size mismatch')
    return data


def _freeze(manifest, expected, output):
    data = validate(manifest, expected)
    input_cache.prepare(output)
    for r in data['inputs']:
        destination = output/r['name']
        input_cache.copy(Path(r['source']), destination, r['sha256'])
        destination.chmod(0o444)
    if 'resources' in data:
        resource = data['resources']
        input_cache.copy(Path(resource['source']), output/'browser-resources.tar', resource['sha256'])
    else:
        (output/'browser-resources.tar').unlink(missing_ok=True)
    if data.get('entry') == 'browser':
        input_cache.copy(Path(data['resources']['source']), output/'resources.tar', data['resources']['sha256'])
    else:
        (output/'resources.tar').unlink(missing_ok=True)
    input_cache.write(output/'current-engine-arch.txt', data['kind'].rsplit('-', 1)[1]+'\n')
    input_cache.write(output/'current-engine-entry.txt', data.get('entry', 'probe')+'\n')
    input_cache.write(output/'current-engine-presentation.txt', data.get('presentation', 'probe')+'\n')
    input_cache.write(output/'link-inputs.txt', ''.join(r['name']+'\n' for r in data['inputs']))
    input_cache.write(output/'current-engine-count.txt', str(len(data['inputs'])-1)+'\n')
    input_cache.write(output/'inputs-manifest.json', json.dumps(data, indent=2)+'\n')
    input_cache.write(output/'provenance.json', json.dumps({'manifest':str(manifest),'sha256':expected})+'\n')
    retained = {r['name'] for r in data['inputs']} | {
        'current-engine-arch.txt', 'current-engine-entry.txt', 'current-engine-presentation.txt',
        'link-inputs.txt', 'current-engine-count.txt', 'inputs-manifest.json', 'provenance.json'}
    if 'resources' in data:
        retained.add('browser-resources.tar')
    if data.get('entry') == 'browser':
        retained.add('resources.tar')
    # The directory is an owned build-input cache, not an archive of old engines.
    # Validate and copy the new closure before removing retired inputs. prepare()
    # has rejected symlinks/nonregular entries throughout this tree.
    for path in output.iterdir():
        if path.name not in retained:
            if path.is_dir(): shutil.rmtree(path)
            else: path.unlink()
    for p in output.iterdir():
        p.chmod(0o444)
    output.chmod(0o555)


def freeze(manifest, expected, output):
    # The frozen closure and its authenticated original inputs are owned build
    # artifacts. Reuse only while both retain their full local file identities;
    # a changed source, destination or recipe runs strict digest admission again.
    output = Path(output)
    data = json.loads(Path(manifest).read_text())
    records = data['inputs']
    if not 2 <= len(records) <= 128:
        raise ValueError('current engine input count')
    sources = [Path(r['source']) for r in records]
    if 'resources' in data: sources.append(Path(data['resources']['source']))
    if any(not path.is_absolute() or not path.is_file() for path in sources):
        raise ValueError('regular absolute current engine inputs required')
    receipt = output.with_name(output.name+'.freeze-stage.json')
    def produce():
        _freeze(manifest, expected, output)
        return 'ready'
    def artifacts(_):
        if output.is_symlink() or any(path.is_symlink() for path in output.rglob('*')):
            raise ValueError('nonregular cached input')
        return [output]
    stage(receipt, [manifest, *sources, Path(__file__), Path(input_cache.__file__),
                    Path(__file__).resolve().parents[3]/'scripts/build_stage.py'],
          produce, artifacts, dependency=expected)


if __name__ == '__main__':
    import argparse
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('manifest', type=Path)
    p.add_argument('digest')
    p.add_argument('output', type=Path)
    a = p.parse_args()
    freeze(a.manifest, a.digest, a.output)
