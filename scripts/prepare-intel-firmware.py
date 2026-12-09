#!/usr/bin/env python3
"""Fetch immutable GuC inputs into the ignored build cache, verifying all bytes."""
import argparse
import hashlib
from pathlib import Path
import tempfile
import urllib.request

BASE = 'https://gitlab.com/kernel-firmware/linux-firmware/-/raw/20261019/'
PTL_BASE = 'https://gitlab.com/kernel-firmware/linux-firmware/-/raw/f51d6d83dbadf2890b7639be6bd6e35803fd02f5/'
INPUTS = {
    'iwlwifi-bz-b0-gf-a0-100.ucode': ('intel/iwlwifi/iwlwifi-bz-b0-gf-a0-100.ucode', 1837584,
        '9055e8a3605c59bf52122b171fe0888a2be3c0eaaab096cfdd4e71e441dcd429'),
    'iwlwifi-bz-b0-gf-a0.pnvm': ('intel/iwlwifi/iwlwifi-bz-b0-gf-a0.pnvm', 55208,
        'f9d1db89359af5426d4b912eddbccc29260c98991ea2b5be07154519198f3572'),
    'iwlwifi-sc-a0-wh-b0-101.ucode': ('intel/iwlwifi/iwlwifi-sc-a0-wh-b0-101.ucode', 2096172,
        '2286de3c518e1a930503e4ccfd51add6b4aa3d8ec6db5194a0aac0850712b4e8'),
    'LICENCE.iwlwifi_firmware': ('LICENSES/LICENCE.iwlwifi_firmware', 2046,
        '16d5040c7cf851fc693b7542e20870935b99802533ea1bfd231c377a2305e5c5'),
    'mtl-guc-70.53.0.bin': ('i915/mtl_guc_70.bin', 320320,
        '7794f0b6abe5fcd9c6f47035dafe2199f30a6e7d230bd5a53fbf8005a60e5911'),
    'ptl-guc-70.83.0.bin': (PTL_BASE + 'xe/ptl_guc_70.bin', 369472,
        'b16050e2e2cab6de907f4bbfbb3b96481786e429486a77b7c38d9d54fab2d6af'),
    'xe3lpd-dmc-2.36.bin': ('i915/xe3lpd_dmc.bin', 95624,
        'be1d24f6262aef0a4b8a69e739d2025df2ba7e924a1697b20f5ab59a7977fc71'),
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
            url = source if source.startswith('https://') else BASE + source
            with fetch(url, timeout=30) as response:
                data = verify(response.read(size + 1), size, digest)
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
