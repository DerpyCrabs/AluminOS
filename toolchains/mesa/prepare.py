#!/usr/bin/env python3
"""Materialize the pinned Mesa source, preserving upstream licensing files.

The caller supplies a cached archive. No implicit downloads or writes to an
existing source tree; generated source belongs under the runner's target/.
"""
import argparse
import hashlib
import json
from pathlib import Path
import tarfile
import tempfile


def archive_root(pin: dict) -> str:
    root = 'mesa-' + pin.get('revision', pin['version'])
    if '/' in root or '\\' in root or root in ('.', '..'):
        raise ValueError('invalid source revision/version')
    return root


def prepare(archive: Path, destination: Path, pin: dict) -> None:
    if destination.exists():
        raise ValueError(f'destination already exists: {destination}')
    root = archive_root(pin)
    # Keep the verified descriptor open through extraction (no path reopen).
    with archive.open('rb') as stream:
        digest = hashlib.file_digest(stream, 'sha256').hexdigest()
        if digest != pin['sha256']:
            raise ValueError('Mesa source SHA256 mismatch')
        stream.seek(0)
        with tarfile.open(fileobj=stream, mode='r:*') as tar:
            members = tar.getmembers()
            if not members or any(m.name.split('/')[0] != root for m in members):
                raise ValueError('unexpected archive root')
            destination.parent.mkdir(parents=True, exist_ok=True)
            with tempfile.TemporaryDirectory(prefix='.mesa-source-', dir=destination.parent) as staging:
                tar.extractall(staging, members=members, filter='data')
                source = Path(staging) / root
                if not (source / 'meson.build').is_file() or not (source / 'docs/license.rst').is_file():
                    raise ValueError('incomplete Mesa source or license')
                # Manifest is generated alongside source, never in the repository.
                (source / 'aluminos-source.json').write_text(json.dumps(pin, indent=2) + '\n')
                source.rename(destination)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--archive', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    pin = json.loads(Path(__file__).with_name('sources.json').read_text())['mesa']
    prepare(args.archive, args.output, pin)


if __name__ == '__main__':
    main()
