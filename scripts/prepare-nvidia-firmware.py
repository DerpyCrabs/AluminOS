#!/usr/bin/env python3
"""Prepare pinned R615 GA10x inputs using NVIDIA's MIT extraction tool.

Inputs are an unpacked open-gpu-kernel-modules 615.78.08 source tree and
an extracted NVIDIA-Linux-x86_64-615.78.08 package. No driver is installed.
The small NvU64 compatibility adjustment is applied only to an ignored copy.
"""
import argparse
import hashlib
from pathlib import Path
import subprocess
import sys


def prepare(source, package, work):
    version = '615.78.08'
    extractor = source / 'nouveau/extract-firmware-nouveau.py'
    raw = extractor.read_bytes()
    if hashlib.sha256(raw).hexdigest() != 'e07b545773647f4851f33add7b8e44f7bb49e418afe3b29cecfe4331a2a14345':
        raise ValueError('expected the pinned NVIDIA R615 MIT extractor')
    text = raw.decode()
    # R615 generated data changed to padded little-endian NvU64 arrays; its
    # bundled extractor still recognizes only NvU8. Keep its license intact.
    text = text.replace('def parse_struct(f):', '''def parse_array64(f):
    output = bytearray()
    for line in f:
        if "};" in line: break
        for value in re.findall(r"0x([0-9a-fA-F]+)ULL", line):
            output.extend(int(value, 16).to_bytes(8, "little"))
    return bytes(output)

def parse_struct(f):''')
    text = text.replace('    arrays = [', '''    arrays = [
        f"static BINDATA_CONST NV_DECLARE_ALIGNED(NvU64, 8) {array1}_BINDATA_LABEL_{array2.upper()}_data",''')
    text = text.replace('            output = parse_array(f)', '''            output = parse_array(f) if "NvU64" not in array else parse_array64(f)
            if "NvU64" in array:
                expected = compressed_size if is_compressed else data_size
                if len(output) != round_up_to_base(expected, 8) or any(output[expected:]):
                    raise MyException("invalid u64 array padding")
                output = output[:expected]''')
    work.mkdir(parents=True, exist_ok=True)
    adapted = work / 'extract-r615.py'
    adapted.write_text(text)
    generated = work / 'extracted'
    subprocess.run([sys.executable, str(adapted), '-i', str(source), '-o', str(generated),
                    '-d', str(package / 'firmware')], check=True)
    root = Path(__file__).resolve().parents[1]
    contract = dict(line.split('=', 1) for line in
                    (root / 'board/qemu-q35/nvidia-launch-contract.txt').read_text().splitlines() if '=' in line)
    images = {}
    for name in ['booter_load', 'booter_unload', 'bootloader', 'gsp', 'ucodes']:
        data = (generated / f'nvidia/ga102/gsp/{name}-{version}.bin').read_bytes()
        expected = contract[f"firmware-{name.replace('_', '-')}-sha256"]
        if hashlib.sha256(data).hexdigest() != expected:
            raise ValueError(f'{name}: firmware pin mismatch; inputs retained at {work}')
        images[name] = data
    license_data = (package / 'LICENSE').read_bytes()
    destination = root / f'target/nvidia/firmware/{version}'
    destination.mkdir(parents=True, exist_ok=True)
    for name, data in images.items():
        (destination / f'{name}-{version}.bin').write_bytes(data)
    (destination / 'LICENSE').write_bytes(license_data)
    print(f'Verified five firmware inputs: {destination}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--source', type=Path, required=True)
    parser.add_argument('--package', type=Path, required=True)
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    prepare(args.source.resolve(), args.package.resolve(), root / 'target/nvidia/prepare-r615')
