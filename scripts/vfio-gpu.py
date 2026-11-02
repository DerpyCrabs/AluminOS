#!/usr/bin/env python3
"""Opt-in Mind A2000 assignment diagnostic; GPU stays reserved for VFIO."""
import argparse
import fcntl
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import time

GPU = '0000:04:00.0'
AUDIO = '0000:04:00.1'
PCI = Path('/sys/bus/pci/devices')


def run(*args, **kw):
    return subprocess.run(args, check=True, timeout=40, **kw)


def write(path, value):
    # Bound driver bind/unbind waits; do not let a hung driver hide the failure.
    run('python3', '-c', 'import pathlib,sys; pathlib.Path(sys.argv[1]).write_text(sys.argv[2])', str(path), value)


def validate_members(members):
    endpoints = {b for b, cls in members.items() if not cls.startswith('0x0604')}
    if endpoints != {GPU, AUDIO}:
        raise RuntimeError(f'Unexpected IOMMU group members: {members}')


def preflight():
    if (Path('/sys/class/dmi/id/product_name').read_text().strip() != 'Mind 2s'):
        raise RuntimeError('This profile is specific to Mind 2s')
    for b, device in [(GPU, '0x2531'), (AUDIO, '0x228e')]:
        if (PCI/b/'vendor').read_text().strip() != '0x10de' or (PCI/b/'device').read_text().strip() != device:
            raise RuntimeError(f'Unexpected device at {b}')
    group = (PCI/GPU/'iommu_group').resolve(strict=True)
    if (PCI/AUDIO/'iommu_group').resolve(strict=True) != group:
        raise RuntimeError('GPU and audio group changed')
    members = {p.name: (p/'class').read_text().strip() for p in (group/'devices').iterdir()}
    validate_members(members)
    for p in ['/dev/kvm', '/usr/bin/qemu-system-x86_64', '/usr/share/edk2/x64/OVMF_CODE.4m.fd', '/usr/share/edk2/x64/OVMF_VARS.4m.fd']:
        if not Path(p).exists():
            raise RuntimeError(f'Missing {p}')
    return {'group': group.name, 'members': members,
            'drivers': {b: (PCI/b/'driver').resolve(strict=True).name for b in (GPU, AUDIO)},
            'overrides': {b: (PCI/b/'driver_override').read_text().strip() for b in (GPU, AUDIO)}}


def restore(state):
    errors = []
    for b in (GPU, AUDIO):
        try:
            current = PCI/b/'driver'
            original = state['drivers'][b]
            if current.exists() and current.resolve().name != original:
                write(current/'unbind', b)
            override = state['overrides'][b]
            write(PCI/b/'driver_override', '\n' if override == '(null)' else override)
            if not current.exists():
                write(Path('/sys/bus/pci/drivers')/original/'bind', b)
            if current.resolve().name != original:
                raise RuntimeError(f'{b} driver restoration failed')
        except Exception as e:
            errors.append(str(e))
    if errors:
        raise RuntimeError('; '.join(errors))


def require_reserved(state):
    if any(driver != 'vfio-pci' for driver in state['drivers'].values()):
        raise RuntimeError('Reserve A2000 first: scripts/remote.sh vfio-setup --target x86_64')


def reserve(state):
    configs = {
        '/etc/modprobe.d/aluminos-vfio.conf':
            'options vfio-pci ids=10de:2531,10de:228e\nblacklist nouveau\nsoftdep nouveau pre: vfio-pci\nsoftdep snd_hda_intel pre: vfio-pci\n',
        '/etc/modules-load.d/aluminos-vfio.conf': 'vfio-pci\n',
        '/etc/mkinitcpio.conf.d/aluminos-vfio.conf': 'MODULES+=(vfio_pci vfio vfio_iommu_type1)\n',
    }
    for name, content in configs.items():
        path = Path(name)
        if path.exists() and path.read_text() != content:
            raise RuntimeError(f'Refusing to overwrite {name}')
    for name, content in configs.items():
        Path(name).write_text(content)
    # Rebuild before releasing the live display. Config files are project-owned.
    subprocess.run(['mkinitcpio', '-P'], check=True, timeout=180)
    if all(driver == 'vfio-pci' for driver in state['drivers'].values()):
        return
    active = subprocess.run(['systemctl', 'is-active', '--quiet', 'gdm']).returncode == 0
    try:
        if active:
            run('systemctl', 'stop', 'gdm')
        run('modprobe', 'vfio-pci')
        for b in (AUDIO, GPU):
            write(PCI/b/'driver_override', 'vfio-pci')
            if (PCI/b/'driver').resolve().name != 'vfio-pci':
                write(PCI/b/'driver/unbind', b)
                write(Path('/sys/bus/pci/drivers_probe'), b)
        require_reserved(preflight())
        if Path('/sys/module/nouveau').exists():
            run('rmmod', 'nouveau')
    except BaseException:
        restore(state)
        raise
    finally:
        if active:
            run('systemctl', 'start', 'gdm')


class QMP:
    def __init__(self, path, log):
        self.socket = socket.socket(socket.AF_UNIX)
        self.socket.settimeout(10)
        self.socket.connect(str(path))
        self.file = self.socket.makefile('rwb', buffering=0)
        self.log = log
        self.read()
        self.call('qmp_capabilities')

    def read(self):
        line = self.file.readline()
        if not line:
            raise RuntimeError('QMP closed')
        self.log.write(line.decode()); self.log.flush()
        return json.loads(line)

    def call(self, command):
        self.file.write((json.dumps({'execute': command})+'\n').encode())
        while True:
            reply = self.read()
            if 'error' in reply:
                raise RuntimeError(reply)
            if 'return' in reply:
                return reply['return']

    def close(self):
        self.file.close(); self.socket.close()


def pci_ids(value):
    found = set()
    if isinstance(value, dict):
        if isinstance(value.get('id'), dict):
            found.add((value['id'].get('vendor'), value['id'].get('device')))
        for child in value.values():
            found.update(pci_ids(child))
    elif isinstance(value, list):
        for child in value:
            found.update(pci_ids(child))
    return found


def vm(directory, seconds, esp=None):
    import shutil
    directory.mkdir()
    shutil.copyfile('/usr/share/edk2/x64/OVMF_VARS.4m.fd', directory/'VARS.fd')
    # A short socket path avoids AF_UNIX's 108-byte limit.
    qmp_path = Path(f'/run/aluminos-vfio-{os.getpid()}.sock')
    args = ['/usr/bin/qemu-system-x86_64', '-machine', 'q35', '-accel', 'kvm', '-cpu', 'host',
            '-m', '1024', '-smp', '2', '-display', 'none', '-nic', 'none', '-S',
            '-drive', 'if=pflash,format=raw,readonly=on,file=/usr/share/edk2/x64/OVMF_CODE.4m.fd',
            '-drive', f'if=pflash,format=raw,file={directory}/VARS.fd',
            '-device', 'pcie-root-port,id=gpuport,bus=pcie.0,addr=0x2,chassis=1',
            '-device', f'vfio-pci,host={GPU},bus=gpuport,addr=0x0,multifunction=on,rombar=0',
            '-device', f'vfio-pci,host={AUDIO},bus=gpuport,addr=0x0.1',
            '-qmp', f'unix:{qmp_path},server=on,wait=off',
            '-serial', f'file:{directory}/serial.log', '-monitor', 'none']
    if esp is not None:
        args += ['-drive', f'if=none,id=esp,format=raw,readonly=on,file=fat:ro:{esp}',
                 '-device', 'virtio-blk-pci,drive=esp']
    (directory/'command.json').write_text(json.dumps(args, indent=2))
    qmp = None
    with (directory/'qemu.stderr.log').open('w') as err, (directory/'qmp.jsonl').open('w') as log:
        proc = subprocess.Popen(args, stdout=err, stderr=err)
        try:
            deadline = time.monotonic()+15
            while not qmp_path.exists():
                if proc.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError(f'QEMU did not open QMP; see {directory}')
                time.sleep(.1)
            qmp = QMP(qmp_path, log)
            qmp.call('cont')
            deadline = time.monotonic()+seconds
            while time.monotonic() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError('QEMU exited prematurely')
                time.sleep(.2)
            devices = qmp.call('query-pci')
            if not {(0x10de, 0x2531), (0x10de, 0x228e)} <= pci_ids(devices):
                raise RuntimeError('Guest PCI bus missing A2000/audio after firmware startup')
            status = qmp.call('query-status')
            if not status.get('running'):
                raise RuntimeError(f'VM not running: {status}')
            qmp.call('quit')
            proc.wait(timeout=10)
            if proc.returncode != 0:
                raise RuntimeError(f'QEMU exit {proc.returncode}')
        finally:
            if qmp:
                qmp.close()
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    proc.kill(); proc.wait()
            qmp_path.unlink(missing_ok=True)


def run_cycle(directory, seconds, esp=None):
    outcome = {'success': False, 'kind': 'vfio-assignment-only'}
    try:
        vm(directory, seconds, esp)
        require_reserved(preflight())
        outcome['success'] = True
    except Exception as error:
        outcome['error'] = str(error)
        raise
    finally:
        directory.mkdir(exist_ok=True)
        (directory/'outcome.json').write_text(json.dumps(outcome, indent=2))
        (directory/'diagnostic-outcome.txt').write_text(
            'PCI assignment and VM lifecycle only; no GPU rendering, VRAM test or AluminOS host validators.\n')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--seconds', type=int, default=15)
    p.add_argument('--esp', type=Path, help='existing x86 AluminOS FAT directory; omitted = firmware diagnostic')
    p.add_argument('--reserve', action='store_true', help='persistently reserve A2000 on this host')
    opts = p.parse_args()
    if opts.esp is not None:
        opts.esp = opts.esp.resolve(strict=True)
        if ',' in str(opts.esp) or not (opts.esp/'EFI/BOOT/BOOTX64.EFI').is_file():
            p.error('ESP must contain EFI/BOOT/BOOTX64.EFI and no comma in its path')
    if not 1 <= opts.seconds <= 300:
        p.error('seconds must be 1..300 per cycle')
    if os.geteuid() != 0:
        p.error('run via sudo')
    root = Path(__file__).resolve().parents[1]
    out = root/'target/xtask/logs'/f'run-{time.time_ns()}-{os.getpid()}'
    out.mkdir(parents=True)
    print(f'Invocation: {out}', flush=True)
    (out/'requested-command.json').write_text(json.dumps({'action': 'vfio-setup' if opts.reserve else 'vfio',
        'kind': 'assignment-only', 'seconds_per_cycle': opts.seconds,
        'esp': str(opts.esp) if opts.esp else None}))
    result = {'kind': 'vfio-assignment-only', 'gpu_rendering_tested': False, 'cycles': 0, 'passed': False}
    def interrupted(signum, frame):
        raise RuntimeError(f'interrupted by signal {signum}')
    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, interrupted)
    with open('/run/lock/aluminos-vfio.lock', 'w') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        try:
            state = preflight()
            (out/'host-state.json').write_text(json.dumps(state, indent=2))
            if opts.reserve:
                reserve(state)
                result['kind'] = 'vfio-host-reservation'
                result['passed'] = True
                return
            require_reserved(state)
            def checks():
                for i in range(2):
                    directory = out/f'cycle-{i+1}'
                    run_cycle(directory, opts.seconds, opts.esp)
                    result['cycles'] += 1
            checks()
            result['passed'] = True
        except Exception as e:
            result['error'] = str(e)
            raise
        finally:
            (out/'outcome.json').write_text(json.dumps(result, indent=2))
            with (out/'dmesg-after.txt').open('w') as f:
                subprocess.run(['dmesg'], stdout=f)
            print(json.dumps(result), flush=True)


if __name__ == '__main__':
    main()
