#!/usr/bin/env python3
"""Write the published x86_64 system to a removable USB disk on its build runner."""
import argparse
import array
import fcntl
import ipaddress
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import time

import image

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'ext4'))
from system_root_store import SystemRootStore


def capacity(fd, request, code):
    value = array.array(code, [0])
    fcntl.ioctl(fd, request, value, True)
    return value[0]


def transfer(source, device, start, size, verify=False):
    source.seek(start)
    device.seek(start)
    while size:
        data = source.read(min(size, 1024 * 1024))
        if not data:
            raise EOFError('short boot image')
        if verify:
            if device.read(len(data)) != data:
                raise IOError(f'USB readback mismatch at byte {source.tell()-len(data)}')
        elif device.write(data) != len(data):
            raise IOError('short USB write')
        size -= len(data)


def install(deployment, target, journal_peer=None, control_key=None, trial_timeout=None, wifi_profile=None):
    if control_key is not None and journal_peer is None:
        raise ValueError('remote control requires a journal peer')
    key = control_key.read_bytes() if control_key is not None else None
    if key is not None and len(key) != 32:
        raise ValueError('remote control requires a 32-byte key')
    if trial_timeout is not None and (key is None or not 30 <= trial_timeout <= 600):
        raise ValueError('trial watchdog requires authenticated control and a 30..600 second timeout')
    if target.parent != Path('/dev/disk/by-id') or not target.name.startswith('usb-'):
        raise ValueError('select the whole USB disk by its /dev/disk/by-id/usb-… name')
    with os.fdopen(os.open(target, os.O_RDWR | os.O_EXCL), 'r+b', buffering=0) as device:
        fd = device.fileno()
        st = os.fstat(fd)
        if not stat.S_ISBLK(st.st_mode):
            raise ValueError('expected a block device')
        node = Path(f'/sys/dev/block/{os.major(st.st_rdev)}:{os.minor(st.st_rdev)}').resolve(strict=True)
        if ((node / 'partition').exists() or (node / 'removable').read_text().strip() != '1'
                or not any((p/'idVendor').exists() and (p/'idProduct').exists() for p in node.parents)):
            raise ValueError('expected a removable whole USB disk')
        sector = capacity(fd, 0x1268, 'I')  # BLKSSZGET
        size = capacity(fd, 0x80081272, 'Q')  # BLKGETSIZE64
        if sector != image.SECTOR:
            raise ValueError(f'boot image requires {image.SECTOR}-byte logical sectors, found {sector}')
        root, _ = SystemRootStore(deployment).active()
        with tempfile.TemporaryDirectory(prefix='.usb-', dir=deployment) as temporary:
            work = Path(temporary)
            esp = work/'esp'
            shutil.copytree((deployment/'fat').resolve(strict=True), esp)
            (esp/'boot-time').chmod(0o600)
            (esp/'boot-time').write_bytes(int(time.time()).to_bytes(8, 'little'))
            if wifi_profile is not None:
                shutil.copyfile(wifi_profile, esp/'wifi.conf')
                with (esp/'limine.conf').open('a') as config:
                    config.write('    module_path: boot():/wifi.conf\n    module_string: aluminos-wifi-profile-v1\n')
            if journal_peer:
                host, port = journal_peer.rsplit(':', 1)
                if not 1 <= int(port) <= 65535:
                    raise ValueError('invalid receiver port')
                (esp/'journal-peer').write_bytes(ipaddress.IPv4Address(host).packed + int(port).to_bytes(2, 'big'))
                with (esp/'limine.conf').open('a') as config:
                    config.write('    module_path: boot():/journal-peer\n    module_string: aluminos-journal-peer-v1\n')
                    if key is not None:
                        (esp/'journal-key').write_bytes(key)
                        config.write('    module_path: boot():/journal-key\n    module_string: aluminos-journal-key-v1\n')
                    if trial_timeout is not None:
                        (esp/'trial-watchdog').write_bytes(trial_timeout.to_bytes(2, 'big'))
                        config.write('    module_path: boot():/trial-watchdog\n    module_string: aluminos-trial-watchdog-v1\n')
            raw = work/'boot.raw'
            layout = image.create(esp, root, raw)
            payload = raw.stat().st_size
            if payload > size:
                raise ValueError('image exceeds USB capacity')
            with raw.open('r+b') as source:
                source.truncate(size)
                if payload < size:
                    subprocess.run(['sfdisk', '--relocate', 'gpt-bak-std', str(raw)], check=True)
                subprocess.run(['sfdisk', '--verify', str(raw)], check=True)
                tail = 33 * sector
                spans = [(0, payload)] if payload == size else [(0, payload), (size-tail, tail)]
                for start, length in spans:
                    transfer(source, device, start, length)
                os.fsync(fd)
                fcntl.ioctl(fd, 0x1261)  # BLKFLSBUF before reading the written sectors
                for start, length in spans:
                    transfer(source, device, start, length, verify=True)
            fcntl.ioctl(fd, 0x125f)  # BLKRRPART
            print(json.dumps(dict(device=str(target), capacity=size, layout=layout['root'], readback=True)))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('deployment', type=Path)
    parser.add_argument('device', type=Path)
    parser.add_argument('--journal-peer', help='IPv4:port of the early journal receiver')
    parser.add_argument('--control-key', type=Path, help='32-byte shared key for the debug LAN')
    parser.add_argument('--trial-timeout', type=int, help='arm the hardware watchdog during this trial boot (seconds)')
    parser.add_argument('--wifi-profile', type=Path, help='WPA2 profile with [Network] SSID, [Security] PreSharedKey and [Settings] AutoConnect')
    args = parser.parse_args()
    install(args.deployment.resolve(strict=True), args.device, args.journal_peer, args.control_key, args.trial_timeout, args.wifi_profile)
