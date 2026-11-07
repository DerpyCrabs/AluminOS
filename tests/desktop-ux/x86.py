#!/usr/bin/env python3
"""Headless x86 KVM session adapter for the shared desktop UX workload.

Run on the explicitly provisioned remote host. There is no GTK, host input,
personal display, system QEMU replacement or installed-library modification.
"""
import argparse
import importlib.util
import json
import os
import platform
import re
import socket
import subprocess
import time
from pathlib import Path

_spec = importlib.util.spec_from_file_location('ux_x86_provision', Path(__file__).with_name('provision_x86.py'))
_provision = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_provision)
KVM_CPU = 'host,migratable=off,invtsc=on,vmware-cpuid-freq=on,tsc-deadline=on,enforce'


def require_mind_lane():
    # This baseline's x86 execution belongs only to the explicitly assigned host.
    # Keeping this guard at the process boundary prevents a local/Spark fallback.
    checkout = Path(__file__).resolve().parents[2].name
    owned = checkout in ('AluminOS-mind', 'AluminOS-build') or re.fullmatch(r'AluminOS-platform-20261031-[0-9a-f]{8}', checkout)
    if socket.gethostname() != 'lunarempire' or platform.machine() != 'x86_64' or not owned:
        raise RuntimeError('x86 UX execution requires mind and an assigned isolated checkout')


def record(path, value):
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + '\n')


def environment(runtime=None):
    result = dict(os.environ, PYTHONDONTWRITEBYTECODE='1', LC_ALL='C')
    for key in ('DISPLAY', 'WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS', 'LD_LIBRARY_PATH',
                'LD_PRELOAD', 'LD_AUDIT', 'QEMU_AUDIO_DRV', 'QEMU_MODULE_DIR', 'XAUTHORITY',
                'XDG_RUNTIME_DIR', 'PULSE_SERVER', 'PIPEWIRE_REMOTE', 'DBUS_STARTER_ADDRESS'):
        result.pop(key, None)
    if runtime is not None:
        result['XDG_RUNTIME_DIR'] = str(runtime)
    return result


def command_prefix(bundle):
    bundle = Path(bundle).resolve()
    manifest = _provision.verify(bundle)
    return [str(bundle / manifest['interpreter']), '--inhibit-cache', '--library-path', str(bundle / 'lib'),
            str(bundle / 'bin/qemu-system-x86_64'), '-boot', 'menu=on,splash-time=0']


class Qmp:
    def __init__(self, path, log):
        self.socket = socket.socket(socket.AF_UNIX)
        self.socket.settimeout(10)
        self.socket.connect(str(path))
        self.stream = self.socket.makefile('rwb')
        self.log = Path(log)
        self.seq = 0
        self.receive()
        self.call('qmp_capabilities')

    def write_log(self, value):
        with self.log.open('a') as log:
            log.write(json.dumps(dict(value, monotonic_ns=time.monotonic_ns(), wall_ns=time.time_ns())) + '\n')

    def receive(self):
        line = self.stream.readline()
        if not line:
            raise RuntimeError('owned QMP disconnected')
        value = json.loads(line)
        self.write_log({'received': value})
        return value

    def call(self, name, arguments=None):
        self.seq += 1
        request = {'execute': name, 'arguments': arguments or {}, 'id': self.seq}
        self.write_log({'sent': request})
        self.stream.write(json.dumps(request).encode() + b'\n')
        self.stream.flush()
        while True:
            value = self.receive()
            if value.get('id') == self.seq:
                if 'error' in value:
                    raise RuntimeError(value)
                return value['return']

    def close(self):
        try:
            self.stream.close()
        except OSError:
            # A dead guest can leave a buffered command to a closed socket.
            # Teardown must still release the socket and owned VM resources.
            pass
        finally:
            self.socket.close()


def build_command(bundle, run, fat, width, height, memory_mib=8192, cpus=4):
    if type(cpus) is not int or not 2 <= cpus <= 64:
        raise ValueError("virtual CPU count must be between 2 and 64")
    bundle, run, fat = map(lambda p: Path(p).resolve(), (bundle, run, fat))
    for dimension in (width, height):
        if dimension < 1 or dimension > 0xffffffff:
            raise ValueError('invalid virtio GPU geometry')
    return command_prefix(bundle) + [
        '-machine', 'pc-q35-8.2,acpi=on', '-accel', 'kvm', '-cpu', KVM_CPU,
        '-device', 'isa-debug-exit,iobase=0xf4,iosize=0x04', '-m', str(memory_mib) + 'M', '-smp', str(cpus),
        '-display', 'none', '-monitor', 'none', '-nic', 'none', '-no-reboot', '-S',
        '-drive', f'if=pflash,format=raw,readonly=on,file={bundle}/firmware/CODE.fd',
        '-drive', f'if=pflash,format=raw,file={run}/VARS.fd',
        '-drive', f'if=none,id=esp,format=raw,readonly=on,file=fat:ro:{fat}',
        '-device', 'virtio-blk-pci,drive=esp',
        '-device', f'virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off,xres={width},yres={height}',
        '-vga', 'none', '-device', 'virtio-keyboard-pci,disable-legacy=on,disable-modern=off',
        '-device', 'virtio-tablet-pci,disable-legacy=on,disable-modern=off',
        '-audiodev', f'wav,id=audio0,path={run}/audio.wav',
        '-device', 'virtio-sound-pci,streams=1,audiodev=audio0,disable-legacy=on,disable-modern=off',
        '-netdev', 'user,id=net0', '-device', 'virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=',
        '-L', str(bundle / 'roms'), '-qmp', f'unix:{run}/qmp.sock,server=on,wait=off',
        '-vnc', f'unix:{run}/vnc.sock', '-name', 'AluminOS mind isolated UX',
    ] + (run / 'uart.args').read_text().splitlines()


class Session:
    def __init__(self, bundle, run, fat, width, height, requests_log=None, uart_helper=None, cpus=4):
        import shutil
        require_mind_lane()
        self.run, self.bundle = Path(run).resolve(), Path(bundle).resolve()
        self.run.mkdir(parents=True, exist_ok=False)
        runtime = self.run / 'runtime'
        runtime.mkdir(mode=0o700)
        self.environment = environment(runtime)
        self.qmp = self.process = None
        self.display_peer = None
        self.files = []
        self._closed = False
        self.requests_log = Path(requests_log) if requests_log else self.run / 'https/requests.log'
        self.configuration = {'target': 'x86_64', 'run': str(self.run), 'qmp': str(self.run / 'qmp.sock'),
                              'serial': str(self.run / 'serial.log'), 'http_log': str(self.requests_log)}
        self.started_ns = time.monotonic_ns()
        if len(str(self.run / 'qmp.sock').encode()) >= 108 or len(str(self.run / 'vnc.sock').encode()) >= 108:
            raise ValueError('owned Unix socket path exceeds host AF_UNIX representation')
        shutil.copyfile(self.bundle / 'firmware/VARS.fd', self.run / 'VARS.fd')
        (self.run / 'VARS.fd').chmod(0o600)
        helper = Path(uart_helper) if uart_helper else self.bundle / 'provenance/board/qemu-q35/spcr.py'
        subprocess.run(['python3', '-B', str(helper), str(self.run)], check=True, env=self.environment)
        argv = build_command(self.bundle, self.run, fat, width, height, cpus=cpus)
        record(self.run / 'argv.json', argv)
        record(self.run / 'launch.json', {'host': socket.gethostname(), 'width': width, 'height': height,
               'pixel_mapping': 'guest scanout pixels to QMP PPM pixels, no host compositor or scaling',
               'input': 'QMP absolute 0..32767 tablet reports', 'guest_ack': 'unavailable in ordinary diagnostic-light profile',
               'monotonic_ns': self.started_ns, 'wall_ns': time.time_ns(), 'cpu': KVM_CPU,
               'firmware_code_sha256': _provision.sha(self.bundle / 'firmware/CODE.fd'),
               'pristine_vars_sha256': _provision.sha(self.bundle / 'firmware/VARS.fd'),
               'boot_time_sha256': _provision.sha(Path(fat) / 'boot-time'),
               'boot_time_epoch': int.from_bytes((Path(fat) / 'boot-time').read_bytes(), 'little'),
               'qemu_sha256': _provision.sha(self.bundle / 'bin/qemu-system-x86_64'),
               'bundle_manifest_sha256': _provision.sha(self.bundle / 'manifest.json'),
               'adapter_sha256': _provision.sha(__file__),
               'provision_verifier_sha256': _provision.sha(Path(__file__).with_name('provision_x86.py')),
               'endpoint_claim': {'qmp': str(self.run / 'qmp.sock'), 'vnc': str(self.run / 'vnc.sock'), 'tcp_display_ports': []}})
        try:
            self.files = [(self.run / name).open('wb') for name in ('serial.log', 'stderr.log')]
            self.process = subprocess.Popen(argv, cwd=self.run, env=self.environment, stdout=self.files[0], stderr=self.files[1], start_new_session=True)
            record(self.run / 'process.json', {'pid': self.process.pid, 'start_time_ticks': Path(f'/proc/{self.process.pid}/stat').read_text().split()[21],
                   'cwd': str(self.run), 'argv': argv})
            deadline = time.monotonic() + 15
            while not (self.run / 'qmp.sock').exists():
                if not self.alive() or time.monotonic() >= deadline:
                    raise RuntimeError('own QEMU startup failed: ' + (self.run / 'stderr.log').read_text())
                time.sleep(.02)
            self.qmp = Qmp(self.run / 'qmp.sock', self.run / 'qmp.jsonl')
            kvm = self.call('query-kvm')
            if not kvm.get('enabled'):
                raise RuntimeError('x86 baseline requires real KVM')
            record(self.run / 'qmp-preflight.json', {'kvm': kvm, 'status': self.call('query-status'),
                   'mice': self.call('query-mice'), 'cpus': self.call('query-cpus-fast'),
                   'pci': self.call('query-pci'), 'chardev': self.call('query-chardev')})
            self.call('cont')
        except BaseException:
            self.close()
            raise

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def call(self, name, arguments=None):
        return self.qmp.call(name, arguments)

    def diagnostic_state(self, name):
        """Preserve guest execution state before an owned failed VM is retired."""
        output = self.run / 'failure-state.json'
        if output.exists(): return
        state = {'action': name, 'monotonic_ns': time.monotonic_ns()}
        stopped = False
        try:
            self.call('stop'); stopped = True
            state['cpus'] = []
            for cpu in self.call('query-cpus-fast'):
                index = cpu['cpu-index']
                registers = self.call('human-monitor-command',
                    {'command-line': 'info registers', 'cpu-index': index})
                match = re.search(r'\bRSP=([0-9a-fA-F]+)', registers)
                snapshot = {'index': index, 'registers': registers}
                if match:
                    snapshot['stack'] = self.call('human-monitor-command',
                        {'command-line': f'x /192gx 0x{match[1]}', 'cpu-index': index})
                state['cpus'].append(snapshot)
            if state['cpus']:
                state.update({key: state['cpus'][0][key] for key in ('registers', 'stack')
                    if key in state['cpus'][0]})
            self.capture('failure-scanout')
        except Exception as error:
            state['error'] = f'{type(error).__name__}: {error}'
        finally:
            if stopped:
                try: self.call('cont')
                except Exception as error: state['resume_error'] = str(error)
            record(output, state)

    def serial(self):
        return (self.run / 'serial.log').read_text(errors='replace')

    def requests(self):
        return self.requests_log.read_text(errors='replace') if self.requests_log.exists() else ''

    def capture(self, name='scanout'):
        name = Path(name)
        output = (name if name.is_absolute() else self.run / name).with_suffix('.ppm').resolve()
        if not output.is_relative_to(self.run):
            raise ValueError('capture must remain inside this owned run')
        output.parent.mkdir(parents=True, exist_ok=True)
        self.call('screendump', {'filename': str(output), 'format': 'ppm'})
        return output

    def alive(self):
        return self.process is not None and self.process.poll() is None

    @staticmethod
    def monotonic_ns():
        return time.monotonic_ns()

    def close(self):
        if self._closed:
            return
        self._closed = True
        result = {'qmp_quit_ack': False, 'terminated': False}
        if self.qmp is not None:
            if self.alive():
                try:
                    self.call('quit')
                    result['qmp_quit_ack'] = True
                except (OSError, RuntimeError, ValueError):
                    pass
            self.qmp.close()
            self.qmp = None
        if self.process is not None:
            if self.alive():
                try:
                    self.process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    self.process.terminate()
                    result['terminated'] = True
                    try:
                        self.process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        self.process.kill()
                        self.process.wait()
            result['exit_code'] = self.process.returncode
            result['pid_gone'] = not Path(f'/proc/{self.process.pid}').exists()
        if self.display_peer is not None:
            self.display_peer.close()
            self.display_peer = None
        for stream in self.files:
            stream.close()
        self.files = []
        if self.run.exists():
            record(self.run / 'cleanup.json', result)


def preflight(bundle, output, kvm=False):
    """Remote host/tool preflight; optional paused firmware-only KVM process."""
    require_mind_lane()
    output, bundle = Path(output).resolve(), Path(bundle).resolve()
    output.mkdir(parents=True, exist_ok=False)
    runtime = output / 'runtime'
    runtime.mkdir(mode=0o700)
    env = environment(runtime)
    prefix = command_prefix(bundle)
    result = {'hostname': socket.gethostname(), 'platform': platform.platform(), 'machine': platform.machine(),
              'kvm_access': os.access('/dev/kvm', os.R_OK | os.W_OK), 'cpuinfo': Path('/proc/cpuinfo').read_text(),
              'meminfo': Path('/proc/meminfo').read_text(), 'wall_ns': time.time_ns(), 'monotonic_ns': time.monotonic_ns(),
              'clocksource': Path('/sys/devices/system/clocksource/clocksource0/current_clocksource').read_text().strip(),
              'qemu_sha256': _provision.sha(bundle / 'bin/qemu-system-x86_64'),
              'bundle_manifest_sha256': _provision.sha(bundle / 'manifest.json'),
              'no_personal_display_environment': all(key not in env for key in ('DISPLAY', 'WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS')),
              'cpu': KVM_CPU, 'qemu_modules': False}
    for name, suffix in (('version', ['--version']), ('loader', ['--version'])):
        command = prefix + suffix if name == 'version' else [prefix[0], '--list', '--inhibit-cache', '--library-path', str(bundle / 'lib'), str(bundle / 'bin/qemu-system-x86_64')]
        run = subprocess.run(command, env=env, text=True, capture_output=True, check=True)
        (output / (name + '.txt')).write_text(run.stdout + run.stderr)
        if name == 'loader':
            import re
            paths = re.findall(r'=> (\S+)', run.stdout)
            if not paths or any(not Path(path).is_relative_to(bundle / 'lib') for path in paths):
                raise RuntimeError('private ELF loader resolved an installed shared library')
            result['private_resolved_library_count'] = len(paths)
    if kvm:
        process = peer = None
        qmp = output / 'qmp.sock'
        argv = prefix + ['-machine', 'pc-q35-8.2,acpi=on', '-accel', 'kvm', '-cpu', KVM_CPU,
                          '-nodefaults', '-m', '128M', '-smp', '4', '-display', 'none', '-monitor', 'none', '-S',
                          '-L', str(bundle / 'roms'), '-qmp', f'unix:{qmp},server=on,wait=off']
        record(output / 'argv.json', argv)
        try:
            with (output / 'stdout.log').open('wb') as out, (output / 'stderr.log').open('wb') as err:
                process = subprocess.Popen(argv, cwd=output, env=env, stdout=out, stderr=err, start_new_session=True)
                deadline = time.monotonic() + 10
                while not qmp.exists():
                    if process.poll() is not None or time.monotonic() >= deadline:
                        raise RuntimeError((output / 'stderr.log').read_text())
                    time.sleep(.02)
                peer = Qmp(qmp, output / 'qmp.jsonl')
                result['query_kvm'] = peer.call('query-kvm')
                result['query_status'] = peer.call('query-status')
                result['cpu_expansion'] = peer.call('query-cpu-model-expansion', {'type': 'full', 'model': {'name': 'host', 'props': {'migratable': False, 'invtsc': True, 'vmware-cpuid-freq': True, 'tsc-deadline': True}}})
                result['cpus'] = peer.call('query-cpus-fast')
                if not result['query_kvm'].get('enabled'):
                    raise RuntimeError('accepted QEMU did not enable KVM')
                result['qmp_quit_ack'] = peer.call('quit') == {}
                process.wait(timeout=10)
                result['exit_code'] = process.returncode
                result['pid_gone'] = not Path(f'/proc/{process.pid}').exists()
        finally:
            if peer:
                peer.close()
            if process and process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
    record(output / 'preflight.json', result)
    return result


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bundle', type=Path, required=True)
    parser.add_argument('--preflight', type=Path, required=True)
    parser.add_argument('--kvm', action='store_true', help='paused CPU/KVM qualification only, no OS image')
    args = parser.parse_args()
    result = preflight(args.bundle, args.preflight, args.kvm)
    print(json.dumps({key: result[key] for key in ('hostname', 'clocksource', 'qemu_sha256', 'kvm_access')}))
