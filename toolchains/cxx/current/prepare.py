#!/usr/bin/env python3
"""Prepare the pinned Ladybird source and native-port patches."""
import argparse
import hashlib
import re
from pathlib import Path
import shutil
import socket
import subprocess
import tarfile
import tempfile
from patch_tree import apply_patches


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


def prepare(work):
    recipe = Path(__file__).resolve().parent
    work.mkdir(parents=True, exist_ok=True)
    for lock in ('source.lock', 'dependencies.lock', 'data.lock'):
        for line in (recipe / lock).read_text().splitlines():
            if not line or line.startswith('#'):
                continue
            digest, filename, url = line.split()
            archive = work / filename
            archive.parent.mkdir(parents=True, exist_ok=True)
            if not archive.exists():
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
    tree = work / 'ladybird'
    shutil.copytree(recipe / 'native-runtime', tree / 'Libraries/AluminOSNativeRuntime', dirs_exist_ok=True)
    patches = ('native-runtime.patch', 'platform.patch', 'rust-engine.patch', 'gc-memory.patch', 'gc-lifecycle.patch', 'gc-decommit-budget.patch', 'build-system.patch', 'web-build.patch', 'web-platform.patch', 'wasm-native.patch', 'web-lifecycle.patch', 'anonymous-buffer.patch')
    patches += ('web-stage-lifecycle.patch', 'web-stage-restart.patch', 'compositor-native.patch', 'web-event-shutdown.patch', 'compositor-native-surfaces.patch', 'ipc-native.patch', 'webview-native-components.patch', 'webview-native-launch.patch', 'web-loader-shutdown.patch', 'webcontent-native-service.patch', 'native-font-catalog.patch', 'compositor-native-service.patch', 'compositor-webgl-capability.patch', 'image-native-service.patch', 'image-native-formats.patch', 'web-agent-lifecycle.patch', 'native-presentation.patch', 'native-context-retirement.patch', 'web-clock-lifecycle.patch', 'native-request-body.patch')
    patches += ('native-browser-application.patch', 'native-shared-webcontent.patch', 'native-web-ui.patch', 'native-resource-root.patch', 'native-display-list.patch', 'native-thread-errors.patch', 'native-shareable-bitmap.patch', 'native-frame-capture.patch', 'native-frame-producer.patch', 'native-frame-batch.patch', 'native-document-bindings.patch', 'native-presentation-metadata.patch', 'native-page-retirement.patch', 'native-document-resource.patch', 'native-storage-profile.patch', 'native-storage-namespace.patch', 'native-profile-http.patch')
    patches += ('native-user-timing.patch', 'native-video-surface.patch', 'native-video-skia.patch', 'native-skia-maintenance.patch', 'native-buffer-pipeline.patch', 'media-native-service.patch', 'media-native-lifetime.patch', 'audio-native-service.patch', 'media-document-retirement.patch', 'native-thread-pool-lifetime.patch', 'native-style-pool-lifetime.patch')
    apply_patches(work / 'ladybird.tar.gz', tree, [recipe / name for name in patches])
    shutil.copy2(recipe / 'services/NativePresentation.h', tree / 'Services/Compositor/NativePresentation.h')
    shutil.copytree(recipe / 'ipc', tree / 'Libraries/LibIPC', dirs_exist_ok=True)
    for header in (recipe / 'runtime').glob('*.h'):
        shutil.copy2(header, tree / 'Libraries/AluminOSNativeRuntime' / header.name)
    apply_patches(work / 'skia.tar.gz', work / 'skia', [recipe / 'skia-platform.patch'])
    prepare_skia_external(work / 'skia', 'vulkanmemoryallocator')
    icu_patch = recipe.parents[2] / "personality/libc/patches/icu-aluminos.patch"
    command = ['patch', '--batch', '--force', '--fuzz=0', '-p1', '-i', str(icu_patch)]
    if subprocess.run(command + ['--dry-run', '--reverse'], cwd=work/'icu', capture_output=True).returncode:
        subprocess.run(command + ['--dry-run', '--forward'], cwd=work/'icu', check=True)
        subprocess.run(command + ['--forward'], cwd=work/'icu', check=True)
    return tree


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--work', required=True, type=Path)
    print(prepare(parser.parse_args().work))
