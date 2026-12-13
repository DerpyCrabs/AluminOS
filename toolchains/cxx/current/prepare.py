#!/usr/bin/env python3
"""Prepare the pinned Ladybird source and native-port patches."""
import argparse
import gzip
import hashlib
import os
import re
from pathlib import Path
import shutil
import stat
import fcntl
import subprocess
import tarfile
import tempfile
from patch_tree import apply_patches, fresh_mtime, identical_file, previous_stat, publish_file


def prepare_skia_external(skia, name):
    relative = 'third_party/externals/' + name
    match = re.search(r'"' + re.escape(relative) + r'"\s*:\s*"([^"@]+)@([0-9a-f]{40})"',
                      (skia / 'DEPS').read_text())
    if not match:
        raise ValueError('Missing pinned Skia dependency: ' + name)
    url, revision = match.groups()
    destination = skia / relative
    destination.mkdir(parents=True, exist_ok=True)
    if not (destination / '.git').is_dir():
        if any(destination.iterdir()):
            raise ValueError('Untracked Skia dependency: ' + str(destination))
        subprocess.run(['git', 'init', '-q', str(destination)], check=True)
    head = subprocess.run(['git', '-C', str(destination), 'rev-parse', 'HEAD'], capture_output=True, text=True)
    if head.returncode or head.stdout.strip() != revision:
        subprocess.run(['git', '-C', str(destination), 'fetch', '--depth=1', url, revision], check=True)
        subprocess.run(['git', '-C', str(destination), 'checkout', '--detach', revision], check=True)


def retirement_destination(work, filename, expected):
    tree = work / filename.removesuffix('.tar.gz')
    marker = tree / '.aluminos-source-sha256'
    if not marker.is_file():
        return
    previous = marker.read_text().strip()
    if previous == expected:
        return
    if not re.fullmatch(r'[0-9a-f]{64}', previous):
        raise ValueError('Unrecognized prepared source identity: ' + filename)
    archive = work / filename
    retained = work / 'retired-sources' / previous
    retained.mkdir(parents=True, exist_ok=True)
    if (retained / tree.name).exists():
        raise ValueError('Previous source tree already exists in the source archive: ' + tree.name)
    if archive.exists():
        with archive.open('rb') as stream:
            actual = hashlib.file_digest(stream, 'sha256').hexdigest()
        if actual == previous:
            if (retained / archive.name).exists():
                raise ValueError('Previous source archive already retained: ' + archive.name)
            archive.rename(retained / archive.name)
        elif actual != expected:
            raise ValueError('Cached source archive does not match either source identity: ' + archive.name)
    return retained / tree.name


def retain_previous_engine(work, expected):
    retained = retirement_destination(work, 'ladybird.tar.gz', expected)
    if retained:
        (work / 'ladybird').rename(retained)


def reconcile_timestamps(tree, previous):
    for entry in tree.iterdir():
        old = previous / entry.name if previous is not None else None
        before = previous_stat(old)
        current = entry.lstat()
        if stat.S_ISDIR(current.st_mode):
            reconcile_timestamps(entry, old if before and stat.S_ISDIR(before.st_mode) else None)
            continue
        if stat.S_ISLNK(current.st_mode):
            same = before and stat.S_ISLNK(before.st_mode) and entry.readlink() == old.readlink()
        elif stat.S_ISREG(current.st_mode):
            same = identical_file(entry, old, current, before)
        else:
            continue
        times = ((before.st_atime_ns, before.st_mtime_ns) if same else
                 (current.st_atime_ns, fresh_mtime(before)))
        os.utime(entry, ns=times, follow_symlinks=False)


def prepare(work):
    recipe = Path(__file__).resolve().parent
    work.mkdir(parents=True, exist_ok=True)
    fd = os.open(work, os.O_RDONLY)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX)
        with tempfile.TemporaryDirectory(dir=work) as temporary:
            return prepare_sources(work, recipe, Path(temporary))
    finally:
        os.close(fd)


def stage_local_engine_archive(recipe, digest, url, archive):
    repo_root = recipe.parents[2]
    cached = repo_root / 'target/engine-sources' / f'{digest}.tar.gz'
    if not cached.is_file():
        commit = url.rsplit('/', 1)[-1]
        checkout = repo_root.parent / 'DerpBird/vendor/ladybird'
        if re.fullmatch(r'[0-9a-f]{40}', commit) and (checkout / '.git').exists():
            exists = subprocess.run(
                ['git', '-C', str(checkout), 'cat-file', '-e', f'{commit}^{{commit}}'],
                capture_output=True)
            if exists.returncode == 0:
                cached.parent.mkdir(parents=True, exist_ok=True)
                tar = subprocess.run(
                    ['git', '-C', str(checkout), 'archive', '--format=tar',
                     f'--prefix=DerpBird-engine-{commit}/', commit],
                    check=True, capture_output=True).stdout
                payload = gzip.compress(tar, compresslevel=6, mtime=0)
                if hashlib.sha256(payload).hexdigest() == digest:
                    partial = cached.with_suffix('.partial')
                    partial.write_bytes(payload)
                    partial.replace(cached)
    if not cached.is_file():
        return False
    with cached.open('rb') as stream:
        if hashlib.file_digest(stream, 'sha256').hexdigest() != digest:
            raise ValueError('Local engine source hash mismatch: ' + str(cached))
    partial = archive.with_suffix(archive.suffix + '.partial')
    shutil.copyfile(cached, partial)
    partial.rename(archive)
    return True


def prepare_sources(work, recipe, staging):
    generations = {}
    for lock in ('source.lock', 'dependencies.lock', 'data.lock'):
        for line in (recipe / lock).read_text().splitlines():
            if not line or line.startswith('#'):
                continue
            digest, filename, url = line.split()
            retained = None
            engine = filename in ('ladybird.tar.gz', 'derpbird.tar.gz')
            if engine:
                retained = retirement_destination(work, filename, digest)
            archive = work / filename
            archive.parent.mkdir(parents=True, exist_ok=True)
            if not archive.exists():
                if filename == 'ladybird.tar.gz' and stage_local_engine_archive(recipe, digest, url, archive):
                    pass
                else:
                    partial = archive.with_suffix(archive.suffix + '.partial')
                    subprocess.run(['curl', '-fL', '--retry', '2', '--connect-timeout', '15',
                                    '--max-time', '300', url, '-o', str(partial)], check=True)
                    partial.rename(archive)
            with archive.open('rb') as stream:
                if hashlib.file_digest(stream, 'sha256').hexdigest() != digest:
                    raise ValueError('Source hash mismatch: ' + filename)
            if lock == 'data.lock':
                continue
            destination = work / filename.removesuffix('.tar.gz')
            if engine and (retained or not destination.exists()):
                generations[destination] = retained
                destination = staging / destination.name
            marker = destination / '.aluminos-source-sha256'
            if destination.exists():
                if not marker.exists() or marker.read_text().strip() != digest:
                    raise ValueError('Untracked or different source tree: ' + str(destination))
                continue
            with tempfile.TemporaryDirectory(dir=work) as tmp:
                root = Path(tmp)
                with tarfile.open(archive) as tar:
                    prefix = tar.getmembers()[0].name.split('/')[0] + '/'
                    if filename == 'llvm-libc.tar.gz':
                        prefix += 'libc/'
                    for member in tar.getmembers():
                        if member.name.startswith(prefix):
                            member.name = member.name[len(prefix):]
                            if member.name:
                                tar.extract(member, root, filter='data')
                (root / '.aluminos-source-sha256').write_text(digest + '\n')
                shutil.move(str(root), destination)
    active = work / 'ladybird'
    tree = staging / active.name if active in generations else active
    shutil.copytree(recipe / 'native-runtime', tree / 'Libraries/AluminOSNativeRuntime', dirs_exist_ok=True, copy_function=publish_file)
    patches = ('native-runtime.patch', 'platform.patch', 'rust-engine.patch', 'gc-memory.patch', 'gc-lifecycle.patch', 'gc-decommit-budget.patch', 'build-system.patch', 'web-build.patch', 'web-platform.patch', 'wasm-native.patch', 'web-lifecycle.patch', 'anonymous-buffer.patch')
    patches += ('web-stage-restart.patch', 'compositor-native.patch', 'web-event-shutdown.patch', 'compositor-native-surfaces.patch', 'ipc-native.patch', 'webview-native-components.patch', 'webview-native-launch.patch', 'web-loader-shutdown.patch', 'webcontent-native-service.patch', 'native-font-catalog.patch', 'compositor-native-service.patch', 'image-native-service.patch', 'image-native-formats.patch', 'native-presentation.patch', 'native-context-retirement.patch', 'web-clock-lifecycle.patch', 'native-request-body.patch')
    patches += ('native-browser-application.patch', 'native-shared-webcontent.patch', 'native-web-ui.patch', 'native-resource-root.patch', 'native-display-list.patch', 'native-thread-errors.patch', 'native-script-budget.patch', 'native-storage-budget.patch', 'native-shareable-bitmap.patch', 'native-frame-capture.patch', 'native-frame-producer.patch', 'native-frame-batch.patch', 'native-document-bindings.patch', 'native-presentation-metadata.patch', 'native-page-retirement.patch', 'native-document-resource.patch', 'native-storage-profile.patch', 'native-storage-namespace.patch', 'native-profile-http.patch', 'native-profile-recovery.patch')
    patches += ('native-user-timing.patch', 'native-video-surface.patch', 'native-video-skia.patch', 'native-skia-maintenance.patch', 'media-native-service.patch', 'media-native-lifetime.patch', 'audio-native-service.patch', 'media-document-retirement.patch', 'native-thread-pool-lifetime.patch', 'native-style-pool-lifetime.patch', 'native-input-method.patch')
    apply_patches(work / 'ladybird.tar.gz', tree, [recipe / name for name in patches])
    publish_file(recipe / 'services/NativePresentation.h', tree / 'Services/Compositor/NativePresentation.h')
    shutil.copytree(recipe / 'ipc', tree / 'Libraries/LibIPC', dirs_exist_ok=True, copy_function=publish_file)
    for header in (recipe / 'runtime').glob('*.h'):
        publish_file(header, tree / 'Libraries/AluminOSNativeRuntime' / header.name)
    apply_patches(work / 'skia.tar.gz', work / 'skia', [recipe / 'skia-platform.patch'])
    prepare_skia_external(work / 'skia', 'vulkanmemoryallocator')
    icu_patch = recipe.parents[2] / "personality/libc/patches/icu-aluminos.patch"
    command = ['patch', '--batch', '--force', '--fuzz=0', '-p1', '-i', str(icu_patch)]
    if subprocess.run(command + ['--dry-run', '--reverse'], cwd=work/'icu', capture_output=True).returncode:
        subprocess.run(command + ['--dry-run', '--forward'], cwd=work/'icu', check=True)
        subprocess.run(command + ['--forward'], cwd=work/'icu', check=True)
    for destination, retained in generations.items():
        candidate = staging / destination.name
        reconcile_timestamps(candidate, destination if retained else None)
        if retained:
            destination.rename(retained)
        try:
            candidate.rename(destination)
        except OSError:
            if retained:
                retained.rename(destination)
            raise
    return active


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--work', required=True, type=Path)
    print(prepare(parser.parse_args().work))
