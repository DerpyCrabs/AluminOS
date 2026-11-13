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


def apply_benchmark(archive, source, pin):
    """Both callers authenticate the archive before preparing this shared file."""
    return apply_shared(archive, source, pin, "benchmark.patch", ("Quake/cl_demo.c", "Quake/gl_vidsdl.c"))


def apply_lifecycle(archive, source, pin):
    return apply_shared(archive, source, pin, "lifecycle.patch", ("Quake/tasks.c", "Quake/tasks.h", "Quake/host.c"))


def apply_shared(archive, source, pin, patch_name, files):
    import subprocess
    patch=Path(__file__).with_name(patch_name)
    with tempfile.TemporaryDirectory(prefix='.benchmark-',dir=source.parent) as stage:
        with tarfile.open(archive) as tar:
            for name in files:
                target=Path(stage)/name;target.parent.mkdir(parents=True,exist_ok=True)
                target.write_bytes(tar.extractfile('vkQuake-'+pin['revision']+'/'+name).read())
        subprocess.run(['patch','--batch','--silent','-p1','--input='+str(patch)],cwd=stage,check=True)
        for name in files:
            target=Path(stage)/name;destination=source/name
            if target.read_bytes()!=destination.read_bytes():destination.write_bytes(target.read_bytes())
    return hashlib.sha256(patch.read_bytes()).hexdigest()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--archive', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    prepare(args.archive, args.output,
            json.loads(Path(__file__).with_name('source.json').read_text()))
