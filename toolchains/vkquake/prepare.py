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


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--archive', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    prepare(args.archive, args.output,
            json.loads(Path(__file__).with_name('source.json').read_text()))
