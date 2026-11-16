"""Pinned host tools for identical shell builds on both runner architectures."""
import hashlib
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tarfile

VERSION = '22.22.0'
ARCHIVES = {
    'aarch64': ('arm64', '1bf1eb9ee63ffc4e5d324c0b9b62cf4a289f44332dfef9607cea1a0d9596ba6f'),
    'x86_64': ('x64', '9aa8e9d2298ab68c600bd6fb86a6c13bce11a4eca1ba9b39d79fa021755d7c37'),
}


def environment(root):
    node = shutil.which('node')
    if node and shutil.which('npm'):
        version = subprocess.check_output([node, '--version'], text=True).strip()
        match = re.fullmatch(r'v(\d+)\.(\d+)\.(\d+)', version)
        if match and tuple(map(int, match.groups())) >= (22, 14, 0):
            return dict(os.environ)
    arch, expected = ARCHIVES[platform.machine()]
    name = f'node-v{VERSION}-linux-{arch}'
    cache = Path(root)/'target/host-tools'
    directory = cache/name
    if not (directory/'bin/npm').exists():
        cache.mkdir(parents=True, exist_ok=True)
        archive = cache/(name+'.tar.xz')
        if not archive.exists():
            partial = archive.with_suffix('.partial')
            subprocess.run(['curl', '-fL', '--retry', '2', '-o', str(partial),
                            f'https://nodejs.org/dist/v{VERSION}/{archive.name}'], check=True)
            partial.replace(archive)
        if hashlib.sha256(archive.read_bytes()).hexdigest() != expected:
            raise ValueError('Node archive checksum mismatch: '+str(archive))
        with tarfile.open(archive) as bundle:
            bundle.extractall(cache, filter='data')
    return dict(os.environ, PATH=str(directory/'bin')+os.pathsep+os.environ.get('PATH', ''))
