#!/usr/bin/env python3
"""Extract authenticated vkQuake source; game data is supplied separately."""
import argparse
import hashlib
import json
from pathlib import Path
import tarfile
import tempfile


def prepare(archive, destination, pin):
    if destination.exists():
        raise ValueError(f'destination already exists: {destination}')
    root = 'vkQuake-' + pin['revision']
    with archive.open('rb') as stream:
        if hashlib.file_digest(stream, 'sha256').hexdigest() != pin['sha256']:
            raise ValueError('vkQuake archive SHA256 mismatch')
        stream.seek(0)
        with tarfile.open(fileobj=stream) as tar:
            members = tar.getmembers()
            if not members or any(m.name.split('/')[0] != root for m in members):
                raise ValueError('unexpected vkQuake archive root')
            destination.parent.mkdir(parents=True, exist_ok=True)
            with tempfile.TemporaryDirectory(prefix='.vkquake-', dir=destination.parent) as stage:
                tar.extractall(stage, members=members, filter='data')
                source = Path(stage) / root
                if not (source / 'Quake/main_sdl.c').is_file() or not (source / 'meson.build').is_file():
                    raise ValueError('incomplete vkQuake source')
                (source / 'aluminos-source.json').write_text(json.dumps(pin, indent=2) + '\n')
                source.rename(destination)


def apply_patches(archive, source, pin):
    """Reconstruct shared files once, in the same order for both platforms."""
    return _apply_patches(archive, source, pin, tuple(
        Path(__file__).with_name(name) for name in ('benchmark.patch', 'lifecycle.patch')))


def _apply_patches(archive, source, pin, patches):
    import subprocess
    files = set()
    for patch in patches:
        for line in patch.read_text().splitlines():
            if line.startswith('+++ b/'):
                name = line[6:].split('\t')[0]
                if not name.startswith('Quake/') or '..' in Path(name).parts:
                    raise ValueError('invalid shared patch path')
                files.add(name)
    with tempfile.TemporaryDirectory(prefix='.shared-', dir=source.parent) as stage:
        with tarfile.open(archive) as tar:
            for name in sorted(files):
                target = Path(stage)/name
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(tar.extractfile('vkQuake-'+pin['revision']+'/'+name).read())
        for patch in patches:
            subprocess.run(['patch', '--batch', '--silent', '-p1', '--input='+str(patch.resolve())],
                           cwd=stage, check=True)
        # Publish only after every patch applies. Unchanged files keep their
        # timestamps so incremental builds do not rebuild the entire renderer.
        for name in sorted(files):
            data = (Path(stage)/name).read_bytes()
            destination = source/name
            if destination.read_bytes() != data:
                destination.write_bytes(data)
    return {patch.stem+'_patch_sha256': hashlib.sha256(patch.read_bytes()).hexdigest()
            for patch in patches}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--archive', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    prepare(args.archive, args.output,
            json.loads(Path(__file__).with_name('source.json').read_text()))
