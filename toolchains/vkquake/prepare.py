#!/usr/bin/env python3
"""Extract authenticated vkQuake source; game data is supplied separately."""
import argparse
import hashlib
import json
from pathlib import Path
import tarfile
import tempfile


def source_archive(root, pin):
    """Share the immutable upstream archive between native and Linux builds."""
    import subprocess
    archive = root/'target/sources'/('vkquake-'+pin['sha256']+'.tar.gz')
    def checked(path):
        with path.open('rb') as stream:
            if hashlib.file_digest(stream, 'sha256').hexdigest() != pin['sha256']:
                raise ValueError('vkQuake archive SHA256 mismatch: '+str(path))
        return path
    if archive.exists():
        return checked(archive)
    archive.parent.mkdir(parents=True, exist_ok=True)
    for directory in ('vkquake-linux', 'vkquake-port'):
        cached = root/'target'/directory/'vkquake.tar.gz'
        if cached.exists():
            checked(cached).replace(archive)
            return archive
    pending = archive.with_suffix('.download')
    subprocess.run(['curl', '-fL', '--max-time', '180', pin['url'], '-o', str(pending)], check=True)
    checked(pending).replace(archive)
    return archive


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


def reconcile(archive, source, pin, patches):
    """Publish exactly the pinned source plus ordered patches, incrementally.

    Reconstruct before touching the cache. Unlisted cached instrumentation must
    not survive merely because the current patches no longer mention its file.
    """
    import subprocess
    import shutil
    source.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='.reconcile-', dir=source.parent) as temporary:
        staged = Path(temporary)/'source'
        prepare(archive, staged, pin)
        for patch in patches:
            subprocess.run(['patch', '--batch', '--silent', '-p1', '--input='+str(patch.resolve())],
                           cwd=staged, check=True)
        # Both trees are private generated source caches, not user checkouts.
        # Reject links before publication so a stale cache cannot redirect writes.
        for tree in (staged, source):
            if tree.is_symlink() or any(p.is_symlink() for p in tree.rglob('*')):
                raise ValueError('source cache contains symbolic links')
        files = {p.relative_to(staged) for p in staged.rglob('*') if p.is_file()}
        source.mkdir(exist_ok=True)
        for name in sorted(files):
            incoming, destination = staged/name, source/name
            destination.parent.mkdir(parents=True, exist_ok=True)
            if not destination.exists() or destination.read_bytes() != incoming.read_bytes():
                shutil.copyfile(incoming, destination)
        for path in source.rglob('*'):
            if path.is_file() and path.relative_to(source) not in files:
                path.unlink()
    return {patch.stem+'_patch_sha256': hashlib.sha256(patch.read_bytes()).hexdigest()
            for patch in patches}



if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--archive', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    prepare(args.archive, args.output,
            json.loads(Path(__file__).with_name('source.json').read_text()))
