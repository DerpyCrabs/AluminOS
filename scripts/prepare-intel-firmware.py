#!/usr/bin/env python3
"""Fetch immutable GuC inputs into the ignored build cache, verifying all bytes."""
import argparse
import hashlib
from pathlib import Path
import tempfile
import urllib.request

BASE = 'https://gitlab.com/kernel-firmware/linux-firmware/-/raw/20261019/'
INPUTS = {
    'mtl-guc-70.53.0.bin': ('i915/mtl_guc_70.bin', 320320,
        '7794f0b6abe5fcd9c6f47035dafe2199f30a6e7d230bd5a53fbf8005a60e5911'),
    'LICENSE.i915': ('LICENSES/LICENSE.i915', 2080,
        '8542aeabf2761935122d693561e16766ce1bcc2b0d003204f9040b7d6d929f2e'),
}

def verify(data, size, digest):
    if (size is not None and len(data) != size) or hashlib.sha256(data).hexdigest() != digest:
        raise ValueError('Intel firmware input checksum/size mismatch')
    return data

def atomic_write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, prefix=path.name+'.', delete=False) as stream:
        pending = Path(stream.name)
        try:
            stream.write(data); stream.flush()
            pending.replace(path)
        finally:
            pending.unlink(missing_ok=True)

def prepare(cache, output, fetch=urllib.request.urlopen):
    # Read/validate the complete set before publishing anything to OUT_DIR.
    inputs = {}
    for name, (source, size, digest) in INPUTS.items():
        path = cache/name
        if path.exists():
            data = verify(path.read_bytes(), size, digest)
        else:
            with fetch(BASE+source, timeout=30) as response:
                data = verify(response.read(1 << 20), size, digest)
            atomic_write(path, data)
        inputs[name] = data
    for name, data in inputs.items():
        path = output/name
        if not path.exists() or path.read_bytes() != data:
            atomic_write(path, data)

if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--cache', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    prepare(args.cache, args.output)
