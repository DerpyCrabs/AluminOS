"""Enable libusb in the retained ARM QEMU build; retain previous pinned output."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import time

root = Path(__file__).resolve().parents[3]
qemu = Path.home() / 'qemu-arm-net'
build = qemu / 'build'
binary = build / 'qemu-system-aarch64'
if not (build / 'build.ninja').is_file():
    raise SystemExit('Retained QEMU build tree required')
directory = root / 'target/qemu-usb' / str(time.time_ns())
directory.mkdir(parents=True)
shutil.copy2(binary, directory / 'qemu-system-aarch64.before')
shutil.copy2(build / 'meson-private/cmd_line.txt', directory / 'cmd_line.before.txt')
old = hashlib.sha256(binary.read_bytes()).hexdigest()
pins = dict(line.split('=', 1) for line in (root / 'xtask/dependencies.txt').read_text().splitlines() if '=' in line)
if old != pins['qemu_arm_network_binary']:
    raise SystemExit('Existing QEMU binary differs from source pin')
env = dict(os.environ)
env['PATH'] = str(qemu / 'venv/bin') + ':' + env['PATH']
env['PKG_CONFIG_PATH'] = str(qemu / 'sysroot/usr/lib/aarch64-linux-gnu/pkgconfig')
subprocess.run(['pkg-config', '--modversion', 'libusb-1.0'], env=env, check=True)
subprocess.run([str(qemu / 'venv/bin/meson'), 'configure', '-Dlibusb=enabled', str(build)], env=env, check=True)
subprocess.run([str(qemu / 'venv/bin/ninja'), '-C', str(build), '-j2', 'qemu-system-aarch64'], env=env, check=True)
help_text = subprocess.check_output([str(binary), '-device', 'help'], env=env, text=True)
if 'name "usb-host"' not in help_text:
    raise SystemExit('Built QEMU does not expose usb-host')
shutil.copy2(binary, directory / 'qemu-system-aarch64')
shutil.copy2(build / 'meson-private/cmd_line.txt', directory / 'cmd_line.after.txt')
result = dict(before=old, after=hashlib.sha256(binary.read_bytes()).hexdigest(), artifacts=str(directory), usb_host=True)
(directory / 'result.json').write_text(json.dumps(result, indent=2)+'\n')
print(json.dumps(result, indent=2))
