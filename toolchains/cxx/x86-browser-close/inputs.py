"""Freeze the explicitly selected x86 browser-close derivative."""
import argparse, hashlib, json, shutil
from pathlib import Path

import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import input_cache

def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

def freeze(candidate, expected, output):
    candidate = candidate.resolve(strict=True)
    if any(path.is_symlink() for path in candidate.rglob('*')):
        raise ValueError('regular native inputs required')
    descriptor = candidate / 'descriptor.json'
    if descriptor.is_symlink() or sha(descriptor) != expected:
        raise ValueError('exact x86 browser-close descriptor required')
    value = json.loads(descriptor.read_text())
    parents = {
        'browser-close-x86-01': '0008671792d128dc250a78d40fa38cbbcc079b364f1abb71937c41ec095a5ae4',
        'image-ownership-x86-01': 'f106cbafdcef5a5d8952de74ce62d39978ccd96c7dd92efb8606c15ba959dfde',
    }
    if (value['architecture'] != 'x86_64' or value['id'] not in parents
            or value['parent_sha256'] != parents[value['id']]):
        raise ValueError('x86 context predecessor required')
    names = [row['name'] for row in value['inputs']]
    if len(names) != len(set(names)) or len(names) != 78:
        raise ValueError('complete native archive/bridge/resource closure required')
    for row in value['inputs']:
        path = candidate / row['name']
        if Path(row['name']).name != row['name'] or path.is_symlink() or sha(path) != row['sha256']:
            raise ValueError('native input changed')
    for name, expected_hash in value['evidence'].items():
        path = candidate / name
        if Path(name).is_absolute() or '..' in Path(name).parts or path.is_symlink() or sha(path) != expected_hash:
            raise ValueError('native build evidence changed')
    if output.resolve().is_relative_to(candidate):
        raise ValueError('fresh external frozen output required')
    input_cache.prepare(output)
    for row in value['inputs']:
        input_cache.copy(candidate / row['name'], output / row['name'])
        if sha(output / row['name']) != row['sha256']:
            raise ValueError('copied native input changed')
    input_cache.write(output / 'inputs-manifest.json', json.dumps(value['inputs'], indent=2) + '\n')
    input_cache.write(output / 'link-inputs.txt', ''.join(row['name'] + '\n' for row in value['inputs'] if row['kind'] != 'resources'))
    input_cache.copy(descriptor, output / 'browser-close-descriptor.json')
    input_cache.tree(candidate / 'evidence', output / 'browser-close-evidence')
    input_cache.write(output / 'provenance.json', json.dumps({'architecture': 'x86_64', 'candidate_sha256': expected, 'accepted': False}, indent=2) + '\n')
    for path in output.rglob('*'):
        path.chmod(0o555 if path.is_dir() else 0o444)
    output.chmod(0o555)

if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['freeze'])
    parser.add_argument('candidate', type=Path)
    parser.add_argument('expected')
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    freeze(args.candidate, args.expected, args.output)
