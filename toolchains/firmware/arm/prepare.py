#!/usr/bin/env python3
"""Verify retained Ubuntu source inputs and apply its complete enabled series.
Run on Spark3: prepare.py PROVENANCE NEW_SOURCE > prepare.log 2>&1
"""
import hashlib
from pathlib import Path
import shlex
import socket
import subprocess
import sys

assert socket.gethostname().split('.')[0] == 'spark-acb5', 'Spark3 only'
provenance, source = map(lambda p: Path(p).resolve(), sys.argv[1:])
pins = {
    'edk2.dsc': '98eb54dcbaab20528fb3392dbf65eeb02283905b6a77f7cfb69f3fd502921d8b',
    'orig.tar.xz': '3986e42620845cf799ed2cc863fe97603a433e64842e335fe8f4746d9b3b5b21',
    'debian.tar.xz': '590bbf0244e81e689ce325304c45fe20ac2d5ad9682470e3bc84352e2b1970fd',
}
for name, digest in pins.items():
    assert hashlib.sha256((provenance/name).read_bytes()).hexdigest() == digest, name
    print(digest, name, flush=True)
dsc = (provenance/'edk2.dsc').read_text()
for name in ('orig.tar.xz', 'debian.tar.xz'):
    assert pins[name] in dsc
source.mkdir()  # Refuse an existing destination.
subprocess.run(['tar', '-xJf', str(provenance/'orig.tar.xz'), '-C', str(source), '--strip-components=1'], check=True)
subprocess.run(['tar', '-xJf', str(provenance/'debian.tar.xz'), '-C', str(source)], check=True)
for line in (source/'debian/patches/series').read_text().splitlines():
    fields = shlex.split(line, comments=True)
    if not fields:
        continue
    assert len(fields) == 1, 'Review unexpected per-patch options'
    print('Applying', fields[0], flush=True)
    with (source/'debian/patches'/fields[0]).open('rb') as patch:
        subprocess.run(['patch', '--batch', '-p1'], stdin=patch, cwd=source, check=True)
