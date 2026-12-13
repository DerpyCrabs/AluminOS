#!/usr/bin/env python3
"""Opt-in Mind A2000 assignment diagnostic; GPU stays reserved for VFIO."""
from contextlib import ExitStack, contextmanager
import argparse
import fcntl
import json
import os
from pathlib import Path
from runtime_diagnostics import SMP_ROOT_DIAGNOSTICS, SMP_HTTP_DIAGNOSTICS, PROGRAM_STEPS, ProgramQualification, block_arguments, verify_block, BROWSER_DIAGNOSTICS, NVIDIA_DIAGNOSTICS, MESA_DIAGNOSTICS, MEMORY_DIAGNOSTICS, TERMINAL_DIAGNOSTICS, verify_restart, verify_terminal
import signal
import socket
import subprocess
import time
import hashlib
import secrets
import tempfile
import re
import sys

sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'toolchains/vkquake'))
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'xtask'))
from qemu_affinity import apply as apply_affinity, verify as verify_affinity
from qemu_affinity import normalize_scheduler, verify_scheduler

from machine_config import NVIDIA_GPU as GPU, NVIDIA_AUDIO as AUDIO
PCI = Path('/sys/bus/pci/devices')
_MIND_QEMU_BUNDLE = Path('/home/crab/Projects/AluminOS-mind/target/qemu-bundle')
if (_MIND_QEMU_BUNDLE/'bin/qemu-system-x86_64').is_file():
    BROWSER_CODE = _MIND_QEMU_BUNDLE/'firmware/CODE.fd'
    BROWSER_QEMU = _MIND_QEMU_BUNDLE/'bin/qemu-system-x86_64'
    BROWSER_SLIRP = _MIND_QEMU_BUNDLE/'lib/libslirp.so.0'
    BROWSER_ROMS = _MIND_QEMU_BUNDLE/'roms'
else:
    BROWSER_CODE = Path('/usr/share/edk2/x64/OVMF_CODE.4m.fd')
    BROWSER_QEMU = Path('/usr/bin/qemu-system-x86_64')
    BROWSER_SLIRP = Path('/usr/lib/libslirp.so.0')
    BROWSER_ROMS = Path('/usr/share/qemu')


BROWSER_ENGINE_LINE = re.compile(
    r'^AluminOS: current-browser engine=([0-9a-f]{40}) network=kernel presentation=(cpu|gpu) web-owner=dedicated\r?$',
    re.MULTILINE,
)


def browser_engine_revision(serial, root):
    lock = (root / 'toolchains/cxx/current/source.lock').read_text().split()
    revision = lock[2].rsplit('/', 1)[-1]
    matches = BROWSER_ENGINE_LINE.findall(serial)
    if len(matches) != 1 or matches[0][0] != revision:
        raise ValueError('guest did not confirm the pinned browser engine revision')
    return revision


class SerialChronology:
    """Bounded first host observations; timestamps include polling latency."""
    MARKERS = (
        ('firmware-boot', 'BdsDxe: starting Boot'),
        ('kernel-entry', 'AluminOS: BOOT-STATE v1'),
        ('kernel-takeover', 'AluminOS: OWNED-MEMORY '),
        ('kernel-runtime', 'AluminOS: RUNTIME '),
        ('boot-host-installed', 'AluminOS: boot-startup stage=host-installed '),
        ('boot-interpreter-ready', 'AluminOS: boot-startup stage=interpreter-ready '),
        ('boot-roots-ready', 'AluminOS: boot-startup stage=roots-ready '),
        ('boot-pci-inventory-ready', 'AluminOS: boot-startup stage=pci-inventory-ready '),
        ('boot-graphics-probed', 'AluminOS: boot-startup stage=graphics-probed '),
        ('boot-nvidia-ready', 'AluminOS: boot-startup stage=nvidia-ready '),
        ('boot-input-ready', 'AluminOS: boot-startup stage=input-ready '),
        ('boot-network-ready', 'AluminOS: boot-startup stage=network-ready '),
        ('boot-block-ready', 'AluminOS: boot-startup stage=block-ready '),
        ('native-relocations', 'AluminOS: native-startup stage=relocations'),
        ('smp-online', 'AluminOS: SMP ONLINE '),
        ('native-tls', 'AluminOS: native-startup stage=publish-tls'),
        ('native-constructors', 'AluminOS: native-startup stage=constructors'),
        ('application-devices', 'AluminOS: native-application devices=ready'),
        ('native-entry', 'AluminOS: native-startup stage=entry'),
        ('game-entry', 'AluminOS: vkQuake native entry '),
        ('game-pipelines', 'Creating pipelines'),
        ('game-initialized', '========= Quake Initialized ========='),
        ('game-config', 'execing quake.rc'),
        ('timedemo-complete', 'timedemo-timing-end'),
        ('application-shutdown', 'AluminOS: native-application shutdown=verified'),
        ('filesystem-retirement', 'AluminOS: EXT4 workload '),
        ('guest-complete', 'AluminOS: TEST PASS'),
    )

    def __init__(self, directory):
        self.directory = directory
        self.started = time.monotonic_ns()
        self.seen = set()

    def mark(self, event, **details):
        if event in self.seen: return
        self.seen.add(event)
        now = time.monotonic_ns()
        record = dict(event=event, monotonic_ns=now, elapsed_ns=now-self.started,
                      unix_ns=time.time_ns(), observation='first-host-observation', **details)
        with (self.directory/'serial-events.jsonl').open('a') as stream:
            stream.write(json.dumps(record)+'\n')

    def observe(self, serial):
        # Retain original serial text and emit each known milestone at most once.
        matches = []
        for event, marker in self.MARKERS:
            if event not in self.seen:
                position = serial.find(marker)
                if position >= 0:
                    matches.append((position, event, {}))
        if 'browser-engine' not in self.seen:
            match = BROWSER_ENGINE_LINE.search(serial)
            if match:
                matches.append((match.start(), 'browser-engine', {
                    'revision': match[1], 'presentation': match[2],
                }))
        for _, event, details in sorted(matches):
            self.mark(event, **details)
        return serial

    def read(self):
        return self.observe((self.directory/'serial.log').read_text(errors='replace'))


def capture_failure_stacks(qmp, failure, cpu=0):
    # HMP does not expose $rsp/$rbp on every QEMU build. Use the numeric
    # addresses from the same CPU's register snapshot, as the desktop runner does.
    registers = failure.get('human-monitor-command')
    if not isinstance(registers, str):
        registers = ""
    for register in ('rsp', 'rbp'):
        match = re.search(r'\b' + register.upper() + r'=([0-9a-fA-F]+)\b', registers)
        if not match:
            continue
        try:
            failure['stack-' + register] = qmp.call('human-monitor-command',
                {'command-line': 'x /192gx 0x' + match[1], 'cpu-index': cpu})
        except Exception as error:
            failure['stack-' + register] = {'error': str(error)}
    cpus = failure.get('query-cpus-fast')
    if cpu == 0 and isinstance(cpus, list):
        secondary = failure['secondary-cpus'] = {}
        for record in cpus:
            index = record.get('cpu-index')
            if type(index) is not int or not 0 < index < 64 or str(index) in secondary:
                continue
            state = secondary[str(index)] = {}
            try:
                state['human-monitor-command'] = qmp.call('human-monitor-command',
                    {'command-line': 'info registers', 'cpu-index': index})
            except Exception as error:
                state['human-monitor-command'] = {'error': str(error)}
            capture_failure_stacks(qmp, state, index)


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
        self.deleted_devices = set()
        self.read()
        self.call('qmp_capabilities')

    def read(self):
        line = self.file.readline()
        if not line:
            raise EOFError('QMP closed')
        self.log.write(line.decode()); self.log.flush()
        return json.loads(line)

    def call(self, command, arguments=None):
        begin = time.monotonic_ns()
        success = False
        try:
            result = self.exchange(command, arguments)
            success = True
            return result
        finally:
            self.log.write(json.dumps({'host_call': {'command': command,
                'begin_ns': begin, 'end_ns': time.monotonic_ns(), 'success': success}})+'\n')
            self.log.flush()

    def exchange(self, command, arguments=None):
        if command == 'device_del':
            self.deleted_devices.discard(arguments['id'])
        request = {'execute': command}
        if arguments is not None:
            request['arguments'] = arguments
        self.file.write((json.dumps(request)+'\n').encode())
        while True:
            reply = self.read()
            if reply.get('event') == 'DEVICE_DELETED':
                self.deleted_devices.add(reply.get('data', {}).get('device'))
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


def validate_dma_environment(state):
    if (state['group_type'] not in ('DMA', 'DMA-FQ') or state['unsafe_interrupts'] != 'N'
            or state['noiommu'] != 'disabled' or not state['iommu']):
        raise RuntimeError(f'Unadmitted VFIO DMA environment: {state}')


def dma_environment():
    import gzip
    import intel_gpu_fixture
    intel = intel_gpu_fixture.enabled()
    device = intel_gpu_fixture.ownership.PCI if intel else PCI/GPU
    group = (device/'iommu_group').resolve(strict=True)
    unsafe = Path('/sys/module/vfio/parameters/enable_unsafe_noiommu_mode')
    if unsafe.exists():
        noiommu = 'disabled' if unsafe.read_text().strip() == 'N' else 'enabled'
    else:
        config = gzip.decompress(Path('/proc/config.gz').read_bytes()).decode()
        noiommu = 'disabled' if '# CONFIG_VFIO_NOIOMMU is not set' in config.splitlines() else 'unknown'
    state = {'group_type': (group/'type').read_text().strip(),
             'unsafe_interrupts': Path('/sys/module/vfio_iommu_type1/parameters/allow_unsafe_interrupts').read_text().strip(),
             'noiommu': noiommu, 'iommu': str((device/'iommu').resolve(strict=True))}
    if intel:
        ownership = intel_gpu_fixture.ownership
        ownership.check_live_identity(device)
        if ownership.driver() != 'vfio-pci' or sorted(p.name for p in (group/'devices').iterdir()) != [ownership.DEVICE]:
            raise RuntimeError('Intel GPU assignment changed')
        ownership.validate_dma(dict(state, default_domain=state['group_type']))
    else:
        validate_dma_environment(state)
    return state


APPLICATION_MODULE = ('    module_path: boot():/application-request\n'
                      '    module_string: aluminos-application-v1\n')

def stage_application_request(esp, application):
    """Runtime selection in the owned launch copy; kernel and libraries stay fixed."""
    if application not in ('browser', 'vkquake','intel-offscreen'):
        raise ValueError('unknown system application')
    config = esp/'limine.conf'
    text = config.read_text()
    request = esp/'application-request'
    if request.exists() or 'aluminos-application-v1' in text or 'application-request' in text:
        raise ValueError('application request already installed')
    request.write_bytes((application+'\n').encode())
    config.write_text(text+APPLICATION_MODULE)



DIAGNOSTIC_MODULE = ('    module_path: boot():/diagnostic-request\n'
                     '    module_string: aluminos-diagnostic-v1\n')

def diagnostic_request():
    value = os.environ.get('ALUMINOS_DIAGNOSTIC')
    if value is not None and value not in BROWSER_DIAGNOSTICS:
        raise ValueError('unknown runtime diagnostic')
    return value

def stage_diagnostic(esp, application, diagnostic):
    if diagnostic is None:
        return
    if application != 'browser' or diagnostic not in BROWSER_DIAGNOSTICS:
        raise ValueError('unsupported application diagnostic')
    config = esp/'limine.conf'
    request = esp/'diagnostic-request'
    text = config.read_text()
    if request.exists() or 'aluminos-diagnostic-v1' in text:
        raise ValueError('duplicate diagnostic request')
    request.write_text(diagnostic+'\n')
    config.write_text(text+DIAGNOSTIC_MODULE)

def measure_static_desktop(read_serial, deadline, directory):
    pattern = re.compile(r'^.*graphics-idle seq=(\d+) ns=(\d+) submits=(\d+) flips=(\d+)$', re.M)
    def records():
        text = read_serial()
        return pattern.findall(text[:text.rfind('\n')+1])
    initial = records()
    previous = int(initial[-1][0]) if initial else 0
    start = None
    while time.monotonic() < deadline:
        for record in records():
            seq, ns, submits, flips = map(int, record)
            if seq <= previous:
                continue
            if previous and seq != previous + 1:
                raise RuntimeError('missing graphics idle snapshot')
            previous = seq
            if start is None:
                if not submits or not flips:
                    continue
                start = ns, submits, flips
            elapsed = ns - start[0]
            delta = dict(elapsed_ns=elapsed, gpu_submits=submits-start[1], page_flips=flips-start[2])
            if submits != start[1] or flips != start[2] or elapsed >= 60_000_000_000:
                (directory/'static-desktop.json').write_text(json.dumps(delta,indent=2))
                if submits != start[1] or flips != start[2]:
                    raise RuntimeError(f'static desktop issued graphics work: {delta}')
                return
        time.sleep(.2)
    raise RuntimeError('no complete 60-second graphics idle interval before timeout')

def validate_diagnostic(serial, diagnostic, fixture=None):
    if diagnostic == 'threads':
        receipts = [line for line in serial.splitlines() if line.startswith('AluminOS: THREADS')]
        if receipts != ['AluminOS: THREADS threads=2 yields=2 parks=2 wakes=1 joins=2 reclaimed=4 tls=6 fp=6 restored=true']:
            raise ValueError('incomplete scheduler context-switch evidence')
    profile_evidence = {
        'derpbird-engine': (r'AluminOS: DerpBird content-blocker userscript userstyle IME PASS',),
        'deadline-trace': (r'DEADLINE-TRACE diagnostic=true valid=true phases=480 active=false callbacks=[1-9]\d*',),
        'audio': (r'AUDIO tone retired=24', r'AUDIO discard reopened=1 cycles=6', r'AUDIO rate=48000 channels=2 frames=11520 completed=24'),
        'worker-panic': (r'SMP-PTHREAD-PROBE PASS owner=0 children=4 homes=(?:1,2,3,1|1,2,1,2) tls=isolated mutex-turns=1024 condition-waits=[1-9]\d* joins=4',
                         r'SMP-WORKER-PANIC PASS home=2 caught=1 drops=1 peer=[13]-progress terminal=returned-to-pthread joins=4',
                         r'SMP-RESPONSE-CONSOLE PASS owner=0 peer=2 contended=true headers=retained'),
        'idle-counters': (r'native-idle version=1 seq=[0-9]+ ns=[0-9]+ overflow=false dropped=0',),
        'input-latency': (r'physical-input ns=\d+ events=', r'input-latency stage=paint-complete ns=\d+'),
        'page-load': (r'page-load-paint ns=\d+ count=[1-9]\d*',),
        'local-desktop': (r'shell-local-desktop root=Ok\(\(\)\)',),
        'shell-input': (r'physical-input ns=\d+ events=', r'input-dispatch command='),
    }
    for marker in profile_evidence.get(diagnostic, ()):
        if not re.search(marker, serial):
            raise ValueError(f'missing {diagnostic} evidence matching {marker}')
    if diagnostic == 'network':
        nonce = (fixture/'https-nonce').read_text().strip()
        if not re.fullmatch('[0-9a-f]{32}', nonce):
            raise ValueError('invalid HTTPS fixture nonce')
        prefix = 'AluminOS: HTTPS verified '
        receipts = [line for line in serial.splitlines() if line.startswith(prefix)]
        if receipts != [prefix+'host=aluminos.test path=/aluminos nonce='+nonce]:
            raise ValueError('missing or conflicting authenticated network response')
    if diagnostic == 'pass':
        lines = serial.splitlines()
        for marker in ('FRAMES allocate/write/release/reuse=ok', 'MAPPINGS add/reject/recover/readback=ok',
                       'OWNED-VA cycles=16 address-reuse=verified guards=inspected',
                       'OWNED-VIEWS guarded/ro/rw/unmap/reuse=ok', 'OWNED-VIEWS aligned=262144 bytes=12288 read/write/unmap/reuse=ok'):
            if lines.count('AluminOS: '+marker) != 1:
                raise ValueError('incomplete bootstrap diagnostic: '+marker)
        if sum(line.startswith('AluminOS: RUNTIME frequency=') and line.endswith(' roots=unchanged') for line in lines) != 1:
            raise ValueError('missing runtime timer and alias evidence')
    if diagnostic in ('primary-idle','primary-idle-legacy','primary-idle-activity'):
        import runpy
        oracle=runpy.run_path(str(Path(__file__).resolve().parents[1]/'tests/desktop-media/primary_idle_oracle.py'))
        oracle['probe'](serial,'legacy' if diagnostic=='primary-idle-legacy' else 'deadline',runtime=True)
        if diagnostic=='primary-idle-activity' and serial.splitlines().count('AluminOS: PRIMARY-IDLE activity=withheld')!=1:
            raise ValueError('activity policy failed to withhold idle')
    if diagnostic == 'smp-host':
        xtask = Path(__file__).resolve().parents[1] / 'target/debug/xtask'
        subprocess.run([xtask, 'verify-smp-host', os.uname().machine], input=serial, text=True, check=True)
    if diagnostic in MEMORY_DIAGNOSTICS:
        xtask = Path(__file__).resolve().parents[1] / 'target/debug/xtask'
        subprocess.run([xtask, 'verify-memory-diagnostic', os.uname().machine, diagnostic],
                       input=serial, text=True, check=True)
    if diagnostic == 'component-restart':
        verify_restart(serial)
    if diagnostic == 'compare-scanout' and not re.search(r'gpu-scanout shell=2 pixels=[1-9]\d* verified=1',serial):
        raise ValueError('scanout pixel verification missing')
    if diagnostic in ('memory-compare','mapping-benchmark'):
        marker='AluminOS: '+diagnostic.upper()+' PASS'
        if serial.splitlines().count(marker)!=1:
            raise ValueError('incomplete '+diagnostic+' diagnostic')
    if diagnostic == 'owner-ledger':
        expected = ['AluminOS: OWNER-LEDGER BEGIN v=1 live=64 vm=32',
                    'AluminOS: OWNER-LEDGER ANON PASS zero=true pinned=true reuse=63 exact=true',
                    'AluminOS: OWNER-LEDGER VM PASS mismatch-unpins=true protect=true exact=true',
                    'AluminOS: OWNER-LEDGER RESERVATION PASS exports=true holes=rejected zero=true preserved=true pins=retired exact=true',
                    'AluminOS: OWNER-LEDGER PASS']
        if [line for line in serial.splitlines() if line.startswith('AluminOS: OWNER-LEDGER')] != expected:
            raise ValueError('owner ledger diagnostic did not complete')

BROWSER_URL_MODULE = ('    module_path: boot():/browser-url\n'
                      '    module_string: aluminos-browser-url-v1\n')

def stage_browser_url(esp, url):
    payload=url.encode('utf-8')
    if (not 1 <= len(payload) <= 2048 or not url.startswith(('https://','http://'))
            or any(byte <= 32 or byte == 127 for byte in payload)):
        raise ValueError('invalid browser launch URL')
    config=esp/'limine.conf'
    text=config.read_text()
    if (esp/'browser-url').exists() or 'browser-url' in text:
        raise ValueError('browser URL already installed')
    (esp/'browser-url').write_bytes(payload)
    config.write_text(text+BROWSER_URL_MODULE)

def stage_control(esp, args, endpoint):
    from ipaddress import IPv4Address
    host, port = endpoint.rsplit(':', 1)
    port = int(port)
    if not 1 <= port <= 65535:
        raise ValueError('invalid journal port')
    address = IPv4Address(host)
    if address.is_loopback:
        address = IPv4Address('10.0.2.2')
    index = args.index('user,id=net0')
    args[index] += f',hostfwd=tcp:127.0.0.1:{port}-:{port}'
    peer = address.packed + port.to_bytes(2, 'big')
    (esp/'journal-peer').write_bytes(peer)
    key = esp/'journal-key'
    with os.fdopen(os.open(key, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), 'wb') as stream:
        stream.write(secrets.token_bytes(32))
        owner = Path(__file__).stat()
        os.fchown(stream.fileno(), owner.st_uid, owner.st_gid)
    with (esp/'limine.conf').open('a') as config:
        config.write(CONTROL_MODULES)
    return peer


CONTROL_MODULES = ''.join(f'    module_path: boot():/{name}\n    module_string: aluminos-{name}-v1\n'
                          for name in ('journal-peer', 'journal-key'))


SNTP_MODULE = '    module_path: boot():/sntp-server\n    module_string: aluminos-sntp-v1\n'

def stage_sntp(esp):
    peer = os.environ.get('ALUMINOS_SNTP_SERVER')
    if not peer:
        return None
    from ipaddress import IPv4Address
    address = IPv4Address(peer).packed
    if address[0] in (0, 127) or address[0] >= 224:
        raise ValueError('ALUMINOS_SNTP_SERVER requires a unicast IPv4 address')
    (esp/'sntp-server').write_bytes(address)
    with (esp/'limine.conf').open('a') as config:
        config.write(SNTP_MODULE)
    return address


def validate_native_esp(esp, root, browser=False, mesa=False, application=None, browser_url=None, read_diagnostic=False, network_selection="auto", nvme_request=None, control_peer=None, diagnostic=None, sntp=None, intel_vbt=None):
    """Closed system image with separately admitted optional Intel ownership."""
    network = browser or mesa
    import intel_gpu_fixture
    contract = (root/'board/qemu-q35'/('system-launch-contract.txt' if network else 'nvidia-launch-contract.txt')).read_bytes()
    if (esp/'launch-contract').read_bytes() != contract:
        raise RuntimeError('Native probe requires the exact NVIDIA launch contract')
    expected = ('timeout: 0\n\n/AluminOS\n    protocol: limine\n    path: boot():/kernel\n'
                f'    module_path: boot():/launch-contract\n    module_string: aluminos-launch-v{3 if network else 2}\n')
    files_expected = ['EFI/BOOT/BOOTX64.EFI', 'kernel', 'launch-contract', 'limine.conf']
    if network:
        if (esp/"LICENCE.iwlwifi_firmware").is_file():
            files_expected.append("LICENCE.iwlwifi_firmware")
        modules = [('boot-time','aluminos-time-v1'), ('https-root.der','aluminos-https-root-v1'),
                             ('https-nonce','aluminos-https-nonce-v1')]
        if browser: modules.append(('browser-resources.tar','aluminos-browser-resources-v1'))
        for name, marker in modules:
            expected += f'    module_path: boot():/{name}\n    module_string: {marker}\n'
            files_expected.append(name)
        expected += '    resolution: 1024x768x32\n'
    if application is not None:
        if not browser or application not in ('browser','vkquake','intel-offscreen'):
            raise RuntimeError('Unsupported system application request')
        if intel_vbt is not None:
            if (esp/'intel.vbt').read_bytes() != intel_vbt:
                raise RuntimeError('Intel VBT differs from the assigned device')
            expected += intel_gpu_fixture.WIRING_MODULE
            files_expected.append('intel.vbt')
        expected += APPLICATION_MODULE
        files_expected.append('application-request')
        if (esp/'application-request').read_bytes() != (application+'\n').encode():
            raise RuntimeError('Application request mismatch')
    if diagnostic is not None:
        if application != 'browser' or diagnostic not in BROWSER_DIAGNOSTICS:
            raise RuntimeError('invalid diagnostic request')
        expected += DIAGNOSTIC_MODULE
        files_expected.append('diagnostic-request')
        if (esp/'diagnostic-request').read_text() != diagnostic+'\n':
            raise RuntimeError('diagnostic request mismatch')
    if browser_url is not None:
        if application != 'browser':raise RuntimeError('URL requires browser application')
        expected += BROWSER_URL_MODULE
        files_expected.append('browser-url')
        if (esp/'browser-url').read_bytes() != browser_url.encode('utf-8'):
            raise RuntimeError('Browser URL request mismatch')
    if read_diagnostic:
        if application not in ('browser','vkquake','intel-offscreen'):raise RuntimeError('Read diagnostic requires system application')
        from ext4_read_diagnostic import MODULE
        expected += MODULE
        files_expected.append('ext4-read-diagnostic')
        if (esp/'ext4-read-diagnostic').read_bytes()!=b'pattern-v1\n':raise RuntimeError('Read diagnostic request mismatch')
    if network_selection!='auto':
        import usb_input
        if network_selection not in ('cdc','rndis') or application is None:raise RuntimeError('Invalid USB network selection')
        expected += usb_input.NETWORK_MODULE
        files_expected.append('usb-network-selection')
        if (esp/'usb-network-selection').read_bytes()!=(network_selection+'\n').encode():
            raise RuntimeError('USB network selection mismatch')
    if nvme_request is not None:
        import nvme_fixture
        if application not in ('browser','vkquake','intel-offscreen') or nvme_request not in nvme_fixture.REQUESTS.values():
            raise RuntimeError('Invalid NVMe runtime request')
        expected += nvme_fixture.MODULE
        files_expected.append('nvme-write-request')
        if (esp/'nvme-write-request').read_bytes()!=nvme_request:
            raise RuntimeError('NVMe runtime request mismatch')
    if control_peer is not None:
        expected += CONTROL_MODULES
        files_expected.extend(('journal-key', 'journal-peer'))
        if (esp/'journal-peer').read_bytes() != control_peer or (esp/'journal-key').stat().st_size != 32:
            raise RuntimeError('invalid desktop control modules')
    if sntp is not None:
        expected += SNTP_MODULE
        files_expected.append('sntp-server')
        if (esp/'sntp-server').read_bytes() != sntp:
            raise RuntimeError('SNTP peer does not match the runtime selection')
    if (esp/'limine.conf').read_text() != expected:
        raise RuntimeError('Unexpected native probe boot configuration')
    files = sorted(p.relative_to(esp).as_posix() for p in esp.rglob('*') if p.is_file())
    if files != sorted(files_expected):
        raise RuntimeError('Unexpected native probe ESP contents')
    if any(p.is_symlink() for p in esp.rglob('*')):
        raise RuntimeError('Native probe ESP contains symlinks')
    return files


def ethernet_port(selection, devices=Path('/sys/bus/usb/devices')):
    candidates = []
    for device in devices.iterdir():
        if not re.fullmatch(r'[0-9]+-[0-9]+(?:\.[0-9]+)*', device.name):
            continue
        interfaces = device.glob(f'{device.name}:*/net/*')
        if any((iface / 'type').read_text().strip() == '1' and not (iface / 'wireless').exists()
               and not (iface / 'phy80211').exists() for iface in interfaces):
            candidates.append(device.name)
    if selection in candidates:
        return selection
    if selection == 'auto' and len(candidates) == 1:
        return candidates[0]
    raise ValueError(f'Cannot select USB Ethernet port {selection}; available ports: {sorted(candidates)}')


def ethernet_controller(port, devices=Path('/sys/bus/usb/devices')):
    usb_device = (devices / port).resolve(strict=True)
    for parent in usb_device.parents:
        if re.fullmatch(r'usb[0-9]+', parent.name):
            controller = parent.parent
            if (controller / 'class').read_text().strip() == '0x0c0330':
                if usb_device.parent == parent or (usb_device.parent / 'bDeviceClass').read_text().strip() != '09':
                    raise ValueError(f'USB Ethernet port {port} has no external parent hub')
                return controller
            break
    raise ValueError(f'No PCI xHCI controller for USB port {port}')


def ethernet_hub_branch(port, devices=Path('/sys/bus/usb/devices')):
    device = (devices / port).resolve(strict=True)
    branch = []
    while (device / 'idVendor').exists() and not re.fullmatch(r'usb[0-9]+', device.name):
        route = 0
        for depth, number in enumerate(device.name.split('-', 1)[1].split('.')[1:]):
            route |= int(number) << (depth * 4)
        identity = ':'.join((device / field).read_text().strip().lower() for field in ('idVendor', 'idProduct'))
        branch.append((route, identity))
        device = device.parent
    if len(branch) < 2:
        raise ValueError('Expected a USB Ethernet adapter downstream of a hub')
    return list(reversed(branch))


def verify_guest_hub_branch(branch, serial):
    ports = {}
    for root, route, identity in re.findall(r'^AluminOS: USB device root-port=(\d+) route=(0x[0-9a-f]+) id=([0-9a-f]{4}:[0-9a-f]{4})\s*$', serial, re.M):
        ports.setdefault(int(root), {})[int(route, 16)] = identity
    for devices in ports.values():
        if all(devices.get(route) == identity for route, identity in branch):
            return
    raise RuntimeError(f'Guest did not enumerate the physical USB Ethernet branch {branch}')


@contextmanager
def assign_usb_controller(controller):
    if controller is None:
        yield
        return
    members = list((controller / 'iommu_group/devices').iterdir())
    attached = []
    for member in members:
        driver_link = member / 'driver'
        if driver_link.exists():
            driver = driver_link.resolve()
            if member.name == controller.name:
                if driver.name != 'xhci_hcd':
                    raise RuntimeError(f'Unexpected xHCI driver {driver.name}')
            elif driver.name != 'intel_pmc_ssram_telemetry':
                raise RuntimeError(f'Cannot release IOMMU group member {member.name} ({driver.name})')
            attached.append((member, driver))
    for interface in Path('/sys/class/net').iterdir():
        if (interface / 'wireless').exists() and interface.resolve().is_relative_to(controller):
            raise RuntimeError(f'Controller hosts Wi-Fi interface {interface.name}')
    subprocess.run(['modprobe', 'vfio-pci'], check=True)
    vfio = Path('/sys/bus/pci/drivers/vfio-pci')
    with ExitStack() as restore:
        for member, driver in attached:
            (driver / 'unbind').write_text(member.name)
            restore.callback((driver / 'bind').write_text, member.name)
        override = controller / 'driver_override'
        previous = override.read_text().strip()
        override.write_text('vfio-pci')
        restore.callback(override.write_text, '\n' if previous == '(null)' else previous + '\n')
        (vfio / 'bind').write_text(controller.name)
        restore.callback((vfio / 'unbind').write_text, controller.name)
        yield


def browser_arguments(args, *, relative_pointer=False, usb_ethernet=None):
    import usb_input
    """Extend only the fixed native launch; no caller-supplied device arguments."""
    args = args.copy()
    import intel_gpu_fixture
    args[0] = str(intel_gpu_fixture.QEMU if intel_gpu_fixture.enabled() else BROWSER_QEMU)
    args[args.index('-m')+1] = '8192'
    # Populate the same anonymous RAM with the existing SMP worker count before
    # VFIO's synchronous DMA mapping faults it in on one initialization thread.
    args += ['-mem-prealloc']
    code = args.index('if=pflash,format=raw,readonly=on,file=/usr/share/edk2/x64/OVMF_CODE.4m.fd')
    args[code] = f'if=pflash,format=raw,readonly=on,file={BROWSER_CODE}'
    if isinstance(usb_ethernet, Path):
        return args + ['-nic', 'none', '-device', f'vfio-pci,host={usb_ethernet.name}',
                       '-device', 'virtio-keyboard-pci,disable-legacy=on',
                       '-device', 'virtio-tablet-pci,disable-legacy=on']
    if usb_ethernet:
        if not re.fullmatch(r'[0-9]+-[0-9]+(?:\.[0-9]+)*', usb_ethernet):
            raise ValueError('invalid USB bus-port path')
        device = Path('/sys/bus/usb/devices') / usb_ethernet
        vendor, product = [(device / field).read_text().strip() for field in ('idVendor', 'idProduct')]
        bus, port = usb_ethernet.split('-')
        return args + ['-nic', 'none', '-device', 'qemu-xhci,id=usb',
                       '-device', 'usb-kbd,bus=usb.0,port=1',
                       '-device', 'usb-tablet,bus=usb.0,port=2',
                       '-device', f'usb-host,bus=usb.0,port=4,hostbus={bus},hostport={port},vendorid=0x{vendor},productid=0x{product}']
    args += ['-netdev', 'user,id=net0', '-device',
             'virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=',
             *usb_input.arguments(relative_pointer)]
    return args


def publish_verified_root(volume,outcomes,expected):
    # GPU rendering coverage is a diagnostic scope flag, not cycle acceptance.
    if len(outcomes)!=expected or not all(row.get('success') is True for row in outcomes):
        raise RuntimeError('system root not published: cycle validators incomplete')
    volume.commit()


def deployment_paths(esp):
    # Pin this boot generation while keeping installed applications and profiles
    # on the deployment selected by the caller.
    return esp.resolve(strict=True), esp.parent.resolve(strict=True)


def fault_records(image):
    import zlib
    from browser_volume import debug
    info = debug(image, 'stat /kernel-faults')
    if not info.strip():
        return {}
    size = re.search(rb'\bSize:\s*(\d+)', info)
    if b'Type: regular' not in info or not size or int(size[1]) > 8 * 4096:
        raise ValueError('invalid kernel fault ring inode')
    data = debug(image, 'cat /kernel-faults')
    if len(data) != int(size[1]):
        raise ValueError('invalid kernel fault ring length')
    records = {}
    for slot in range(len(data) // 4096):
        page = data[slot*4096:(slot+1)*4096]
        sequence = int.from_bytes(page[8:16], 'little')
        length = int.from_bytes(page[16:20], 'little')
        crc = int.from_bytes(page[20:24], 'little')
        payload = page[24:24+length]
        if not sequence or (sequence-1) % 8 != slot or not 0 < length <= 4096-24:
            continue
        if ((page[:8] == b'ALUMFLT2' and zlib.crc32(page[8:16] + payload) == crc)
                or (page[:8] == b'ALUMFLT1' and crc == 0)):
            records[sequence] = payload
    return records


class SystemVolume:
    """One deployment root, with uncommitted state retained in invocation evidence."""
    def __init__(self,root,esp,directory,profile=False,assets=None,vsync=1,gpu_timing=False,read_diagnostic=False,usb_root=False,deployment=None):
        from system_vm import staged_identity
        self.image_identity = staged_identity(esp, json.loads(((deployment or esp.parent)/'build.json').read_text()))
        self.desktop_media_origin=None
        self.workload=None
        self.usb_root=usb_root
        self.read_diagnostic=read_diagnostic
        sys.path.insert(0,str(root/'toolchains/ext4'))
        from browser_volume import resources,create,verify,debug,prepare_desktop_config_directory
        from system_root_store import SystemRootStore,copy_owned,install_paks,previous_resources,update_resources
        self.root=root;self.boot_path=None;self.profile=profile
        self.nonce=secrets.token_hex(16) if profile else None;self.phase=None
        self.game=assets is not None;self.gpu_timing=gpu_timing;self.observe=False
        self.vsync=vsync
        self.tool=root/'toolchains/ext4/browser_volume.py'
        self.bundle=esp/'browser-resources.tar'
        self.digest=hashlib.sha256(self.bundle.read_bytes()).hexdigest()
        self.files=resources(self.bundle,self.digest)
        new_resources=self.files.copy()
        self.store=SystemRootStore(deployment if deployment is not None else esp.parent)
        self.path=directory/'system-root.raw'
        if self.store.receipt.exists() or self.store.receipt.is_symlink():
            active,receipt=self.store.active()
            self.files=previous_resources(active,receipt,new_resources,self.digest)
            for name,digest in receipt['installed_sha256'].items():
                from system_root_store import PAKS
                if name not in PAKS:raise RuntimeError('unsupported installed system data')
                payload=debug(active,'cat /'+name)
                if hashlib.sha256(payload).hexdigest()!=digest:raise RuntimeError('installed asset mismatch')
                self.files[name]=payload
            verify(active,self.files)
            if receipt['resources_sha256']!=self.digest:
                self.files=update_resources(active,self.path,
                    {name:data for name,data in self.files.items() if name not in receipt['installed_sha256']},
                    new_resources,{name:self.files[name] for name in receipt['installed_sha256']},directory)
            else:
                copy_owned(active,self.path)
        else:
            # Initial creation is uncommitted too: a failed first run installs nothing.
            create(self.bundle,self.digest,self.path)
            owner=root.stat();os.chown(self.path,owner.st_uid,owner.st_gid)
        if self.game:
            from system_root_store import private_paks
            payloads=private_paks(assets)
            if any(self.files.get(name)!=data for name,data in payloads.items()):
                installed=directory/'system-root-installed.raw'
                # A copied-root install changes only fixed game paths; existing
                # browser profiles and game saves carry through unchanged.
                self.files=install_paks(self.path,installed,payloads,
                    {name:data for name,data in self.files.items() if name not in payloads},directory)
                self.path=installed
            import intel_gpu_fixture
            from timing import benchmark_arguments
            self.argv=['vkquake','-basedir','/native/quake','-userdir','/native/quake-benchmark']+benchmark_arguments(vsync,gpu_timing,intel=intel_gpu_fixture.enabled())
        prepare_desktop_config_directory(self.path)
        self.identity=self._identity()
        self.verified=False

    def commit(self):
        if not self.verified:raise RuntimeError('cannot publish unverified system root')
        self.check_identity()
        self.store.publish(self.path,self.files,self.digest,secrets.token_hex(16))

    def _identity(self):
        from system_root_store import root_image_stat
        try:
            info = root_image_stat(self.path)
        except ValueError as exc:
            raise RuntimeError('invalid owned browser root volume') from exc
        return info.st_dev, info.st_ino, info.st_size, info.st_uid, info.st_gid, info.st_mode

    def prepare_boot(self,esp,directory,boot_arch="BOOTX64.EFI"):
        self.check_identity()
        self.verified=False
        root_input=self.workload.prepare(self.root,self.path,directory) if self.workload else self.path
        if self.game:
            from system_root_store import stage_command
            root_input=directory/'runtime-root.raw'
            stage_command(self.path,root_input,self.argv,directory)
            from browser_volume import debug
            from quake_benchmark_profile import install
            install(root_input,debug,run)
        if self.read_diagnostic:
            from browser_volume import debug
            from ext4_read_diagnostic import install
            from system_root_store import copy_owned
            if root_input==self.path:
                root_input=directory/'runtime-root.raw'
                copy_owned(self.path,root_input)
            install(root_input,directory,debug,run)
        if self.desktop_media_origin:
            from desktop_media_fixture import configure_desktop_fixture
            from system_root_store import copy_owned
            if root_input == self.path:
                root_input = directory/'runtime-root.raw'
                copy_owned(self.path, root_input)
            self.previous_desktop_config = configure_desktop_fixture(root_input,directory,self.desktop_media_origin)
        self.fault_sequence = None
        if diagnostic_request() == 'smp-browser-owner':
            self.fault_sequence = max(fault_records(root_input), default=0)
        path=directory/'boot-disk.raw'
        result=run('python3',str(self.root/'toolchains/boot/image.py'),
                   '--fat',str(esp),'--root',str(root_input),'--output',str(path),'--arch',boot_arch,capture_output=True)
        (directory/'boot-disk-build.log').write_bytes(result.stdout+result.stderr)
        self.manifest=directory/'boot-disk.json'
        self.manifest.write_text(json.dumps(json.loads(result.stdout.splitlines()[-1]),indent=2))
        owner=self.root.stat()
        os.chown(path,owner.st_uid,owner.st_gid)
        self.boot_path=path
        self.boot_identity=self.boot_path.stat()

    def check_identity(self):
        if self._identity() != self.identity or ',' in str(self.path):
            raise RuntimeError('browser root volume replaced or resized')

    def arguments(self, *, boot_first=False):
        self.check_identity()
        if self.boot_path is None:raise RuntimeError('browser requires prepared GPT image')
        info=self.boot_path.lstat()
        old=self.boot_identity
        if (info.st_dev,info.st_ino,info.st_size,info.st_mode)!=(old.st_dev,old.st_ino,old.st_size,old.st_mode):
            raise RuntimeError('browser GPT image replaced or resized')
        if ',' in str(self.boot_path):raise RuntimeError('invalid GPT path')
        args=root_disk_arguments(self.boot_path)
        if self.usb_root:
            import usb_input
            controller = [] if usb_input.enabled() else ['-device','qemu-xhci,id=rootusb']
            bus = 'usb.0' if usb_input.enabled() else 'rootusb.0'
            args = args[:2]+controller+['-device',f'usb-storage,bus={bus},drive=rootfs']
        if boot_first:
            args[-1] += ',bootindex=1'
        return args

    def verify(self, directory):
        self.arguments()
        extracted=directory/'root-after.raw'
        result=run('python3',str(self.root/'toolchains/boot/extract.py'),str(self.boot_path),str(self.manifest),str(extracted),capture_output=True)
        (directory/'boot-disk-verify.log').write_bytes(result.stdout+result.stderr)
        if extracted.stat().st_size!=self.identity[2]:raise RuntimeError('GPT root size changed')
        from browser_volume import verify,verify_profile
        from system_root_store import retire_command
        verify(extracted,self.files)
        if self.fault_sequence is not None:
            records = fault_records(extracted)
            fresh = [record for seq, record in records.items() if seq > self.fault_sequence
                     and b'injected real HTTP owner failure' in record.partition(b'\njournal:')[0]]
            if len(fresh) != 1:
                raise ValueError('expected one new persisted HTTP worker panic')
            trace, _, journal = fresh[0].partition(b'\njournal:\n')
            if not re.search(rb'sp=0x[1-9a-f][0-9a-f]* backtrace= 0x[1-9a-f][0-9a-f]*', trace) or not journal:
                raise ValueError('persisted HTTP panic lacks stack evidence or journal')
            (directory/'kernel-fault-record.log').write_bytes(fresh[0])
        if self.profile:verify_profile(extracted,self.nonce)
        if self.game:
            if (directory/'game-screenshot.json').is_file():
                sys.path.insert(0,str(self.root/'toolchains/vkquake'))
                from screenshot import extract
                extract(extracted,'/native/quake-benchmark/id1',directory)
            (directory/'game-volume-verified.json').write_text(json.dumps(dict(
                paks={name.rsplit('/',1)[-1]:hashlib.sha256(data).hexdigest()
                      for name,data in self.files.items() if name.endswith('.pak')},
                filesystem_consistent=True),indent=2))
        if self.read_diagnostic:
            from browser_volume import debug
            from ext4_read_diagnostic import retire,validate
            validate((directory/'serial.log').read_text(errors='replace'))
            retire(extracted,debug,run)
        if self.game:
            from browser_volume import debug
            from quake_benchmark_profile import retire
            retire(extracted,debug,run)
        if self.desktop_media_origin:
            from desktop_media_fixture import replace_desktop_config
            replace_desktop_config(extracted,directory,self.previous_desktop_config)
        retire_command(extracted)
        verify(extracted,self.files)
        # The extracted, independently verified transaction is already ours.
        # Adopt it instead of copying it back over the original candidate;
        # the original remains useful pre-run evidence.
        self.check_identity()
        with extracted.open('r+b') as source:
            os.fchown(source.fileno(),self.identity[3],self.identity[4])
            os.fchmod(source.fileno(),self.identity[5]&0o7777)
            os.fsync(source.fileno())
        self.path=extracted
        self.identity=self._identity()
        (directory/'ext4-volume.json').write_text(json.dumps(dict(
            path=str(self.path),verified=True),indent=2))
        self.verified=True


def gpu_composition_complete(line):
    return re.fullmatch(r'AluminOS: browser-native gpu-composition stamp=[1-9][0-9]* upload-bytes=[0-9]+ textures=[0-9]+ draws=[1-9][0-9]* cpu-compose=0',line) is not None


def validate_browser_gpu_stop(serial):
    lines=serial.splitlines()
    enabled='AluminOS: browser-native gpu-stop-qualification enabled'
    requested='AluminOS: browser-native gpu-stop-qualification requested'
    completed='AluminOS: browser-native gpu-stop-qualification completed owner=alive'
    related=[line for line in lines if 'gpu-stop-qualification' in line or 'gpu-compositor stopped' in line]
    if not related:return False
    stopped=[line for line in lines if re.fullmatch(r'AluminOS: browser-native gpu-compositor stopped buffers=[1-9][0-9]* bytes=[1-9][0-9]* pending=0',line)]
    if any('system-shutdown' in line for line in lines):
        from browser_profile import validate_shutdown
        try: validate_shutdown(serial)
        except ValueError as error: raise RuntimeError(str(error)) from error
        if any('gpu-stop-qualification' in line for line in lines) or len(stopped)!=1:
            raise RuntimeError('Ambiguous browser shutdown protocol')
        requested='AluminOS: browser-native system-shutdown requested'
        stop=lines.index(stopped[0])
    else:
        if len(related)!=4 or len(stopped)!=1 or any(lines.count(m)!=1 for m in (enabled,requested,completed)):
            raise RuntimeError('Incomplete GPU compositor shutdown')
        stop=lines.index(stopped[0])
        if not lines.index(enabled)<lines.index(requested)<stop<lines.index(completed):
            raise RuntimeError('GPU compositor shutdown order mismatch')
    if any(gpu_composition_complete(line) for line in lines[stop+1:]):
        raise RuntimeError('GPU work submitted after shutdown')
    skia='AluminOS: SKIA browser-backend started'
    released='AluminOS: SKIA released publications=0 allocator-live=0 context=destroyed'
    if skia in lines:
        if lines.count(skia)!=1 or lines.count(released)!=1 or not lines.index(skia)<lines.index(requested)<lines.index(released)<stop:
            raise RuntimeError('Incomplete Skia resource reclamation before device shutdown')
    return True


def basic_browser_complete(serial, events, summary, injected_at):
    """A deadline bounds missing evidence; it is not a mandatory dwell time."""
    from scanout_drag import inspect as inspect_drag
    try:
        inspect_drag(events, summary)
        validate_browser_input(serial[injected_at:])
        validate_browser_gpu_stop(serial)
    except (ValueError, RuntimeError):
        return False
    return True


def browser_gpu_marker(lines):
    pattern=re.compile(r'AluminOS: browser-native gpu-compositor backend=(nvk|anv) owner=dedicated native-locks=none')
    markers=[match for line in lines if (match:=pattern.fullmatch(line))]
    if len(markers)>1: raise RuntimeError('ambiguous browser GPU owner')
    return markers[0] if markers else None


def validate_browser_startup(serial):
    """Startup evidence only: this does not establish FPS, input or visual correctness."""
    lines = serial.splitlines()
    required = ['AluminOS: LAUNCH contract=verified', 'AluminOS: BROWSER entry-result=0 startup=ready',
                'AluminOS: browser-native shell-start status=0']
    if any(lines.count(line) != 1 for line in required) or any(
            marker in serial for marker in ['TEST FAIL', 'BROWSER fatal', 'BROWSER terminal', 'panic', 'BROWSER pump-result=']):
        raise RuntimeError('Missing or failed NVIDIA browser startup')
    try:
        browser_engine_revision(serial, Path(__file__).resolve().parents[1])
    except ValueError as error:
        raise RuntimeError(str(error)) from error
    gpu=browser_gpu_marker(lines)
    if gpu:
        proofs=[i for i,line in enumerate(lines) if re.fullmatch(r'AluminOS: browser-native gpu-native-capture frame=[1-9][0-9]* virtual=0x[0-9a-f]+ width=[1-9][0-9]* height=[1-9][0-9]* pitch=[1-9][0-9]* bytes=[1-9][0-9]* hash=[0-9a-f]{16}',line)]
        if len(proofs)!=1 or not lines.index(gpu.group(0))<proofs[0] or not any(gpu_composition_complete(line) for line in lines[proofs[0]+1:]):
            raise RuntimeError('Missing shell GPU scanout verification and completed presentation')
        return
    proofs = [i for i,line in enumerate(lines) if re.fullmatch(
        r'AluminOS: browser-native shell-overlay view=2 source=([0-9a-f]{16}) output=\1 samples=[1-9][0-9]* nonuniform=true regions=.+', line)]
    if not proofs or not any(re.fullmatch(
            r'AluminOS: browser-native surface-composition damage-rectangles=[1-9][0-9]* scanout-copy-bytes=[1-9][0-9]*',line)
            for line in lines[proofs[0]+1:]):
        raise RuntimeError('Missing shell pixels followed by completed NVIDIA presentation')


def browser_input_events(layout):
    from scanout_drag import point_events
    width,height=layout['output']
    x,y,w,h=layout['windows'][layout['focused']]
    left,top=max(0,x),max(0,y)
    right,bottom=min(width,x+w),min(height,y+h)
    if right<=left or bottom<=top:
        raise ValueError('focused browser window outside desktop')
    return point_events((left+right-1)//2,(top+bottom-1)//2,layout['output'])+[
            {'type':'key','data':{'down':True,'key':{'type':'qcode','data':'shift'}}},
            {'type':'key','data':{'down':False,'key':{'type':'qcode','data':'shift'}}}]


def inject_browser_input(proc,qmp,pinning,directory,serial_offset,layout):
    # Boot can create helpers from a vCPU thread. Finish their placement before
    # sending any input; never stop the VM with unacknowledged input in flight.
    if pinning is not None:
        qmp.call('stop')
        pin_owned_qemu(proc,qmp,pinning,directory,'host-affinity-workload.json')
        qmp.call('cont')
    events=browser_input_events(layout)
    (directory/'input-injection.json').write_text(json.dumps({'serial_offset':serial_offset,'events':events},indent=2))
    for packet in (events[:2],events[2:3],events[3:]):
        qmp.call('input-send-event',{'events':packet})


def validate_browser_input(serial):
    lines=serial.splitlines()
    completed=[(i,line) for i,line in enumerate(lines) if line.startswith('AluminOS: browser-native input-dispatch command=')
               and line.endswith(' result=Ok(Completed)')]
    pointer=any(re.search(r'command=(?:View|Surface)?Pointer \{ .*kind: 2,',line) for _,line in completed)
    pressed=next((i for i,line in completed if 'key: LeftShift, state: Pressed,' in line),None)
    released=next((i for i,line in completed if 'key: LeftShift, state: Released,' in line),None)
    if not pointer or pressed is None or released is None or pressed>=released:
        raise RuntimeError('Missing completed pointer motion or ordered Shift press/release')


def classify_peer_dma(stderr, inventory):
    """Only known GPU BAR peer mappings may be unavailable; RAM failures reject."""
    regions=set()
    def walk(value):
        if isinstance(value,dict):
            identity=value.get('id',{})
            if isinstance(identity,dict) and (identity.get('vendor'),identity.get('device'))==(0x10de,0x2531):
                for region in value.get('regions',[]):
                    if region.get('bar') in (1,3) and region.get('type')=='memory' and region.get('address',0)>0:
                        regions.add((region['address'],region['size']))
            for child in value.values(): walk(child)
        elif isinstance(value,list):
            for child in value: walk(child)
    walk(inventory)
    errors=[line for line in stderr.splitlines() if 'VFIO_MAP_DMA' in line or 'vfio_dma_map(' in line]
    seen=set()
    if len(errors)%2: raise RuntimeError('Unclassified VFIO DMA mapping error')
    for a,b in zip(errors[::2],errors[1::2]):
        match=re.fullmatch(r'qemu-system-x86_64: vfio_dma_map\(0x[0-9a-f]+, (0x[0-9a-f]+), (0x[0-9a-f]+), 0x[0-9a-f]+\) = -22 \(Invalid argument\)',b)
        if a!='qemu-system-x86_64: VFIO_MAP_DMA failed: Invalid argument' or match is None:
            raise RuntimeError('Unclassified VFIO DMA mapping error')
        region=tuple(int(n,16) for n in match.groups())
        if region not in regions: raise RuntimeError('VFIO DMA failure is not an admitted GPU peer BAR')
        seen.add(region)
    return {'peer_bar_dma_unavailable': [{'address':a,'bytes':n} for a,n in sorted(seen)],
            'guest_ram_dma_errors':0}


def validate_display_inventory(lines):
    inventories = [re.fullmatch(r'AluminOS: NVIDIA displays supported=(0x[0-9a-f]+) connected=(0x[0-9a-f]+)', line)
                   for line in lines if line.startswith('AluminOS: NVIDIA displays ')]
    if len(inventories) != 1 or inventories[0] is None:
        raise RuntimeError('Missing native display inventory')
    supported, connected = (int(value, 16) for value in inventories[0].groups())
    if not 0 < supported <= 0xffffffff or connected & ~supported:
        raise RuntimeError('Invalid native display masks')
    observed = 0
    for line in lines:
        if not line.startswith('AluminOS: NVIDIA monitor '):
            continue
        m = re.fullmatch(r'AluminOS: NVIDIA monitor id=(0x[0-9a-f]+) edid-bytes=([0-9]+) '
                         r'checksum=verified digital=(true|false) detailed-modes=([0-9]+) '
                         r'preferred=([0-9]+)x([0-9]+) pixel-clock=([0-9]+) refresh-millihz=([0-9]+)', line)
        if m is None:
            raise RuntimeError('Invalid native monitor evidence')
        display = int(m[1], 16)
        size, modes, width, height, clock, refresh = [int(m[i]) for i in (2, 4, 5, 6, 7, 8)]
        if not display or display & (display - 1) or display & ~connected or display & observed:
            raise RuntimeError('Duplicate or disconnected monitor evidence')
        if not 128 <= size <= 2048 or size % 128 or modes > 94:
            raise RuntimeError('Invalid native EDID extent or timing count')
        if any((width, height, clock, refresh)) and (not all((width, height, clock, refresh)) or not modes):
            raise RuntimeError('Incomplete native preferred timing')
        observed |= display
    if observed != connected:
        raise RuntimeError('Missing EDID for connected display')
    outputs = 0
    for line in lines:
        if not line.startswith('AluminOS: NVIDIA output '):
            continue
        m = re.fullmatch(r'AluminOS: NVIDIA output id=(0x[0-9a-f]+) signal=(Tmds|DisplayPort) '
                         r'resource=([0-9]+):([0-9]+) protocol=([0-9]+) dcb=([0-9]+) '
                         r'clock-limit=([0-9]+) dongle-flags=(0x[0-9a-f]+) dongle-clock=([0-9]+)', line)
        if m is None:
            raise RuntimeError('Invalid native output capabilities')
        display = int(m[1], 16)
        values = [int(m[i]) for i in (3, 4, 5, 6, 7, 9)]
        flags = int(m[8], 16)
        limit, dongle_clock = int(m[7]), int(m[9])
        if not display or display & (display - 1) or display & ~connected or display & outputs:
            raise RuntimeError('Duplicate or disconnected output capabilities')
        if any(value > 0xffffffff for value in [*values, flags]) or not limit:
            raise RuntimeError('Invalid native output clock or numeric field')
        if m[2] == 'DisplayPort' and (flags or dongle_clock):
            raise RuntimeError('TMDS adapter reported for DisplayPort')
        if m[2] == 'Tmds' and flags & 2:
            kind = (flags >> 4) & 15
            if kind not in (0, 1):
                raise RuntimeError('Unsupported TMDS adapter')
            ceiling = dongle_clock if kind == 1 and flags & 0x100 else 165000000
            if not ceiling or limit > ceiling:
                raise RuntimeError('Native output exceeds adapter clock')
        outputs |= display
    if outputs != connected:
        raise RuntimeError('Missing capabilities for connected display')


def validate_display_engine(lines):
    engines = [re.fullmatch(r'AluminOS: NVIDIA display-engine class=c670 core-class=c67d '
                            r'heads=([0-9]+) common-caps=(0x[0-9a-f]+) engine-caps=(0x[0-9a-f]+) '
                            r'alloc-free=verified', line)
               for line in lines if line.startswith('AluminOS: NVIDIA display-engine ')]
    if len(engines) != 1 or engines[0] is None:
        raise RuntimeError('Missing display engine lifetime evidence')
    heads, common, engine = engines[0].groups()
    if not 1 <= int(heads) <= 8 or max(int(common, 16), int(engine, 16)) > 255:
        raise RuntimeError('Invalid display engine capabilities')
    connected = next(int(line.rsplit('=', 1)[1], 16) for line in lines
                     if line.startswith('AluminOS: NVIDIA displays '))
    observed, used_sors = 0, set()
    for line in lines:
        if not line.startswith('AluminOS: NVIDIA route '):
            continue
        m = re.fullmatch(r'AluminOS: NVIDIA route id=(0x[0-9a-f]+) sor=([0-9]+) '
                         r'assignment=readback-verified', line)
        if m is None:
            raise RuntimeError('Invalid display route evidence')
        display, sor = int(m[1], 16), int(m[2])
        if not display or display & (display - 1) or display & ~connected or display & observed:
            raise RuntimeError('Duplicate or disconnected display route')
        if sor >= 4 or sor in used_sors:
            raise RuntimeError('Duplicate or invalid SOR')
        observed |= display
        used_sors.add(sor)
    if observed != connected:
        raise RuntimeError('Missing readback for display route')


def validate_display_rasters(lines):
    outputs = {}
    for line in lines:
        if line.startswith('AluminOS: NVIDIA output '):
            fields = dict(part.split('=', 1) for part in line.split()[3:])
            outputs[int(fields['id'], 16)] = int(fields['clock-limit'])
    engine = next(line for line in lines if line.startswith('AluminOS: NVIDIA display-engine '))
    heads = int(re.search(r' heads=([0-9]+)', engine)[1])
    observed, used = set(), set()
    for line in lines:
        if not line.startswith('AluminOS: NVIDIA raster '):
            continue
        m = re.fullmatch(r'AluminOS: NVIDIA raster id=(0x[0-9a-f]+) head=([0-9]+) '
                         r'mode=([0-9]+)x([0-9]+) clock=([0-9]+) refresh-millihz=([0-9]+) '
                         r'pipeline=rgb-direct assembly=readback-verified active=false', line)
        if m is None:
            raise RuntimeError('Invalid staged raster evidence')
        display = int(m[1], 16)
        head, width, height, clock, refresh = (int(m[i]) for i in range(2, 7))
        if display not in outputs or display in observed or head in used or head >= heads:
            raise RuntimeError('Invalid or duplicate raster assignment')
        if not 0 < width <= 8192 or not 0 < height <= 8192 or not 0 < clock <= outputs[display] or not refresh:
            raise RuntimeError('Invalid raster extent or clock')
        observed.add(display)
        used.add(head)
    if observed != set(outputs):
        raise RuntimeError('Missing raster for connected output')


def validate_display_cadence(lines):
    records = [line for line in lines if line.startswith('AluminOS: NVIDIA cadence ')]
    dp = any(line.startswith('AluminOS: NVIDIA output ') and 'signal=DisplayPort ' in line for line in lines)
    if not records and not dp:
        return {}  # Older TMDS evidence predates cadence sampling.
    modes = {}
    for line in lines:
        if line.startswith('AluminOS: NVIDIA raster '):
            match = re.search(r'id=(0x[0-9a-f]+).* refresh-millihz=([0-9]+) ', line)
            if match is None or int(match[1],16) in modes or int(match[2]) == 0:
                raise RuntimeError('Invalid cadence mode identity')
            modes[int(match[1],16)] = int(match[2])
    result = {}
    for line in records:
        match = re.fullmatch(r'AluminOS: NVIDIA cadence id=(0x[0-9a-f]+) host-ns=([0-9]+) periods-ns=(\[.*\])',line)
        if match is None:
            raise RuntimeError('Malformed display cadence')
        display, elapsed = int(match[1],16), int(match[2])
        if display not in modes or display in result:
            raise RuntimeError('Duplicate or unknown cadence output')
        try:
            samples = json.loads(match[3])
        except ValueError as error:
            raise RuntimeError('Malformed cadence samples') from error
        if len(samples)!=48 or any(type(value) is not int or value<=0 for value in samples):
            raise RuntimeError('Invalid display cadence samples')
        expected = 1_000_000_000_000 / modes[display]
        if any(abs(value-expected)>expected*.02 for value in samples):
            raise RuntimeError('Display retirement cadence differs from selected refresh')
        if abs(elapsed-sum(samples))>expected:
            raise RuntimeError('Display timestamp units disagree with host clock')
        result[display] = {'samples':len(samples),'refresh_millihz':modes[display],
                           'min_period_ns':min(samples),'max_period_ns':max(samples),'host_ns':elapsed}
    if set(result)!=set(modes) or not result:
        raise RuntimeError('Missing per-output display cadence')
    return result


def validate_display_mode_check(lines, count):
    records = [re.fullmatch(r'AluminOS: NVIDIA mode-check heads=([0-9]+) windows=([0-9]+) '
                           r'possible=verified min-vpstate=([0-9]+) min-pstate=([0-9]+)', line)
               for line in lines if line.startswith('AluminOS: NVIDIA mode-check ')]
    if len(records) != 1 or records[0] is None:
        raise RuntimeError('Missing or invalid mode feasibility evidence')
    m = records[0]
    if int(m[1]) != count or int(m[2]) != count or any(int(m[i]) > 0xffffffff for i in (3, 4)):
        raise RuntimeError('Mode feasibility does not match the scanout configuration')


def validate_display_presentations(lines):
    windows = {}
    for line in lines:
        if line.startswith('AluminOS: NVIDIA window '):
            fields = dict(part.split('=', 1) for part in line.split()[3:])
            windows[int(fields['id'], 16)] = int(fields['window'])
    seen = set()
    for line in lines:
        if not line.startswith('AluminOS: NVIDIA scanout '):
            continue
        m = re.fullmatch(r'AluminOS: NVIDIA scanout id=(0x[0-9a-f]+) window=([0-9]+) '
                         r'buffers=2 upload=verified timestamps=([0-9]+),([0-9]+),([0-9]+) '
                         r'presentation=non-tearing notifier=begun disabled=verified', line)
        if m is None:
            raise RuntimeError('Invalid scanout presentation evidence')
        display, window = int(m[1], 16), int(m[2])
        stamps = [int(m[i]) for i in (3, 4, 5)]
        if display in seen or windows.get(display) != window or not 0 < stamps[0] < stamps[1] < stamps[2] < 2**64:
            raise RuntimeError('Invalid scanout identity or presentation order')
        seen.add(display)
    if seen != set(windows):
        raise RuntimeError('Missing scanout presentation evidence')


def validate_display_windows(lines):
    rasters = {}
    for line in lines:
        if line.startswith('AluminOS: NVIDIA raster '):
            fields = dict(part.split('=', 1) for part in line.split()[3:])
            rasters[int(fields['id'], 16)] = tuple(int(n) for n in fields['mode'].split('x'))
    seen, used = set(), set()
    for line in lines:
        if not line.startswith('AluminOS: NVIDIA window '):
            continue
        m = re.fullmatch(r'AluminOS: NVIDIA window id=(0x[0-9a-f]+) window=([0-9]+) '
                         r'size=([0-9]+)x([0-9]+) pitch=([0-9]+) bytes=([0-9]+) '
                         r'format=argb8888 memory=owned-vram pipeline=rgb-direct assembly=readback-verified active=false', line)
        if m is None:
            raise RuntimeError('Invalid scanout window evidence')
        display = int(m[1], 16)
        window, width, height, pitch, size = (int(m[i]) for i in range(2, 7))
        if display not in rasters or display in seen or window in used or window >= 32:
            raise RuntimeError('Invalid or duplicate scanout window')
        if (width, height) != rasters[display] or pitch != (width * 4 + 63) & ~63 or size != (pitch * height + 4095) & ~4095:
            raise RuntimeError('Scanout surface does not match the selected mode')
        seen.add(display)
        used.add(window)
    if seen != set(rasters):
        raise RuntimeError('Missing scanout window')
    return len(seen)


def validate_hda_commands(serial):
    rows = [re.fullmatch(r'AluminOS: HDA codec-vendors=\[([0-9a-f, ]+)\] command-dma=stopped', line)
            for line in serial.splitlines() if line.startswith('AluminOS: HDA codec-vendors=')]
    if len(rows) != 1 or rows[0] is None:
        raise RuntimeError('Missing HDA command transport completion')
    vendors = [int(word.strip(),16) for word in rows[0][1].split(',')]
    if len(vendors) != 15 or not any(vendors) or any(v and v>>16 != 0x10de for v in vendors):
        raise RuntimeError('Invalid NVIDIA HDA codec response')
    return vendors


def validate_hda_topology(serial):
    vendors=validate_hda_commands(serial)
    widgets={}
    for line in serial.splitlines():
        if not line.startswith('AluminOS: HDA widget '):continue
        m=re.fullmatch(r'AluminOS: HDA widget codec=(\d+) group=(\d+) node=(\d+) caps=([0-9a-f]+) pcm=([0-9a-f]+) formats=([0-9a-f]+) pin=([0-9a-f]+) config=([0-9a-f]+) connections=\[([0-9, ]*)\]',line)
        if m is None:raise RuntimeError('Invalid HDA widget descriptor')
        codec,group,node=map(int,m.groups()[:3]);caps,pcm,formats,pin,config=(int(v,16) for v in m.groups()[3:8])
        connections=[] if not m[9] else [int(v.strip()) for v in m[9].split(',')]
        if not (0<=codec<15 and vendors[codec] and 0<group<256 and 0<node<256) or group==node or (codec,node) in widgets:
            raise RuntimeError('Invalid HDA widget ownership')
        if any(v>0xffffffff for v in (caps,pcm,formats,pin,config)) or len(connections)>256:
            raise RuntimeError('Invalid HDA widget extent')
        widgets[codec,node]=(group,caps,pcm,formats,pin,connections)
    routes=[]
    for (codec,node),(group,caps,pcm,formats,pin,connections) in widgets.items():
        for index,source in enumerate(connections):
            target=widgets.get((codec,source))
            if target is None or target[0]!=group:raise RuntimeError('HDA connection escapes its audio group')
            if (caps>>20)&15==4 and caps&(1<<9) and (target[1]>>20)&15==0 and target[1]&(1<<9):
                routes.append({'codec':codec,'pin':node,'converter':source,'selector':index})
    if not routes:raise RuntimeError('No enumerated HDA digital output route')
    return {'widgets':len(widgets),'routes':routes}


def validate_hda_outputs(serial):
    topology=validate_hda_topology(serial)
    pins={(r['codec'],r['pin']) for r in topology['routes']}
    outputs={};used=set()
    for line in serial.splitlines():
        if not line.startswith('AluminOS: HDA output '):continue
        m=re.fullmatch(r'AluminOS: HDA output display=0x([0-9a-f]+) codec=(\d+) pin=(\d+) eld-bytes=(\d+) eld-readback=verified',line)
        if m is None:raise RuntimeError('Malformed HDA display binding')
        display=int(m[1],16);codec,pin,size=map(int,m.groups()[1:])
        if display==0 or display>0xffffffff or display&(display-1) or display in outputs or (codec,pin) not in pins or (codec,pin) in used:
            raise RuntimeError('Ambiguous HDA display binding')
        if not 20<=size<=80 or size%4:raise RuntimeError('Invalid HDA ELD length')
        outputs[display]={'codec':codec,'pin':pin,'eld_bytes':size};used.add((codec,pin))
    if not outputs:raise RuntimeError('No HDA output with verified ELD readback')
    return outputs


def validate_hda_pcm(serial):
    outputs=validate_hda_outputs(serial);found={}
    for line in serial.splitlines():
        if not line.startswith('AluminOS: HDA PCM '):continue
        m=re.fullmatch(r'AluminOS: HDA PCM display=0x([0-9a-f]+) frames=(\d+) elapsed-ns=(\d+) refills=(\d+) silent=true stopped=true',line)
        if m is None:raise RuntimeError('Malformed HDA PCM evidence')
        display=int(m[1],16);frames,elapsed,refills=map(int,m.groups()[1:])
        if display not in outputs or display in found:raise RuntimeError('Unknown or repeated PCM display')
        if not 1_000_000_000<=elapsed<=1_050_000_000 or abs(frames*1_000_000_000-elapsed*48_000)>elapsed*2400:
            raise RuntimeError('HDA link progress does not match 48 kHz')
        if refills<40 or abs(refills-frames//1024)>1:raise RuntimeError('Missing continuous PCM refill')
        found[display]={'frames':frames,'elapsed_ns':elapsed,'refills':refills}
    if not found:raise RuntimeError('Missing HDA PCM progress and stop')
    return found


def validate_native_result(code, serial, require_nak=False):
    validate_hda_pcm(serial)
    lines = serial.splitlines()
    nak = 'AluminOS: NVIDIA NAK sm=86 qmd=3 nop=1 stores=2 code-va-bits=39 push=resident split=true ring-wrap=true rebind=allocate-unmap-map grow=verified va-recycle=verified results=verified guards=unchanged compiler=host gpu-executed=true'
    nak_lines = [line for line in lines if line.startswith('AluminOS: NVIDIA NAK ')]
    required = ['AluminOS: NVIDIA GR graphics=c797 compute=c7c0 completions=2 fence=system-visible guards=unchanged alloc-free=verified submissions=1028 ring-wrap=verified admission=exclusive',
                'AluminOS: LAUNCH contract=verified',
                'AluminOS: NVIDIA GSP init-status=0 static-bytes=896 hs-executions=1 suspend=verified unload=verified',
                'AluminOS: NVIDIA inventory=verified reset=flr mmio=ga106 windows=verified native-dma=falcon-256b-verified firmware=booter-upload-verified vbios=fwsec-located fwsec=frts-verified gsp=init-unload-verified',
                'AluminOS: NVIDIA CE bytes=65536 ram-vram-ram=verified fence=a2000001 input=unchanged guard=verified pramin=copy-verified',
                'AluminOS: NVIDIA MSI source=gpu-leaf-trigger delivered=2 masked=verified ack-rearm=verified disabled=verified',
                'AluminOS: NVIDIA display-core class=c67d memory=owned-coherent-ram bytes=4096 commands=100 get=100 updates=2 notifier=finished guards=unchanged alloc-free=verified',
                'AluminOS: TEST PASS']
    if code != 33 or any(lines.count(line) != 1 for line in required) or 'AluminOS: TEST FAIL' in lines:
        raise RuntimeError(f'Native A2000 probe failed (exit {code}); inspect serial.log')
    if (require_nak and nak_lines != [nak]) or (not require_nak and nak_lines):
        raise RuntimeError('Missing, unexpected or invalid NAK hardware execution evidence')
    interrupts = [re.fullmatch(r'AluminOS: NVIDIA CE IRQ source=gsp-table vector=([0-9]+) '
                               r'delivered=1 acknowledged=verified', line)
                  for line in lines if line.startswith('AluminOS: NVIDIA CE IRQ ')]
    if len(interrupts) != 1 or interrupts[0] is None or int(interrupts[0][1]) >= 256:
        raise RuntimeError('Missing native CE completion interrupt evidence')
    recovery = [re.fullmatch(r'AluminOS: NVIDIA recovery fault=unmapped-input va=0x300000 '
                             r'mmu-events=1 fence-timeout=verified polls=([0-9]+) elapsed-ns=([0-9]+) '
                             r'buffers=unchanged vram=unchanged channel=recreated retry=copy-fence-irq-verified', line)
                for line in lines if line.startswith('AluminOS: NVIDIA recovery ')]
    if len(recovery) != 1 or recovery[0] is None:
        raise RuntimeError('Missing native GPU fault recovery evidence')
    polls, elapsed = int(recovery[0][1]), int(recovery[0][2])
    if not 1 <= polls <= 10_000_000 or (polls < 10_000_000 and elapsed < 5_000_000_000):
        raise RuntimeError('GPU fault wait did not reach either bounded timeout')
    validate_display_inventory(lines)
    validate_display_engine(lines)
    validate_display_rasters(lines)
    validate_display_cadence(lines)
    window_count = validate_display_windows(lines)
    validate_display_mode_check(lines, window_count)
    validate_display_presentations(lines)
    memory = [re.fullmatch(r'AluminOS: NVIDIA RM objects=([0-9]+) alloc-free=verified invalid-class=22 gpu-vm=copy-translation-verified '
                          r'pramin=64k-two-patterns vram-offset=(0x[0-9a-f]+) vram-bytes=([0-9]+)', line)
              for line in lines if line.startswith('AluminOS: NVIDIA RM ')]
    if len(memory) != 1 or memory[0] is None:
        raise RuntimeError('Missing native RM/VRAM lifecycle evidence')
    if int(memory[0][1]) != 19 + 5 * window_count:
        raise RuntimeError("Incomplete RM display window lifecycle")
    offset, size = int(memory[0][2], 16), int(memory[0][3])
    if offset == 0 or offset & 65535 or size < 131072:
        raise RuntimeError('Invalid native VRAM allocation extent')
    channels = [re.fullmatch(r'AluminOS: NVIDIA channel=alloc-free-verified class=c56f ce=c7b5 engine=copy2 '
                            r'schedule=enable-submit-disable token=(0x[0-9a-f]{1,8}) method-bytes=([0-9]+)', line)
                for line in lines if line.startswith('AluminOS: NVIDIA channel=')]
    if len(channels) != 1 or channels[0] is None:
        raise RuntimeError('Missing native CE channel lifecycle evidence')
    if not 0 < int(channels[0][2]) <= 1048576:
        raise RuntimeError('Invalid channel method buffer extent')


def summarize_mesa_motion(serial):
    records = []
    for line in serial.splitlines():
        if not line.startswith('AluminOS: MESA motion '):
            continue
        m = re.fullmatch(r'AluminOS: MESA motion round=(\d+) frame=(\d+) start=(\d+) captured=(\d+) submitted=(\d+) retired=(\d+) stamp=(\d+) polls=(\d+)', line)
        if not m:
            raise RuntimeError('Malformed compositor motion sample')
        records.append(tuple(map(int, m.groups())))
    done = re.findall(r'^AluminOS: MESA motion-done rounds=4 frames=300 extent=(\d+)x(\d+) upload-bytes=0 final-pixels=verified close=reclaimed vram-restored=1 sysmem=payload-reclaimed pool=plateau polling=busy$', serial, re.M)
    if len(done) != 1 or len(records) != 1200 or not all(0 < int(n) <= 8192 for n in done[0]):
        raise RuntimeError('Incomplete compositor motion qualification')
    memory = re.findall(r'^AluminOS: MESA motion-memory round=(\d+) free=(\d+) baseline-free=(\d+) context-bytes=(\d+) baseline-context=(\d+) memory=(\d+) vram=(\d+) views=(\d+) baseline-memory=(\d+) baseline-vram=(\d+) baseline-views=(\d+) payload-bytes=(\d+) baseline-payload=(\d+)$', serial, re.M)
    if len(memory) != 4:
        raise RuntimeError('Missing compositor lifecycle memory accounting')
    memory = [tuple(map(int,row)) for row in memory]
    for i, row in enumerate(memory):
        round_, free, baseline, context, initial, allocations, vram, views, initial_allocations, initial_vram, initial_views, payload, initial_payload = row
        if round_ != i or (allocations,vram,views,payload) != (initial_allocations,initial_vram,initial_views,initial_payload) or free > baseline or context < initial:
            raise RuntimeError('Unaccounted compositor memory')
        if row[1:] != memory[0][1:]:
            raise RuntimeError('Repeated compositor lifecycle memory did not plateau')
    phases = {name: [] for name in ('capture_ns', 'encode_ns', 'retirement_observation_ns', 'interval_ns', 'gpu_delta_ticks', 'polls')}
    previous = None
    round_intervals = [[] for _ in range(4)]
    for index, r in enumerate(records):
        round_, frame, start, captured, submitted, retired, stamp, polls = r
        if (round_, frame) != divmod(index, 300) or not 0 < start <= captured <= submitted < retired or not polls or not stamp:
            raise RuntimeError('Invalid compositor motion chronology')
        if previous:
            if start < previous[5] or stamp <= previous[6]:
                raise RuntimeError('Compositor motion clock regressed')
            if frame:
                phases['interval_ns'].append(retired - previous[5])
                round_intervals[round_].append(retired - previous[5])
                phases['gpu_delta_ticks'].append(stamp - previous[6])
        for key, value in [('capture_ns', captured-start), ('encode_ns', submitted-captured),
                           ('retirement_observation_ns', retired-submitted), ('polls', polls)]:
            phases[key].append(value)
        previous = r
    def stats(values):
        ordered = sorted(values)
        return dict(min=ordered[0], median=ordered[len(ordered)//2], p95=ordered[(len(ordered)-1)*95//100], max=ordered[-1])
    intervals = phases['interval_ns']
    return dict(scope='Controlled immutable-window capacity; busy polling, not production CPU efficiency. GPU stamps are raw ticks.',
                frames=len(records), extent=list(map(int, done[0])), rounds=4,
                retained_context_growth_bytes=memory[0][3]-memory[0][4],
                process_pool_growth_bytes=memory[0][2]-memory[0][1],
                observed_presentations_per_second=len(intervals)*1e9/sum(intervals),
                intervals_over_16_9_ms=sum(n > 16_900_000 for n in intervals),
                round_rates=[len(values)*1e9/sum(values) for values in round_intervals],
                measurements={key:stats(values) for key, values in phases.items()})


def validate_skia_video_result(serial):
    lines=serial.splitlines()
    completed=[i for i,line in enumerate(lines) if line.startswith('AluminOS: SKIA backend=')]
    for decoder in ('nvdec','ffmpeg-nvdec'):
        marker=f'AluminOS: SKIA video decode={decoder} sample=nv12-same-device pixels=16384 verified=1 upload=0 lease=released'
        if lines.count(marker)!=1:
            raise RuntimeError(f'Missing unique {decoder} to Skia pixel and lease qualification')
        if len(completed)!=1 or lines.index(marker)>completed[0]:
            raise RuntimeError('Video sampling did not precede complete Skia qualification')
    snapshots='AluminOS: SKIA video decode=ffmpeg-snapshot sample=nv12-same-device pixels=16384 verified=1 upload=0 lease=released'
    lifetime='AluminOS: SKIA video snapshots=8 bounded=1 decoder-close=survived reuse=1 cross-thread-release=1 cpu-upload=0 copy-submit-wait=0'
    if lines.count(snapshots)!=8 or lines.count(lifetime)!=1:
        raise RuntimeError('Missing bounded native video snapshot lifetime qualification')
    if max(i for i,line in enumerate(lines) if line==snapshots)>lines.index(lifetime) or lines.index(lifetime)>completed[0]:
        raise RuntimeError('Video snapshots did not precede complete lifetime qualification')
    decoder_sample='AluminOS: SKIA video decode=ladybird-decoder sample=nv12-same-device pixels=16384 verified=1 upload=0 lease=released'
    decoder='AluminOS: VIDEO decoder=Ladybird-native owner=dispatched frames=9 seek=8 backpressure=verified wake=verified close=retained pool=released'
    if lines.count(decoder_sample)!=8 or lines.count(decoder)!=1:
        raise RuntimeError('Missing native Ladybird decoder ownership and backpressure qualification')
    if max(i for i,line in enumerate(lines) if line==decoder_sample)>lines.index(decoder) or lines.index(decoder)>completed[0]:
        raise RuntimeError('Native decoder samples did not precede complete qualification')
    return True


def validate_skia_result(serial):
    marker='AluminOS: SKIA backend=ganesh-vulkan pixels=36864 verified=1 allocator-live=0 readback=final-scanout imports=1 frames=3 uploads=0 releases=2 scene=retained producer=painting-surface pool=bounded-reuse-resize'
    current = marker.replace('ganesh-vulkan ', 'ganesh-vulkan version=148 ', 1)
    native = current + ' native-backing=retained'
    leased = native + ' native-presentation=leased'
    accepted = {marker, current, native, leased}
    if sum(line in accepted for line in serial.splitlines())!=1:
        raise RuntimeError('Missing unique Skia Vulkan pixels and memory qualification')
    if native in serial.splitlines() or leased in serial.splitlines():
        backing = 'current-backing: gpu-surfaces=2 shared-cpu-images=0 blocked-reuse=verified resize-retention=verified pixels=verified'
        if serial.splitlines().count(backing) != 1:
            raise RuntimeError('Missing unique native GPU backing lifetime qualification')
    if leased in serial.splitlines():
        receipt = 'current-gpu-presentation: cpu-copy=none lease-retirement=verified blocked-reuse=verified resize-retention=verified rejection=verified unbind-rebind=verified shutdown=verified'
        if serial.splitlines().count(receipt) != 1:
            raise RuntimeError('Missing unique native GPU consumer lease qualification')
        imported = 'current-gpu-import: native-presentation=leased consumer=scene final-scanout=verified release=after-consumer'
        if serial.splitlines().count(imported) != 1:
            raise RuntimeError('Missing native GPU lease scanout and consumer retirement')
    if any(line.startswith('current-presentation:') for line in serial.splitlines()):
        validate_current_presentation(serial)
    return True


def validate_current_presentation(serial):
    prefix = ('current-presentation: webcontent-ipc=verified compositor=verified '
              'native-surfaces=retained pixels=verified buffer-release=owner-only shutdown=joined backing=')
    lines = [line for line in serial.splitlines() if line.startswith('current-presentation:')]
    # The Mesa/Skia profile runs the real GPU WebContent fixture. Repeated CPU
    # component lifetimes belong to the separate current-engine Cxx profile.
    if lines != [prefix+'gpu']:
        raise RuntimeError('Missing unique current WebContent GPU presentation')
    return True


def native_guest_failure(serial):
    for line in serial.splitlines():
        if re.match(r'^\S*/skia/src/[^:]+:\d+: fatal error: ', line):
            return line
        if line.startswith(('native-smp error=', 'AluminOS: native-smp error=', 'panicked at ', 'VERIFICATION FAILED:', 'UNEXPECTED ERROR:', 'AluminOS: kernel panic at ', 'AluminOS: MESA GPU initialization failed:')) or line == 'AluminOS: TEST FAIL':
            return line
    return None


def exercise_usb_with_trace(qmp,trace,read,deadline,directory):
    import usb_input
    def progress():
        # USB waits can outlast the whole trace ring. Preserve the normal
        # capture cadence, deferring JSON/layout work until this phase ends.
        trace.collect(defer=True)
        return read()
    try:
        usb_input.exercise_storage(qmp,progress,deadline,directory)
        usb_input.hotplug(qmp,progress,deadline,directory)
        (directory/'usb-hotplug.json').write_text(json.dumps({'verified':True})+'\n')
        usb_input.network_reconnect(qmp,progress,deadline,directory)
        usb_input.verify_leds(qmp,directory,deadline,progress)
        usb_input.type_text(qmp,directory,(directory/'https/https-nonce').read_text().strip(),deadline,progress)
        usb_input.exercise_composite(qmp,progress,deadline,directory)
        usb_input.exercise_audio(progress,directory,deadline)
    finally:
        trace.flush()


def finish_device_diagnostics(qmp,trace,read,deadline,directory,profile,usb_root=False,managed=False):
    import usb_input
    import nvme_fixture
    import intel_gpu_fixture
    if profile or not (managed or usb_root or usb_input.enabled() or nvme_fixture.enabled() or intel_gpu_fixture.enabled()):
        return
    if 'system-shutdown completed' not in read():
        # The eraser probe clicks the desktop, after focused-window interactions.
        if usb_input.enabled():
            usb_input.verify_pen(qmp,directory,deadline,read)
        from browser_profile import shutdown
        shutdown(qmp,trace,directory,deadline)
    if usb_input.enabled():
        if not usb_input.controllers_stopped(read()):
            raise RuntimeError('USB controller did not complete normal shutdown')
        usb_input.verify_service(read(),http=True)


def checked_native_serial(serial):
    failure = native_guest_failure(serial)
    if failure is not None:
        raise RuntimeError('guest failure: '+failure)
    return serial


def native_vm_status(proc, qmp):
    try:
        status = qmp.call('query-status')
        if status.get('status') == 'shutdown':
            # QMP may publish shutdown just before isa-debug-exit reaps.
            try: proc.wait(timeout=1)
            except subprocess.TimeoutExpired: return status
            return None
        return status
    except (ConnectionError, EOFError) as error:
        # isa-debug-exit can close QMP between poll() and this request. Only a
        # reaped process permits falling through to the ordinary exit/evidence
        # validators; loss of QMP on a live VM remains a failure.
        try:
            proc.wait(timeout=1)
        except subprocess.TimeoutExpired:
            raise error
        return None


def validate_native_application_smp(serial):
    online = re.findall(r'^AluminOS: SMP ONLINE cpus=([0-9]+) mask=(0x[0-9a-f]+)$', serial, re.M)
    workers = re.findall(r'^AluminOS: CXX SMP workers-mask=(0x[0-9a-f]+) retired=([0-9]+)$', serial, re.M)
    if len(online) != 1 or len(workers) != 1:
        raise RuntimeError('Missing unique native application SMP execution evidence')
    cpus, mask = int(online[0][0]), int(online[0][1], 16)
    homes, retired = int(workers[0][0], 16), int(workers[0][1])
    if not 2 <= cpus <= 64 or mask != (1 << cpus) - 1 or not (homes & ~1) or homes & ~mask or retired < homes.bit_count():
        raise RuntimeError('Native application workers did not execute and retire on secondary CPUs')


def validate_mesa_result(code, serial):
    validate_native_application_smp(serial)
    lines = serial.splitlines()
    bar1 = 'AluminOS: GPU BAR1 CPU-to-CE/CE-to-CPU bytes=131072 pages=2 verified=1'
    if lines.count(bar1) != 1:
        raise RuntimeError('Missing bidirectional BAR1 CPU/GPU verification')
    topology = [line for line in lines if re.fullmatch(r'AluminOS: MESA topology=gsp sm=[1-9][0-9]* tpc=[1-9][0-9]* mp-per-tpc=[1-9][0-9]* warps=[1-9][0-9]* gpc=[1-9][0-9]*', line)]
    if len(topology) != 1:
        raise RuntimeError('Missing native GSP topology')
    identity = [line for line in lines if re.fullmatch(r'AluminOS: MESA identity=pci-gsp chipset=[0-9a-f]+ device=[0-9a-f]+ pci=[0-9a-f]{4}:[0-9a-f]{2}:[0-9a-f]{2}\.[0-7] classes=[0-9a-f]+(?:,[0-9a-f]+){5}', line)]
    if len(identity) != 1:
        raise RuntimeError('Missing native PCI/GSP identity')
    memory = re.findall(r'^AluminOS: MESA memory=fb-info-v2 physical=([0-9]+) heap=([0-9]+) free=([0-9]+) mappable=([0-9]+) native-heap=([0-9]+) native-free=([0-9]+) cpu-vram=false$', serial, re.M)
    if len(memory) != 1:
        raise RuntimeError('Missing native VRAM heap query')
    physical, heap, free, mappable, native_heap, native_free = map(int, memory[0])
    if not (0 < heap <= physical and 0 <= free <= heap and 0 <= mappable <= physical and 0 < native_heap <= physical and 0 <= native_free <= native_heap) or any(x % 1024 for x in (physical, heap, free, mappable, native_heap, native_free)):
        raise RuntimeError('Invalid native VRAM heap sizes')
    marker = 'AluminOS: MESA-GPU owner=retained tls=active gr=514 memory=12 nvkmd=pdev-budget-recreate exec=batch-split-wrap-readback engines=gr-compute-copy va=nvkmd-alias-rebind-reuse vram=nvkmd-roundtrip-fetch-release sync=binary-timeout-wake-reset shutdown=verified vulkan=scanout'
    video = 'AluminOS: MESA H264 decode=nvk-nvdec extent=128x128 planes=NV12 bytes=24576 pixels=verified'
    if marker not in lines or lines.count(video) != 1 or lines.index(video) > lines.index(marker):
        raise RuntimeError('Missing verified NVK H264 decoded pixels')
    frontend = [line for line in lines if line.startswith('AluminOS: MESA Vulkan physical ')]
    device = re.search(r' device=([0-9a-f]+) ', identity[0]).group(1)
    expected = [f'AluminOS: MESA Vulkan physical generation={i} device={device} heaps=2 types=2 shared=49152 valid=1' for i in range(2)]
    if frontend != expected or marker not in lines or not (lines.index(identity[0]) < lines.index(frontend[0]) < lines.index(frontend[1]) < lines.index(marker)):
        raise RuntimeError('Incomplete native Vulkan physical-device lifecycle')
    scanout = 'AluminOS: MESA scanout-import=exclusive alias-retained cancel-recreate=verified flip-retire=verified cpu-map=false'
    if lines.count(scanout) != 1 or lines.index(scanout) > lines.index(identity[0]):
        raise RuntimeError('Missing native scanout import and retirement verification')
    split = 'AluminOS: MESA scanout-submit=split pending-release=denied completion=once redundant-gr-fence=0'
    if lines.count(split) != 1 or not lines.index(scanout) < lines.index(split) < lines.index(identity[0]):
        raise RuntimeError('Missing split scanout ownership verification')
    owner = 'AluminOS: MESA owner-concurrency workers=3 allocations=24 gpu-submissions=24 verified=1'
    if lines.count(owner) != 1 or not lines.index(identity[0]) < lines.index(owner) < lines.index(frontend[0]):
        raise RuntimeError('Missing concurrent native owner verification')
    worker_compiler = 'AluminOS: MESA compiler-workers=3 compilations=6 stack-admission=automatic verified=1'
    if lines.count(worker_compiler) != 1 or not lines.index(owner) < lines.index(worker_compiler) < lines.index(frontend[0]):
        raise RuntimeError('Missing native worker shader compilation verification')
    execution = 'AluminOS: MESA execute=queued submissions=8 pending-free=denied pending-bind=denied receipts=stable fence=deferred'
    if lines.count(execution) != 1 or not lines.index(owner) < lines.index(execution) < lines.index(frontend[0]):
        raise RuntimeError('Missing asynchronous execution ownership verification')
    queued = 'AluminOS: MESA queued-hardware batches=32 inflight=8 pushes=32 descriptors=1056 wrap=verified gr=verified compute=verified ce=verified backpressure=verified refs=baseline'
    callbacks = 'AluminOS: MESA queued-callbacks capacity=8 prefix=verified backpressure=retry engine-switch=drained refs=retired loss=terminal'
    for check in (queued, callbacks):
        if lines.count(check) != 1 or not lines.index(execution) < lines.index(check) < lines.index(frontend[0]):
            raise RuntimeError('Missing bounded GPU queue verification')
    loss = 'AluminOS: MESA context-loss=wait-device-lost,wait-timeout,partial-signal terminal=verified'
    if lines.count(loss) != 1 or not lines.index(identity[0]) < lines.index(loss) < lines.index(frontend[0]):
        raise RuntimeError('Missing terminal native context-loss verification')
    sync = 'AluminOS: MESA sync=timeline64 monotonic=verified wake=verified lost-wait=bounded binary=preserved'
    deferred = 'AluminOS: MESA sync-deferred pending=separate binary-move=retained timeline64=verified poll-lock=free lost=propagated'
    if lines.count(deferred) != 1 or sync not in lines or not lines.index(identity[0]) < lines.index(deferred) < lines.index(sync):
        raise RuntimeError('Missing deferred Vulkan sync lifetime verification')
    metadata = 'AluminOS: MESA metadata-concurrency workers=3 alias-copies=36 dependency=verified reclaimed=1'
    if lines.count(metadata) != 1 or sync not in lines or not lines.index(sync) < lines.index(metadata) < lines.index(frontend[0]):
        raise RuntimeError('Missing concurrent nvkmd metadata and dependency verification')
    devices = [line for line in lines if line.startswith('AluminOS: MESA Vulkan device ')]
    expected_devices = [f'AluminOS: MESA Vulkan device generation={i} fill-copy-bytes=65536 verified=1 destroyed=true' for i in range(2)]
    if lines.count(sync) != 1 or devices != expected_devices or not lines.index(identity[0]) < lines.index(sync) < lines.index(frontend[0]):
        raise RuntimeError('Missing native timeline or Vulkan device execution')
    if not lines.index(frontend[0]) < lines.index(devices[0]) < lines.index(frontend[1]) < lines.index(devices[1]) < lines.index(marker):
        raise RuntimeError('Vulkan logical-device lifecycle order mismatch')
    direct = 'AluminOS: MESA direct-scanout frames=4 logical-pixels=1 restored=1 physical-visual=unverified'
    direct_indices = [i for i,line in enumerate(lines) if line.startswith('AluminOS: MESA direct-scanout ')]
    if len(direct_indices)!=2 or any(lines[i]!=direct for i in direct_indices):
        raise RuntimeError('Missing tiled direct-scanout pixel and retirement verification')
    for generation,index in enumerate(direct_indices):
        if not lines.index(frontend[generation]) < index < lines.index(devices[generation]):
            raise RuntimeError('Direct-scanout/device lifetime order mismatch')
    renders = [line for line in lines if line.startswith('AluminOS: MESA Vulkan render ')]
    expected_renders = [f'AluminOS: MESA Vulkan render generation={i} extent={64 + 32*i}x64 pixels={(64 + 32*i)*64} verified=1' for i in range(2)]
    if renders != expected_renders:
        raise RuntimeError('Incomplete Vulkan graphics pixel verification')
    for i in range(2):
        if not lines.index(frontend[i]) < lines.index(renders[i]) < lines.index(devices[i]):
            raise RuntimeError('Vulkan render/device lifetime order mismatch')
    composite = 'AluminOS: MESA composite frames=3 draws=12 alpha=verified motion=verified pixels=2304 upload-bytes=1056'
    composites = [index for index, line in enumerate(lines) if line.startswith('AluminOS: MESA composite ')]
    if len(composites) != 2 or any(lines[index] != composite for index in composites):
        raise RuntimeError('Missing Vulkan composition verification')
    for i, index in enumerate(composites):
        if not lines.index(frontend[i]) < index < lines.index(renders[i]):
            raise RuntimeError('Vulkan compositor/device lifetime order mismatch')
    texture = 'AluminOS: MESA texture retained=1 updates=3 upload-bytes=1056 pixels=verified'
    textures = [index for index, line in enumerate(lines) if line.startswith('AluminOS: MESA texture ')]
    if len(textures) != 2 or any(lines[index] != texture for index in textures):
        raise RuntimeError('Missing retained Vulkan texture damage verification')
    for i, index in enumerate(textures):
        if not lines.index(frontend[i]) < index < lines.index(renders[i]):
            raise RuntimeError('Vulkan texture/device lifetime order mismatch')
    validate_vulkan_outputs(serial)
    multi = [line for line in lines if line.startswith('AluminOS: MESA desktop-outputs ')]
    if len(multi)!=1:
        raise RuntimeError('Missing multi-output compositor verification')
    match=re.fullmatch(r'AluminOS: MESA desktop-outputs count=([1-4]) rounds=12 overlap=(0|12) upload-bytes=4096 textures=shared pixels=verified',multi[0])
    if not match or int(match[2])!=(12 if int(match[1])>1 else 0) or f'AluminOS: MESA Vulkan outputs={match[1]} generation=0 readback=each-scanout verified=1' not in lines:
        raise RuntimeError('Invalid multi-output compositor verification')

    presentations = [line for line in lines if line.startswith('AluminOS: MESA Vulkan present ')]
    if len(presentations) != 2:
        raise RuntimeError('Missing Vulkan scanout presentations')
    previous_stamp = 0
    for generation, line in enumerate(presentations):
        match = re.fullmatch(r'AluminOS: MESA Vulkan present generation=(\d+) extent=(\d+)x(\d+) pitch=(\d+) pixels=(\d+) stamp=(\d+) cpu-copy=0 verified=1', line)
        if not match:
            raise RuntimeError('Invalid Vulkan scanout verification')
        gen, width, height, pitch, pixels, stamp = map(int, match.groups())
        if gen != generation or not (0 < width <= 8192 and 0 < height <= 8192) or pitch < width * 4 or pitch % 64 or pixels != width * height or stamp <= previous_stamp:
            raise RuntimeError('Invalid Vulkan scanout extent or retirement timestamp')
        if not lines.index(renders[generation]) < lines.index(line) < lines.index(devices[generation]):
            raise RuntimeError('Vulkan scanout/device lifetime order mismatch')
        previous_stamp = stamp
    resources = [line for line in lines if line.startswith('AluminOS: MESA Vulkan resources ')]
    if resources != [f'AluminOS: MESA Vulkan resources generation={i} vram-restored=1' for i in range(2)]:
        raise RuntimeError('Vulkan resources did not restore the native VRAM budget')
    if not lines.index(devices[0]) < lines.index(resources[0]) < lines.index(frontend[1]) < lines.index(devices[1]) < lines.index(resources[1]) < lines.index(marker):
        raise RuntimeError('Vulkan VRAM restoration order mismatch')
    desktop = [line for line in lines if line.startswith('AluminOS: MESA desktop frame=')]
    if len(desktop) != 5:
        raise RuntimeError('Missing real Desktop Vulkan presentations')
    uploaded_total = 0
    desktop_extent = None
    for i, line in enumerate(desktop):
        match = re.fullmatch(r'AluminOS: MESA desktop frame=(\d+) extent=(\d+)x(\d+) upload-bytes=(\d+) textures=(\d+) draws=(\d+) pixels=verified stamp=(\d+)', line)
        if not match:
            raise RuntimeError('Invalid Desktop scanout verification')
        frame, width, height, uploaded, textures, draws, stamp = map(int, match.groups())
        if frame != i or not 0 < width <= 8192 or not 0 < height <= 8192 or not draws or stamp <= previous_stamp:
            raise RuntimeError('Invalid Desktop frame geometry or retirement')
        if desktop_extent is not None and desktop_extent != (width, height):
            raise RuntimeError('Desktop qualification changed output unexpectedly')
        desktop_extent = (width, height)
        if (i in (1, 3, 4) and uploaded != 0) or (i == 2 and not 0 < uploaded <= 4096) or (i == 0 and not uploaded):
            raise RuntimeError('Desktop movement or update uploaded unexpected pixels')
        if textures != (3 if i < 2 else 2 if i < 4 else 0):
            raise RuntimeError('Desktop texture lifetime mismatch')
        if not lines.index(resources[1]) < lines.index(line) < lines.index(marker):
            raise RuntimeError('Desktop presentation lifecycle mismatch')
        previous_stamp = stamp
        uploaded_total += uploaded
    transient = 'AluminOS: MESA desktop-transient frames=2 clipped=verified motion=zero-upload clear=reclaimed'
    if lines.count(transient) != 1 or not lines.index(desktop[-1]) < lines.index(transient) < lines.index(marker):
        raise RuntimeError('Missing transient image GPU verification')
    handoff = 'AluminOS: MESA desktop-handoff frames=5 producer=independent inputs=released-before-retirement'
    if lines.count(handoff) != 1 or not lines.index(desktop[-1]) < lines.index(handoff) < lines.index(marker):
        raise RuntimeError('Missing independent Desktop composition handoff')
    queue = 'AluminOS: MESA desktop-queue frames=5 submit=deferred commands=retained retirement=fence-poll'
    if lines.count(queue) != 1 or not lines.index(desktop[-1]) < lines.index(queue) < lines.index(marker):
        raise RuntimeError('Missing asynchronous Desktop command retention proof')
    desktop_done = f'AluminOS: MESA desktop frames=5 upload-bytes={uploaded_total} motion=zero-upload resize=zero-upload close=reclaimed scanout=verified vram-restored=1'
    if lines.count(desktop_done) != 1 or not lines.index(desktop[-1]) < lines.index(desktop_done) < lines.index(marker):
        raise RuntimeError('Missing Desktop resource restoration')
    motion = summarize_mesa_motion(serial)
    if tuple(motion['extent']) != desktop_extent:
        raise RuntimeError('Compositor motion output differs from qualified Desktop')
    motion_lines = [line for line in lines if line.startswith('AluminOS: MESA motion ')]
    motion_done = [line for line in lines if line.startswith('AluminOS: MESA motion-done ')]
    if len(motion_done) != 1 or not lines.index(desktop_done) < lines.index(motion_lines[0]) < lines.index(motion_lines[-1]) < lines.index(motion_done[0]) < lines.index(marker):
        raise RuntimeError('Compositor motion lifecycle mismatch')
    compiler = [line for line in lines if line == 'AluminOS: MESA compiler=nak sm=86 store-variants=3 qmd-version=3 program-address-bits=49 deterministic=true unwind-drops=1 nil=linear-tiled-mips-copy-recovery gpu-executed=false']
    entry = [line for line in lines if re.fullmatch(r'AluminOS: CXX entry=0 constructors=[1-9][0-9]* tls=[1-9][0-9]* thread=[1-9][0-9]* returned=true', line)]
    if code != 33 or lines.count(marker) != 1 or len(compiler) != 1 or len(entry) != 1 or lines.count('AluminOS: TEST PASS') != 1 or 'AluminOS: TEST FAIL' in lines:
        raise RuntimeError('Incomplete native Mesa/GPU runtime qualification')
    if not lines.index(topology[0]) < lines.index(identity[0]) < lines.index(marker) < lines.index(compiler[0]) < lines.index(entry[0]) < lines.index('AluminOS: TEST PASS'):
        raise RuntimeError('Native Mesa/GPU qualification order mismatch')
    return motion


def validate_vulkan_outputs(serial):
    lines = serial.splitlines()
    totals = [line for line in lines if line.startswith('AluminOS: MESA Vulkan outputs=')]
    if len(totals) != 2:
        raise RuntimeError('Missing Vulkan output enumeration')
    count = None
    for generation, line in enumerate(totals):
        match = re.fullmatch(r'AluminOS: MESA Vulkan outputs=([1-4]) generation=([01]) readback=each-scanout verified=1', line)
        if not match or int(match[2]) != generation or (count is not None and int(match[1]) != count):
            raise RuntimeError('Invalid Vulkan output enumeration')
        count = int(match[1])
    outputs = [line for line in lines if line.startswith('AluminOS: MESA Vulkan output=')]
    if len(outputs) != 2 * (count - 1):
        raise RuntimeError('Missing Vulkan output readback')
    seen = set()
    stamps = {}
    for line in outputs:
        match = re.fullmatch(r'AluminOS: MESA Vulkan output=(\d+) generation=([01]) extent=(\d+)x(\d+) pitch=(\d+) pixels=(\d+) stamp=(\d+) cpu-copy=0 verified=1', line)
        if not match:
            raise RuntimeError('Invalid Vulkan output readback')
        output, generation, width, height, pitch, pixels, stamp = map(int, match.groups())
        if not 0 < output < count or (output,generation) in seen or not 0 < width <= 8192 or not 0 < height <= 8192 or pitch < width*4 or pitch % 64 or pixels != width*height or stamp <= stamps.get(output,0):
            raise RuntimeError('Invalid Vulkan output geometry or retirement')
        if not lines.index(line) < lines.index(totals[generation]) or (generation and lines.index(line) < lines.index(totals[0])):
            raise RuntimeError('Vulkan output generation order mismatch')
        seen.add((output,generation));stamps[output]=stamp


def validate_retained_result(code, serial):
    lines = serial.splitlines()
    if lines.count('AluminOS: HDA retained restarts=2 pcm=refilled stopped=true')!=1:
        raise RuntimeError('Missing retained HDA restart and retirement')
    outputs = [re.fullmatch(r'AluminOS: NVIDIA retained-outputs count=([0-9]+) rounds=12 overlap=([0-9]+) duplicate=denied pending-free=denied stale=denied reacquire=independent', line)
               for line in lines if line.startswith('AluminOS: NVIDIA retained-outputs ')]
    if len(outputs) != 1 or outputs[0] is None:
        raise RuntimeError('Missing independent output ownership evidence')
    count, overlap = map(int, outputs[0].groups())
    if not 1 <= count <= 4 or overlap != (12 if count > 1 else 0):
        raise RuntimeError('Invalid independent output overlap evidence')
    gr = 'AluminOS: NVIDIA retained-gr class=c797 vm=independent submissions=1026 ce-scanout=coexisting'
    memory = 'AluminOS: NVIDIA retained-memory allocations=12 cpu-map=direct commands=resident free-reuse=verified stale=denied'
    if lines.count('AluminOS: NVIDIA retained-vram views=verified tiled=verified raw-compressed=verified') != 1:
        raise RuntimeError('Missing retained virtual-address and VRAM qualification')
    if lines.count(memory) != 1:
        raise RuntimeError('Missing retained memory resource evidence')
    if lines.count(gr) != 1:
        raise RuntimeError('Missing independent retained GR queue evidence')
    records = [re.fullmatch(r'AluminOS: NVIDIA retained mode=([0-9]+)x([0-9]+) frames=1026 source-release=verified lifetime=after-prepare', line)
               for line in lines if line.startswith('AluminOS: NVIDIA retained ')]
    if code != 33 or lines.count('AluminOS: TEST PASS') != 1 or 'AluminOS: TEST FAIL' in lines:
        raise RuntimeError('Retained NVIDIA display failed')
    if len(records) != 1 or records[0] is None or any(not 1 <= int(n) <= 8192 for n in records[0].groups()):
        raise RuntimeError('Missing retained display presentation evidence')
    uploads = [re.fullmatch(r'AluminOS: NVIDIA uploads engine=ce frames=1026 readbacks=1026 staging=owned-dma cpu-copies=1 total-ns=([0-9]+) max-ns=([0-9]+)',line)
               for line in lines if line.startswith('AluminOS: NVIDIA uploads ')]
    if len(uploads)!=1 or uploads[0] is None:
        raise RuntimeError('Missing retained CE upload/readback evidence')
    total, maximum = map(int, uploads[0].groups())
    if not 0 < maximum <= total <= maximum*1026:
        raise RuntimeError('Invalid retained CE transfer timings')
    stops = [re.fullmatch(r'AluminOS: NVIDIA shutdown pending-source=released reclaimed-buffers=([0-9]+) reclaimed-bytes=([0-9]+) firmware=unloaded reset=verified dma=disabled', line)
             for line in lines if line.startswith('AluminOS: NVIDIA shutdown ')]
    if len(stops) != 1 or stops[0] is None:
        raise RuntimeError('Missing retained display shutdown evidence')
    count, size = map(int, stops[0].groups())
    if count <= 0 or size < count*4096 or size % 4096:
        raise RuntimeError('Invalid retained display reclaimed backing')
    if not lines.index(memory) < lines.index(records[0][0]) < lines.index(gr) < lines.index(uploads[0][0]) < lines.index(stops[0][0]) < lines.index('AluminOS: TEST PASS'):
        raise RuntimeError('Retained shutdown must follow uploads and precede success')



def qemu_launch_command(args, *, benchmark=False):
    # chrt execs the same owned PID before QEMU creates any helper threads.
    # Keep the runner's own inherited scheduling policy unchanged.
    return ['/usr/bin/chrt','--other','0',*args] if benchmark else list(args)


def normalize_owned_qemu_scheduler(proc,qmp,directory):
    status=qmp.call('query-status')
    if status.get('running') is not False or status.get('status') not in ('prelaunch','paused'):
        raise RuntimeError('scheduler admission requires stopped owned QEMU')
    command=proc.args
    executable=command[3] if command[:3]==['/usr/bin/chrt','--other','0'] else command[0]
    normalize_scheduler(proc.pid,os.getpid(),executable,directory/'host-scheduling.json')


def admit_owned_qemu(proc,qmp,pinning,directory,*,benchmark=False):
    """Shared stopped-VM host placement policy for native and Linux guests."""
    slirp=directory/'lib/libslirp.so.0'
    if slirp.is_file():
        mappings=Path(f'/proc/{proc.pid}/maps').read_text()
        (directory/'qemu-maps.txt').write_text(mappings)
        if not any(line.endswith(str(slirp)) for line in mappings.splitlines()):
            raise RuntimeError('QEMU did not load the selected libslirp snapshot')
    if pinning is not None:
        pin_owned_qemu(proc,qmp,pinning,directory)
    if benchmark:
        normalize_owned_qemu_scheduler(proc,qmp,directory)


def pin_owned_qemu(proc,qmp,pinning,directory,record_name='host-affinity.json'):
    if not re.fullmatch(r'[0-9]+(?:,[0-9]+)*:[0-9]+',pinning):
        raise ValueError('invalid vCPU:emulator placement')
    cpus,io=pinning.split(':');cpus=[int(cpu) for cpu in cpus.split(',')];io=int(io)
    status=qmp.call('query-status')
    if status.get('running') is not False or status.get('status') not in ('prelaunch','paused'):
        raise RuntimeError('affinity requires stopped QEMU before cont')
    request=dict(parent_pid=os.getpid(),cpus=cpus,io=io,executable='qemu-system-x86_64',
                 qmp={'return':qmp.call('query-cpus-fast')})
    apply_affinity(proc.pid,request,directory/record_name,
                   original_record=directory/'host-affinity.json' if record_name!='host-affinity.json' else None)


def observation_motion(layout,outputs=None):
    from scanout_drag import Drag,point_events
    if outputs is not None and len(outputs)>1:
        view=layout['focused'];x,y,w,h=layout['windows'][view];extent=layout['output']
        positions=[]
        for ox,oy,ow,oh in outputs:
            if w>ow or h>oh-40:continue
            px=ox+min(32,(ow-w)//2);py=oy+40+min(32,(oh-40-h)//2)
            positions.append((px,py,min(16,ox+ow-w-px)))
        if len(positions)>1:
            started=None
            def across():
                nonlocal started
                now=time.monotonic_ns()
                if started is None:
                    started=now
                    return point_events(x+20,y+18,extent)+[{'type':'btn','data':{'button':'left','down':True}}]
                elapsed=(now-started)/1_000_000_000
                index=int(elapsed//10)%len(positions);phase=elapsed%10
                px,py,amplitude=positions[index]
                if phase<8:
                    wave=phase%2;px+=amplitude*(wave if wave<=1 else 2-wave)
                else:
                    nx,ny,_=positions[(index+1)%len(positions)];mix=(phase-8)/2
                    px+=(nx-px)*mix;py+=(ny-py)*mix
                return point_events(round(px)+20,round(py)+18,extent)
            return across
    drag=None
    def tick():
        nonlocal drag
        if drag is None or drag.finished:
            drag=Drag(layout,time.monotonic_ns(),duration_ns=8_000_000_000,rate=60)
            return drag.begin()
        return drag.step(time.monotonic_ns())
    return tick


def prepare_observation_motion(qmp,trace,outputs,directory):
    from scanout_drag import point_events
    layout=trace.layouts.current
    if outputs is not None and len(outputs)>1:
        view=layout['focused'];x,y,w,h=layout['windows'][view]
        width=min(w,min(o[2]-64 for o in outputs));height=min(h,min(o[3]-96 for o in outputs))
        if width<320 or height<240:raise ValueError('monitor too small for window observation')
        if (width,height)!=(w,h):
            target=(x,y,width,height)
            events=[point_events(x+w-6,y+h-6,layout['output']),
                    [{'type':'btn','data':{'button':'left','down':True}}],
                    point_events(x+width-6,y+height-6,layout['output']),
                    [{'type':'btn','data':{'button':'left','down':False}}]]
            (directory/'observation-resize.json').write_text(json.dumps(dict(view=view,before=[x,y,w,h],target=target,inputs=events),indent=2))
            for packet in events:
                qmp.call('input-send-event',{'events':packet});time.sleep(.1)
            deadline=time.monotonic()+10
            while True:
                trace.collect(force=True);updated=trace.layouts.current
                if updated['sequence']>layout['sequence'] and tuple(updated['windows'].get(view,()))==target:
                    layout=updated;break
                if time.monotonic()>=deadline:raise RuntimeError('observation resize was not presented')
                time.sleep(.05)
    return observation_motion(layout,outputs)


def hold_vm_observation(directory, proc, fixture, qmp, motion=None, prepare=None, *, resume=True):
    """Keep a qualified VM alive until its operator explicitly releases it.

    A release records only the end of observation, never visual acceptance.
    The unique run directory prevents a previous release ending a new session.
    """
    release = directory/'observation-release'
    ready = directory/'observation-ready.json'
    if release.exists():
        raise RuntimeError('Observation release exists before readiness')
    if proc.poll() is not None or (fixture is not None and fixture.poll() is not None):
        raise RuntimeError('VM or fixture exited before observation')
    # The immutable diagnostic capture pauses the VM before validation.
    if resume:qmp.call('cont')
    if not qmp.call('query-status').get('running'):
        raise RuntimeError('VM is not running before observation')
    if prepare is not None:motion=prepare()
    ready.write_text(json.dumps({'qemu_pid':proc.pid, 'release_path':str(release),
                                'physical_visual_verified':False},indent=2))
    print(f'VM observation ready: {ready}; waiting for {release}',flush=True)
    next_status=0
    try:
        while not release.exists():
            if proc.poll() is not None or (fixture is not None and fixture.poll() is not None):
                raise RuntimeError('VM or fixture exited during observation')
            if time.monotonic()>=next_status:
                status=qmp.call('query-status')
                if not status.get('running'):
                    raise RuntimeError(f'VM stopped during observation: {status}')
                next_status=time.monotonic()+1
            if motion is not None:
                events=motion()
                if events:qmp.call('input-send-event',{'events':events})
            time.sleep(.01 if motion is not None else 1)
    finally:
        if motion is not None and proc.poll() is None:
            failed = sys.exc_info()[0] is not None
            try:
                qmp.call('input-send-event',{'events':[{'type':'btn','data':{'button':'left','down':False}}]})
            except OSError:
                # A closing QMP socket must not hide the observation failure.
                if not failed:raise
    (directory/'observation-ended.json').write_text(json.dumps({'released':True,
        'physical_visual_verified':False},indent=2))


def hold_game_observation(directory, proc, qmp):
    # Input qualification ends with the console open on the start map.
    from input_check import toggle_console
    toggle=lambda:toggle_console(qmp)
    toggle()
    hold_vm_observation(directory,proc,None,qmp,resume=False,
        motion=lambda:[{'type':'rel','data':{'axis':'x','value':1}}])
    toggle() # Restore console input for the normal checked quit sequence.



def base_arguments(directory,qmp_path):
    import intel_gpu_fixture
    gpu_arguments = intel_gpu_fixture.arguments() if intel_gpu_fixture.enabled() else [
        '-device', 'pcie-root-port,id=gpuport,bus=pcie.0,addr=0x2,chassis=1',
        '-device', f'vfio-pci,host={GPU},bus=gpuport,addr=0x0,multifunction=on,rombar=0',
        '-device', f'vfio-pci,host={AUDIO},bus=gpuport,addr=0x0.1']
    args = ['/usr/bin/qemu-system-x86_64', '-machine', 'q35', '-accel', 'kvm', '-cpu', 'host,migratable=off,invtsc=on,vmware-cpuid-freq=on,tsc-deadline=on,enforce',
            '-m', '1024', '-smp', '4', '-display', 'none', '-nic', 'none', '-S',
            '-drive', 'if=pflash,format=raw,readonly=on,file=/usr/share/edk2/x64/OVMF_CODE.4m.fd',
            '-drive', f'if=pflash,format=raw,file={directory}/VARS.fd',
            *gpu_arguments,
            '-qmp', f'unix:{qmp_path},server=on,wait=off',
            '-serial', f'file:{directory}/serial.log', '-monitor', 'none',
            '-device', 'isa-debug-exit,iobase=0xf4,iosize=0x04', '-no-reboot']
    return args


def uart_arguments(args, directory):
    run('python3', str(Path(__file__).resolve().parents[1]/'board/qemu-q35/spcr.py'), str(directory))
    args = args.copy()
    serial_index = args.index('-serial')
    del args[serial_index:serial_index+2]
    uart = (directory/'uart.args').read_text().splitlines()
    uart[uart.index('stdio,id=uart')] = f'file,id=uart,path={directory}/serial.log'
    return args + uart


def root_disk_arguments(path):
    return ['-drive', f'if=none,id=rootfs,format=raw,cache=writeback,file={path}',
            '-device', 'virtio-blk-pci,disable-legacy=on,disable-modern=off,drive=rootfs']


def qemu_block_trace_arguments(directory, root_volume=None, *, enabled=False):
    """Host block-request evidence only for the existing vkQuake timing mode."""
    if not enabled and (root_volume is None or not (root_volume.game and root_volume.gpu_timing)):
        return []
    events = directory/'qemu-block-events'
    events.write_text('virtio_blk_handle_read\nvirtio_blk_rw_complete\nvirtio_blk_req_complete\n')
    # QEMU owns the backend output; retain it beside command.json and serial.log.
    # The pinned QEMU log trace backend adds request timestamps only when
    # message_with_timestamp is enabled; event order alone cannot time I/O.
    return ['-msg', 'timestamp=on', '-trace', f'events={events},file={directory}/qemu-block.trace']


def finish_game(qmp, read_serial, directory, observe, hold):
    """Timedemo finishes directly; interactive qualification is explicitly observed."""
    from input_check import exercise, send_command
    try:
        if observe:
            exercise(qmp, read_serial, directory)
            hold()
    finally:
        # Attempt orderly application teardown even if interactive checks fail.
        send_command(qmp,'quit')


def vm(directory, seconds, esp=None, native_probe=False, pinning=None, drag_seconds=30, browser_animation=False, browser_windows=False, browser_observe=False, browser_scroll=False, browser_video=False, video_stability=None, root_volume=None, usb_ethernet=None, journal_peer=None):
    import shutil
    directory.mkdir()
    chronology = SerialChronology(directory)
    chronology.mark('cycle-start')
    shutil.copyfile('/usr/share/edk2/x64/OVMF_VARS.4m.fd', directory/'VARS.fd')
    # A short socket path avoids AF_UNIX's 108-byte limit.
    qmp_path = Path(f'/run/aluminos-vfio-{os.getpid()}.sock')
    args = base_arguments(directory,qmp_path)
    observation_qmp=qmp_path.with_suffix('.observe.sock')
    import intel_gpu_fixture
    if browser_video and intel_gpu_fixture.enabled():
        args += ['-audiodev', f'wav,id=videoaudio,timer-period=1000,path={directory}/hda.wav,out.frequency=48000,out.channels=2,out.format=s16',
                 '-device', 'ich9-intel-hda,id=azalia', '-device', 'hda-output,bus=azalia.0,audiodev=videoaudio']
    if browser_observe:
        # Allow the operator to send normal seat input while the validator
        # retains its own independent event stream and QMP connection.
        args += ['-qmp',f'unix:{observation_qmp},server=on,wait=off']
    require_hda = 'ich9-intel-hda,id=azalia' in args or any(arg.startswith(f'vfio-pci,host={AUDIO},') for arg in args)
    video_options = {'seconds': json.loads(Path(video_stability).read_text())['seconds']} if video_stability else {'require_hda': require_hda}
    browser = native_probe == 'browser'
    mesa = native_probe == 'mesa'
    game = native_probe == 'game'
    intel = native_probe == 'intel'
    system = browser or game or intel
    network = system or mesa
    if native_probe:
        (directory/'dma-host.json').write_text(json.dumps(dma_environment(), indent=2))
        # Native probes require the real isa-debug-exit process status.
        # -no-shutdown keeps recent QEMU alive after that shutdown request.
        if browser and diagnostic_request() not in TERMINAL_DIAGNOSTICS: args += ['-no-shutdown']
        frozen = directory/'esp'
        # Independent CoW snapshot: no writable alias to the published image,
        # and no repeated userspace copy of the 300+ MiB kernel on Btrfs.
        run('cp','-a','--reflink=auto',str(esp)+'/.' ,str(frozen))
        manifest = validate_native_esp(frozen, Path(__file__).resolve().parents[1], system, mesa)
        (directory/'image-manifest.json').write_text(json.dumps(manifest, indent=2))
        esp = frozen
        args = uart_arguments(args, directory)
    fixture = None
    if network:
        args = browser_arguments(args, relative_pointer=game, usb_ethernet=usb_ethernet)
        import usb_input
        import nvme_fixture
        args += nvme_fixture.arguments(directory)+usb_input.storage_arguments(directory)+usb_input.audio_arguments(directory)
        root = Path(__file__).resolve().parents[1]
        run('python3',str(root/'toolchains/qemu/slirp/rom-snapshot.py'),str(BROWSER_ROMS),str(directory/'roms'),str(directory/'roms.json'))
        (directory/'lib').mkdir()
        shutil.copyfile(BROWSER_SLIRP,directory/'lib/libslirp.so.0')
        args += ['-L',str(directory/'roms')]
        fixture_path = directory/'https'
        fixture_script = Path(__file__).resolve().parents[1]/'xtask/https_fixture.py'
        run('python3', str(fixture_script), 'prepare', str(fixture_path))
        if root_volume is not None and root_volume.profile:
            (fixture_path/'https-nonce').write_text(root_volume.nonce)
            (fixture_path/'ext4-profile-phase').write_text(root_volume.phase)
        # Keep private ephemeral keys private, while allowing the invoking
        # checkout owner to collect the run evidence after this root-only VM.
        owner = Path(__file__).resolve().parents[1].stat()
        for path in [fixture_path, *fixture_path.iterdir()]:
            os.chown(path, owner.st_uid, owner.st_gid)
        for name in ['https-root.der', 'https-nonce']:
            shutil.copyfile(fixture_path/name, esp/name)
        (esp/'boot-time').write_bytes(int(time.time()).to_bytes(8, 'little'))
        # Record the actual immutable boot inputs, including this invocation's TLS roots.
        manifest = validate_native_esp(esp, Path(__file__).resolve().parents[1], system, mesa)
        (directory/'image-manifest.json').write_text(json.dumps(manifest, indent=2))
    if esp is not None and not system:
        args += ['-drive', f'if=none,id=esp,format=raw,readonly=on,file=fat:ro:{esp}',
                 '-device', 'virtio-blk-pci,drive=esp']
    if system:
        application='intel-offscreen' if intel else 'vkquake' if game else 'browser'
        import intel_gpu_fixture
        intel_vbt = intel_gpu_fixture.stage_wiring(esp)
        stage_application_request(esp,application)
        diagnostic=diagnostic_request()
        args += block_arguments(directory, diagnostic)
        stage_diagnostic(esp,application,diagnostic)
        browser_url=('https://www.google.com/' if usb_ethernet else 'https://aluminos.test/browser') if browser else None
        if browser_url is not None:stage_browser_url(esp,browser_url)
        read_diagnostic=bool(root_volume is not None and root_volume.read_diagnostic)
        if read_diagnostic:
            from ext4_read_diagnostic import stage_request
            stage_request(esp)
        network_mode = "auto" if usb_ethernet else usb_input.network_mode()
        usb_input.stage_network_selection(esp, network_mode)
        nvme_fixture.stage_request(esp)
        import intel_gpu_fixture
        peer = stage_control(esp, args, journal_peer) if journal_peer else None
        sntp = stage_sntp(esp)
        manifest=validate_native_esp(esp,Path(__file__).resolve().parents[1],True,False,application,browser_url,read_diagnostic,network_selection=network_mode,nvme_request=nvme_fixture.request_payload(),control_peer=peer,diagnostic=diagnostic,sntp=sntp,intel_vbt=intel_vbt)
        (directory/'image-manifest.json').write_text(json.dumps(manifest,indent=2))
        (directory/'application.json').write_text(json.dumps({'application':application},indent=2))
        if root_volume is None: raise RuntimeError('browser requires its owned persistent root volume')
        root_volume.prepare_boot(esp,directory)
        args += root_volume.arguments(boot_first=True)
        args += ['-boot', 'strict=on']
    args += qemu_block_trace_arguments(directory, root_volume)
    args = qemu_launch_command(args,benchmark=game)
    (directory/'command.json').write_text(json.dumps(args, indent=2))
    physical_configuration = None
    if isinstance(usb_ethernet, str):
        physical_configuration = Path('/sys/bus/usb/devices') / usb_ethernet / 'bConfigurationValue'
        host_configuration = physical_configuration.read_text().strip()
    qmp = None
    with (directory/'qemu.stderr.log').open('w') as err, (directory/'qmp.jsonl').open('w') as log:
        proc = None
        try:
            if network and not game and not usb_ethernet:
                with ExitStack() as logs:
                    fixture_log = logs.enter_context((fixture_path/'server.stderr.log').open('w'))
                    requests = logs.enter_context((fixture_path/'requests.log').open('w')) if diagnostic in SMP_HTTP_DIAGNOSTICS else fixture_log
                    fixture_environment=dict(os.environ)
                    if video_stability:fixture_environment['ALUMINOS_VIDEO_STABILITY_MANIFEST']=str(video_stability)
                    fixture = subprocess.Popen(['python3',str(fixture_script),'serve_stress' if diagnostic == 'smp-http-stress' else 'serve_worker' if browser and diagnostic == 'smp-foreign' else 'serve_system_desktop' if browser and diagnostic == 'local-desktop' else 'serve_browser' if browser else 'serve',str(fixture_path)], stdout=requests,stderr=fixture_log,env=fixture_environment)
                deadline = time.monotonic()+5
                while not (fixture_path/'ready').exists():
                    if fixture.poll() is not None or time.monotonic()>deadline:
                        raise RuntimeError('Browser HTTPS fixture failed to become ready')
                    time.sleep(.05)
            environment = dict(os.environ)
            for name in ['LD_PRELOAD','LD_AUDIT','LD_LIBRARY_PATH']: environment.pop(name,None)
            if network: environment['LD_LIBRARY_PATH']=str(directory/'lib')
            if usb_input.audio_enabled():
                import audio_capture_timing
                environment=audio_capture_timing.environment(directory,environment)
            proc = subprocess.Popen(args, stdout=err, stderr=err,env=environment)
            import intel_gpu_fixture
            intel_gpu_fixture.started(proc)
            chronology.mark('qemu-started')
            deadline = time.monotonic()+15
            while not qmp_path.exists():
                if proc.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError(f'QEMU did not open QMP; see {directory}')
                time.sleep(.1)
            qmp = QMP(qmp_path, log)
            import usb_input
            if browser and usb_input.enabled() and usb_input.relative_pointer(): qmp = usb_input.RelativeQMP(qmp, directory)
            admit_owned_qemu(proc,qmp,pinning,directory,benchmark=game)
            chronology.mark('qmp-cont-requested')
            qmp.call('cont')
            chronology.mark('qmp-cont-completed')
            deadline = time.monotonic()+seconds
            if browser:
                from runtime_diagnostics import exercise_display, exercise_input
                exercise_display(qmp, diagnostic, lambda: checked_native_serial(chronology.read()), deadline, directory)
                exercise_input(qmp, diagnostic, lambda: checked_native_serial(chronology.read()), deadline)
            if browser and diagnostic == 'smp-foreign':
                from runtime_diagnostics import exercise_foreign_input
                exercise_foreign_input(qmp, chronology.read, deadline, fixture_path)
            if browser and diagnostic in TERMINAL_DIAGNOSTICS:
                status = proc.wait(timeout=seconds)
                if diagnostic in NVIDIA_DIAGNOSTICS:
                    serial=chronology.read()
                    if diagnostic in ('nvidia-inventory','nvidia-compute'):
                        validate_native_result(status,serial,require_nak=diagnostic=='nvidia-compute')
                    elif diagnostic=='nvidia-retained':
                        validate_retained_result(status,serial)
                    else:
                        motion=validate_mesa_result(status,serial)
                        (directory/'compositor-motion.json').write_text(json.dumps(motion,indent=2))
                        if diagnostic=='skia-nvidia':
                            validate_skia_result(serial)
                            validate_skia_video_result(serial)
                    return dict(diagnostic=diagnostic,guest_exit_status=status)
                return verify_terminal(chronology.read(), diagnostic, 'x86_64', status, fixture_path)
            if browser or game:
                sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'tests/desktop-ux'))
                from trace_reader import Collector
                class TraceSession:
                    def serial(self): return checked_native_serial((directory/'serial.log').read_text())
                    def call(self,command,arguments): return qmp.call(command,arguments)
                trace=Collector(TraceSession(),directory/'trace')
            if usb_ethernet:
                from browser_profile import page_presented, shutdown
                from gpu_samples import final_snapshot_descriptor, capture_arguments, verify_snapshot
                boundary = 0
                while time.monotonic() < deadline:
                    trace.collect()
                    serial = checked_native_serial((directory/'serial.log').read_text())
                    if 'AluminOS: current-browser title=Google' not in serial.splitlines():
                        boundary = trace.sequence or 0
                    elif trace.layouts.current and page_presented(trace.events,trace.layouts.current['focused'],boundary):
                        break
                    time.sleep(.05)
                else:
                    raise RuntimeError('Google page did not reach completed scanout via USB Ethernet')
                if browser_observe:
                    hold_vm_observation(directory, proc, fixture, qmp, resume=False)
                    deadline = time.monotonic() + seconds
                lifecycle = shutdown(qmp, trace, directory, deadline)
                trace.collect(force=True)
                events = [json.loads(row) for row in (directory/'trace/events.jsonl').read_text().splitlines()]
                descriptor = final_snapshot_descriptor((directory/'serial.log').read_text(),events)
                pixels = directory/'browser-final-scanout.bin'
                qmp.call('memsave',capture_arguments(descriptor,str(pixels.resolve())))
                verify_snapshot(pixels.read_bytes(),descriptor)
                (directory/'usb-ethernet-browser.json').write_text(json.dumps(dict(url=browser_url,snapshot=descriptor,shutdown=lifecycle),indent=2))
                qmp.call('quit')
                if proc.wait(timeout=10) != 0:
                    raise RuntimeError('USB Ethernet browser VM failed to exit')
                return
            if browser:
                injected_at = None
                drag=None
                animation_navigated=False
                animation_placed=False
                animation_stop_sent=False
                drag_receipts=[]
                window_result=None;scroll_result=None;video_result=None;drag_cutoff=None
                while time.monotonic() < deadline:
                    if proc.poll() is not None or fixture.poll() is not None:
                        raise RuntimeError('Browser VM or HTTPS fixture exited prematurely')
                    trace.collect(defer=drag is not None)
                    if drag is None:
                        serial=checked_native_serial((directory/'serial.log').read_text())
                    if injected_at is None:
                        try:
                            validate_browser_startup(serial)
                        except RuntimeError:
                            pass
                        else:
                            from scanout_drag import ready as drag_ready
                            if not nvme_fixture.probe_ready(serial) or not drag_ready(trace.layouts.current):
                                time.sleep(.01)
                                continue
                            if diagnostic == 'idle-counters':
                                measure_static_desktop(chronology.read,deadline,directory)
                            if usb_input.enabled():
                                exercise_usb_with_trace(qmp,trace,chronology.read,deadline,directory)
                            injected_at=len(serial)
                            inject_browser_input(proc,qmp,pinning,directory,injected_at,trace.layouts.current)
                    from scanout_drag import ready as drag_ready
                    if drag is None and injected_at is not None and drag_ready(trace.layouts.current):
                        try: validate_browser_input(serial[injected_at:])
                        except RuntimeError: pass
                        else:
                            if browser_animation:
                                from browser_animation import focused_page, navigate, pulses
                                if not animation_navigated:
                                    navigate(qmp,trace.collect);animation_navigated=True
                                    continue
                                marks = pulses(trace.events)
                                if not marks or not focused_page(trace.layouts.current, serial, marks[-1]['view']):
                                    time.sleep(.01)
                                    continue
                                if not animation_placed:
                                    from browser_animation import place_on_output
                                    place_on_output(qmp,trace,(directory/'serial.log').read_text(),directory)
                                    animation_placed=True
                            from scanout_drag import Drag
                            drag=Drag(trace.layouts.current,time.monotonic_ns(),
                                      duration_ns=drag_seconds*1_000_000_000,rate=120,cycle_ns=1_000_000_000)
                            qmp.call('input-send-event',{'events':drag.begin()})
                    if drag is not None:
                        now=time.monotonic_ns();packet=drag.step(now)
                        if packet is not None:
                            qmp.call('input-send-event',{'events':packet})
                            drag_receipts.append({'sent_ns':now,'returned_ns':time.monotonic_ns(),'events':packet})
                        if browser_animation and drag.finished and not animation_stop_sent:
                            from browser_animation import stop as stop_animation
                            stop_animation(qmp,drag.summary(),lambda:(directory/'serial.log').read_text(),lambda:trace.collect(defer=True));animation_stop_sent=True
                    if browser_animation and animation_stop_sent:
                        if not browser_observe:
                            from browser_profile import shutdown
                            shutdown(qmp,trace,directory,deadline)
                        break
                    if not browser_animation and not browser_windows and not browser_scroll and not browser_video and drag is not None and drag.finished:
                        trace.collect(force=True)
                        if basic_browser_complete((directory/'serial.log').read_text(),trace.events,drag.summary(),injected_at):
                            break
                    if browser_scroll and drag is not None and drag.finished and scroll_result is None:
                        trace.collect(force=True)
                        layout=trace.layouts.current
                        if layout is not None and tuple(layout['windows'].get(drag.view,()))==tuple(drag.bounds):
                            drag_cutoff=layout['sequence']
                            from browser_scroll import run as scroll_run
                            scroll_result=scroll_run(qmp,trace,drag.summary(),directory)
                    if browser_scroll and scroll_result is not None:
                        from browser_profile import shutdown
                        shutdown(qmp,trace,directory,deadline)
                        break
                    if browser_video and drag is not None and drag.finished:
                        trace.collect(force=True)
                        layout=trace.layouts.current
                        if video_result is None and layout is not None and tuple(layout['windows'].get(drag.view,()))==tuple(drag.bounds):
                            drag_cutoff=layout['sequence']
                            from importlib import import_module
                            video_run=import_module('browser_video_stability' if video_stability else 'browser_video').run
                            run_options = {} if video_stability else video_options
                            video_result=video_run(qmp,trace,drag.summary(),directory,deadline,**run_options)
                        if video_result is not None:
                            if not browser_observe:
                                from browser_profile import shutdown
                                shutdown(qmp,trace,directory,deadline)
                            break
                    if browser_windows and drag is not None and drag.finished and window_result is None:
                        trace.collect(force=True)
                        layout=trace.layouts.current
                        if layout is not None and tuple(layout['windows'].get(drag.view,()))==tuple(drag.bounds):
                            drag_cutoff=layout['sequence']
                            from window_lifecycle import run as window_lifecycle
                            window_result=window_lifecycle(qmp,trace,lambda:(directory/'serial.log').read_text(),directory)
                            break
                    time.sleep(.002 if drag is not None and not drag.finished else .2)
                if drag is not None:
                    (directory/'window-drag.json').write_text(json.dumps({'summary':drag.summary(),'receipts':drag_receipts},indent=2))
                if not browser_observe:
                    finish_device_diagnostics(qmp,trace,chronology.read,deadline,directory,root_volume.profile,root_volume.usb_root)
                from scanout_samples import summarize
                from scanout_capture import completed_source
                def collect_capture():
                    trace.collect(force=True)
                    events=[json.loads(line) for line in (directory/'trace/events.jsonl').read_text().splitlines()]
                    events.sort(key=lambda row:row['sequence'])
                    return events
                def record_capture(receipt):
                    with (directory/'source-capture-attempts.jsonl').open('a') as stream:
                        stream.write(json.dumps(receipt)+'\n')
                serial=(directory/'serial.log').read_text()
                gpu=browser_gpu_marker(checked_native_serial(serial).splitlines())
                if gpu:
                    from gpu_samples import snapshot_descriptor,verify_snapshot,capture_arguments,summarize
                    qmp.call('stop')
                    events=collect_capture()
                    descriptor=snapshot_descriptor(serial,events)
                    snapshot=directory/'gpu-startup-scanout.bin'
                    # This immutable readback is retained in kernel virtual
                    # memory; it need not occupy contiguous physical pages.
                    qmp.call('memsave',capture_arguments(descriptor,str(snapshot.resolve())))
                    verify_snapshot(snapshot.read_bytes(),descriptor)
                    (directory/'gpu-startup-scanout.json').write_text(json.dumps(descriptor,indent=2))
                    if 'AluminOS: browser-native gpu-final-capture ' in serial:
                        from gpu_samples import final_snapshot_descriptor
                        final=final_snapshot_descriptor(serial,events)
                        snapshot=directory/'gpu-final-scanout.bin'
                        qmp.call('memsave',capture_arguments(final,str(snapshot.resolve())))
                        verify_snapshot(snapshot.read_bytes(),final)
                        (directory/'gpu-final-scanout.json').write_text(json.dumps(final,indent=2))
                        if browser_video:
                            from browser_video import verify_final_pixels as verify_video_pixels
                            pixels=verify_video_pixels(snapshot.read_bytes(),final,video_result['interaction'])
                            (directory/'browser-video-pixels.json').write_text(json.dumps(pixels,indent=2))
                        if browser_scroll:
                            from browser_scroll import verify_final_pixels
                            pixels=verify_final_pixels(snapshot.read_bytes(),final,drag.summary())
                            (directory/'browser-scroll-pixels.json').write_text(json.dumps(pixels,indent=2))
                else:
                    events,descriptor=completed_source(qmp,collect_capture,record_capture)
                    qmp.call('pmemsave',{'val':descriptor['physical'],'size':descriptor['bytes'],'filename':str((directory/'scanout-source.bin').resolve())})
                    (directory/'scanout-source.json').write_text(json.dumps(descriptor,indent=2))
                if pinning is not None: verify_affinity(proc.pid,directory/'host-affinity-workload.json')
                serial=(directory/'serial.log').read_text()
                if drag is None or not drag.finished:
                    raise RuntimeError('Browser animation never produced a pulse' if browser_animation and drag is None else 'Window drag did not complete')
                if browser_animation:
                    from browser_animation import validate_stopped
                    validate_stopped(events)
                from scanout_drag import inspect as inspect_drag
                timing=summarize(events)
                if gpu:
                    from gpu_samples import validate_outputs
                    timing['backend']=gpu.group(1)
                    observed_outputs=validate_outputs(serial,timing)
                    (directory/'gpu-outputs.json').write_text(json.dumps(observed_outputs,indent=2))
                reads=[json.loads(line) for line in (directory/'trace/reads.jsonl').read_text().splitlines()]
                timing['observer_dropped']=max(read['dropped'] for read in reads)
                timing['missing_sequences']=max((row['sequence'] for row in events),default=0)-len({row['sequence'] for row in events})
                timing['complete_observation']=not (timing['observer_dropped'] or timing['missing_sequences'] or timing['incomplete'])
                (directory/'scanout-timing.json').write_text(json.dumps(timing,indent=2))
                from input_samples import summarize as input_summary
                (directory/'input-latency.json').write_text(json.dumps(input_summary(events),indent=2))
                if any(e['kind']=='gpu-paint-begin' for e in events):
                    from gpu_paint_samples import summarize as paint_summary
                    (directory/'gpu-painting.json').write_text(json.dumps(paint_summary(events),indent=2))
                if not timing['frames']: raise RuntimeError('No completed scanout timing observations')
                inventory=qmp.call('query-pci')
                (directory/'pci-inventory.json').write_text(json.dumps(inventory,indent=2))
                peer=classify_peer_dma((directory/'qemu.stderr.log').read_text(),inventory)
                (directory/'dma-map-limitations.json').write_text(json.dumps(peer,indent=2))
                validate_browser_startup(serial)
                validate_diagnostic(serial, diagnostic, fixture_path)
                verify_block(directory, diagnostic)
                validate_browser_gpu_stop(serial)
                if injected_at is None: raise RuntimeError('Browser input was not injected')
                validate_browser_input(serial[injected_at:])
                if browser_windows and window_result is None:raise RuntimeError("Browser window lifecycle did not complete")
                if browser_scroll:
                    from browser_scroll import validate as validate_scroll
                    if scroll_result is None or not (directory/'browser-scroll-pixels.json').is_file():
                        raise RuntimeError('Scroll qualification requires completed interaction and final GPU readback')
                    validate_scroll(events)
                if browser_video:
                    from importlib import import_module
                    module=import_module('browser_video_stability' if video_stability else 'browser_video')
                    validate_video,validate_hardware,validate_fullscreen=module.validate,module.validate_hardware,module.validate_fullscreen
                    if video_result is None or not (directory/'browser-video-pixels.json').is_file():
                        raise RuntimeError('Video qualification requires completed playback and final GPU readback')
                    validate_video(events)
                    fullscreen=validate_fullscreen(events,video_result['interaction'],observed_outputs['outputs'])
                    (directory/'browser-video-fullscreen.json').write_text(json.dumps(fullscreen,indent=2))
                    from video_scanouts import summarize as video_scanouts
                    from browser_video import markers as video_markers
                    first=fullscreen['fullscreen'][0]
                    scanouts=video_scanouts(events,video_result['page_id'],first['output'],first['sequence'],video_markers(events,'ended')[0]['sequence'])
                    (directory/'browser-video-scanouts.json').write_text(json.dumps(scanouts,indent=2))
                    (directory/'browser-video-hardware.json').write_text(json.dumps(validate_hardware(serial,**video_options),indent=2))
                    if video_stability:
                        stability=module.measurements(scanouts,serial,**video_options)
                        (directory/'browser-video-stability.json').write_text(json.dumps(stability,indent=2))
                        if not stability['verified']:raise ValueError('; '.join(stability['failures']))
                interaction=inspect_drag([r for r in events if drag_cutoff is None or r["sequence"]<=drag_cutoff],drag.summary())
                (directory/'window-drag-result.json').write_text(json.dumps(interaction,indent=2))
                if browser_animation:
                    from browser_animation import summarize as animation_summary, verify_display_rate, target_output, page_scanouts
                    if not timing['complete_observation']:raise RuntimeError('Incomplete browser animation trace')
                    animation_result=animation_summary(events,interaction,target_output(serial)['index'])
                    animation_result['engine_refresh_millihz']=verify_display_rate((directory/'serial.log').read_text(),animation_result['page_id'])
                    animation_result['page_scanouts']=page_scanouts(events,interaction,animation_result['page_id'],animation_result['output_index'])
                    (directory/'browser-animation.json').write_text(json.dumps(animation_result,indent=2))
                if browser_observe:
                    outputs=[o["rectangle"] for o in observed_outputs["outputs"].values()] if gpu else None
                    if browser_observe=='audio':
                        from browser_audio_observation import prepare
                        observation_prepare=lambda:prepare(qmp,trace,directory)
                    elif browser_observe=='interactive':observation_prepare=None
                    else:observation_prepare=lambda:prepare_observation_motion(qmp,trace,outputs,directory)
                    hold_vm_observation(directory,proc,fixture,qmp,prepare=observation_prepare)
                    finish_device_diagnostics(qmp,trace,chronology.read,time.monotonic()+25,directory,root_volume.profile,root_volume.usb_root,managed=journal_peer is not None)
                if root_volume.profile:
                    from browser_profile import run as profile_run
                    profile_run(qmp,trace,directory,root_volume.nonce,root_volume.phase,drag.summary(),deadline)
                qmp.call('quit')
                proc.wait(timeout=10)
                if proc.returncode != 0:
                    raise RuntimeError(f'Browser QEMU exit {proc.returncode}')
                return
            if native_probe:
                terminal_failure = None
                game_quit=False
                next_status = time.monotonic()
                while proc.poll() is None and time.monotonic() < deadline:
                    game_serial=chronology.read()
                    if game and not game_quit and 'timedemo-timing-end' in game_serial:
                        verify_scheduler(proc.pid,directory/'host-scheduling.json')
                        from timing import parse
                        (directory/'frame-timings.json').write_text(json.dumps(parse(game_serial),indent=2))
                        # Read once after timing has ended. No QMP memory reads
                        # compete with the measured application frames.
                        trace.collect(force=True)
                        # CL_StopPlayback leaves the disconnected console open.
                        # Toggling it here would close text input and route the
                        # command letters to menu/game key bindings instead.
                        chronology.mark('game-quit-requested')
                        finish_game(qmp,chronology.read,
                                    directory,root_volume.observe,
                                    lambda:hold_game_observation(directory,proc,qmp))
                        if root_volume.observe:deadline=time.monotonic()+15
                        game_quit=True
                    if intel and not game_quit and 'Intel offscreen runtime=ready c-owner=verified' in game_serial:
                        from intel_gpu_fixture import exercise_desktop, request_shutdown
                        if 'Intel desktop presented=' in game_serial and any(
                            m['current'] and m['absolute'] for m in qmp.call('query-mice')):
                            exercise_desktop(qmp, chronology.read, deadline)
                            chronology.mark('intel-desktop-move-resize-verified')
                        request_shutdown(qmp)
                        chronology.mark('intel-shutdown-requested')
                        game_quit=True
                    terminal_failure = native_guest_failure(game_serial)
                    if terminal_failure:
                        break
                    if time.monotonic() >= next_status:
                        status = native_vm_status(proc, qmp)
                        if status is None:
                            break
                        if not status.get('running'):
                            terminal_failure = 'QEMU stopped: '+str(status)
                            break
                        next_status = time.monotonic()+1
                    time.sleep(.1)
                if proc.poll() is None:
                    failure = {'terminal_guest_failure': terminal_failure} if terminal_failure else {}
                    for command, arguments in [('query-status', None), ('query-cpus-fast', None),
                                               ('human-monitor-command', {'command-line': 'info registers'})]:
                        try:
                            failure[command] = qmp.call(command, arguments)
                        except Exception as error:
                            failure[command] = {'error': str(error)}
                    capture_failure_stacks(qmp, failure)
                    (directory/'failure-state.json').write_text(json.dumps(failure, indent=2))
                    raise RuntimeError('Native guest stopped: '+terminal_failure if terminal_failure else 'Native GPU probe timed out')
                (directory/'vm-exit.json').write_text(json.dumps({'returncode':proc.returncode}))
                chronology.mark('qemu-exited')
                serial = chronology.read()
                if intel:
                    from intel_gpu_fixture import verify_runtime
                    (directory/'intel-runtime.json').write_text(json.dumps(verify_runtime(proc.returncode,serial),indent=2))
                elif game:
                    if proc.returncode!=33 or 'Task workers joined' not in serial or 'AluminOS: native-application shutdown=verified' not in serial or not re.search(r'frames.*seconds.*fps',serial,re.I):
                        raise RuntimeError('vkQuake timedemo/shutdown incomplete')
                    sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'toolchains/vkquake'))
                    from timing import parse, present_mode, require_gpu
                    frame_timing=parse(serial)
                    if frame_timing is None:
                        raise RuntimeError('vkQuake frame timing report missing')
                    require_gpu(serial,root_volume.gpu_timing if root_volume is not None else False)
                    (directory/'vkquake-result.json').write_text(json.dumps({'timedemo':re.findall(r'^.*frames.*seconds.*fps.*$',serial,re.M|re.I),'shutdown':True,'direct_scanout':validate_game_direct(serial,frame_timing['frames'])},indent=2))
                elif mesa:
                    motion = validate_mesa_result(proc.returncode, serial)
                    (directory/'compositor-motion.json').write_text(json.dumps(motion, indent=2))
                elif native_probe == 'retained': validate_retained_result(proc.returncode, serial)
                else: validate_native_result(proc.returncode, serial, require_nak=native_probe == 'compute')
                return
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
        except Exception:
            if browser and qmp is not None and proc is not None:
                failure = {'qemu_exit_before_capture': proc.poll()}
                for command, arguments in [('query-status', None), ('query-cpus-fast', None),
                                           ('human-monitor-command', {'command-line': 'info registers'})]:
                    try:
                        failure[command] = qmp.call(command, arguments)
                    except Exception as error:
                        failure[command] = {'error': str(error)}
                capture_failure_stacks(qmp, failure)
                if proc.poll() is None and all('error' in failure.get(command,{}) for command in ('query-status','query-cpus-fast','human-monitor-command')):
                    try: proc.wait(timeout=1)
                    except subprocess.TimeoutExpired: pass
                failure['qemu_exit_after_capture'] = proc.poll()
                (directory/'failure-state.json').write_text(json.dumps(failure, indent=2))
            raise
        finally:
            if qmp:
                qmp.close()
            if proc is not None and proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    proc.kill(); proc.wait()
            if proc is not None:
                import intel_gpu_fixture
                intel_gpu_fixture.reaped(proc)
            if fixture is not None:
                fixture.terminate()
                try:
                    fixture.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    fixture.kill(); fixture.wait()
            if network:
                nvme_fixture.close(directory)
            qmp_path.unlink(missing_ok=True)
            observation_qmp.unlink(missing_ok=True)
            if physical_configuration is not None and physical_configuration.read_text().strip() != host_configuration:
                physical_configuration.write_text(host_configuration)


def gpu_cycle_count(browser,observe,requested,mesa=False):
    if requested is not None:
        if not (browser or mesa) or type(requested) is not int or requested not in (1,2):
            raise ValueError('cycles requires browser or Mesa mode and 1 or 2')
        if observe and requested!=1:
            raise ValueError('browser observation requires one cycle')
        return requested
    return 1 if observe else 2


def gpu_cycles_verified(outcomes,expected=2,*,presentation=True):
    return expected in (1,2) and len(outcomes)==expected and all(o.get('success') is True and o.get('gpu_rendering_verified') is True
                                   and (not presentation or o.get('gpu_presentation_verified') is True) for o in outcomes)


def validate_game_direct(serial, frames):
    rows=[line.strip() for line in serial.splitlines() if line.startswith('AluminOS: WSI direct-scanout ')]
    if not rows:
        return None  # Older images remain valid comparison inputs, without this claim.
    submitted=retired=0
    for row in rows:
        match=re.fullmatch(r'AluminOS: WSI direct-scanout submitted=(\d+) retired=(\d+) image-copies=0 teardown=verified',row)
        if not match or int(match[1])!=int(match[2]):
            raise RuntimeError('Incomplete direct WSI retirement')
        submitted+=int(match[1]);retired+=int(match[2])
    if submitted<frames:
        raise RuntimeError('Direct WSI receipts do not cover the timedemo frame count')
    return {'connections':len(rows),'submitted':submitted,'retired':retired,'image_copies':0}


def native_probe_kind(mode):
    if mode == 'browser':
        import intel_gpu_fixture
        if intel_gpu_fixture.enabled():
            return 'intel-browser-startup'
    return {'intel':'intel-offscreen-runtime','game':'vkquake-timedemo',
            'mesa':'nvidia-mesa-runtime','browser':'nvidia-browser-startup',
            'retained':'nvidia-retained-display'}.get(mode,'nvidia-native-dma' if mode else 'vfio-assignment-only')


def run_cycle(directory, seconds, esp=None, native_probe=False, pinning=None, drag_seconds=30, browser_animation=False, browser_windows=False, browser_observe=False, require_skia=False, browser_scroll=False, browser_video=False, video_stability=None, root_volume=None, usb_ethernet=None, journal_peer=None):
    import intel_gpu_fixture
    diagnostic = diagnostic_request() if native_probe == 'browser' else None
    outcome = {'success': False, 'kind': diagnostic if diagnostic in TERMINAL_DIAGNOSTICS else native_probe_kind(native_probe)}
    try:
        if root_volume is not None:
            outcome['image_identity'] = root_volume.image_identity
        terminal = vm(directory, seconds, esp, native_probe, pinning, drag_seconds, browser_animation, browser_windows, browser_observe, browser_scroll, browser_video, video_stability, root_volume, usb_ethernet, journal_peer)
        if diagnostic in TERMINAL_DIAGNOSTICS:
            if not isinstance(terminal,dict) or terminal.get('diagnostic') != diagnostic:
                raise RuntimeError('missing or mismatched terminal diagnostic result')
            if not intel_gpu_fixture.enabled(): require_reserved(preflight())
            dma_environment()
            verify_root = diagnostic in MESA_DIAGNOSTICS or diagnostic in SMP_ROOT_DIAGNOSTICS or diagnostic in PROGRAM_STEPS
            if verify_root:
                root_volume.verify(directory)
                if diagnostic in PROGRAM_STEPS: root_volume.workload.verify(root_volume,directory)
            outcome.update(terminal, success=True, shutdown=verify_root, ext4_volume_verified=verify_root)
            return
        if terminal is not None:
            raise RuntimeError('unexpected terminal diagnostic result')
        if native_probe in ('browser','game','intel'):
            root_volume.verify(directory)
            outcome['ext4_volume_verified'] = True
            if root_volume.read_diagnostic:
                outcome['ext4_smp_clients_verified'] = True
            if root_volume.profile:
                profile=json.loads((directory/'browser-profile.json').read_text())
                outcome['ext4_profile_verified']=profile['phase']
                outcome['ext4_shutdown_verified']=profile['lifecycle']['verified']
                outcome['ext4_profile_pixels_verified']=profile['pixels']['verified']
        if video_stability and json.loads(Path(video_stability).read_text())['seconds'] == 300:
            serial = (directory/'serial.log').read_text()
            if not re.search(r'^AluminOS: VIDEO device retired decoders=0 pools=0 snapshot-bytes=0$', serial, re.M):
                raise ValueError('missing video device teardown or retained decoder snapshots')
            outcome['video_snapshots_released'] = True
        if require_skia:
            outcome['skia_vulkan_verified']=validate_skia_result((directory/'serial.log').read_text())
            outcome['gpu_video_sampling_verified']=validate_skia_video_result((directory/'serial.log').read_text())
        if not intel_gpu_fixture.enabled(): require_reserved(preflight())
        if native_probe:
            dma_environment()
        outcome['success'] = True
        if native_probe == 'game':
            outcome['vkquake_timedemo'] = json.loads((directory/'vkquake-result.json').read_text())
            outcome['physical_visual_verified'] = False
        if native_probe=='intel':
            outcome['intel_runtime']=json.loads((directory/'intel-runtime.json').read_text())
            outcome['gpu_context_shutdown_verified']=True
        outcome['nak_compute_verified'] = native_probe == 'compute'
        gpu_browser=native_probe=='browser' and (directory/'gpu-startup-scanout.json').is_file()
        outcome['gpu_video_decode_verified'] = native_probe == 'mesa'
        outcome['gpu_bar1_cpu_verified'] = native_probe == 'mesa'
        outcome['gpu_rendering_verified'] = (native_probe == 'mesa' or gpu_browser or
            (native_probe == 'intel' and outcome['intel_runtime'].get('triangle') is True))
        outcome['gpu_presentation_verified'] = (native_probe == 'mesa' or gpu_browser or
            (native_probe == 'intel' and outcome['intel_runtime'].get('desktop') is not None))
        outcome['gpu_direct_scanout_verified'] = native_probe == 'mesa' or (native_probe=='game' and outcome['vkquake_timedemo'].get('direct_scanout') is not None)
        if gpu_browser:
            outcome['gpu_browser_compositing_verified']=True
            outcome['browser_video_hardware_verified']=browser_video and (directory/'browser-video-hardware.json').is_file()
            outcome['browser_video_pixels_verified']=browser_video and (directory/'browser-video-pixels.json').is_file()
            outcome['browser_video_close_verified']=browser_video and not video_stability and json.loads((directory/'browser-video-close.json').read_text()).get('verified') is True
            outcome['browser_video_stability_verified']=bool(video_stability) and (directory/'browser-video-stability.json').is_file()
            outcome['gpu_browser_scroll_verified']=browser_scroll and (directory/'browser-scroll-pixels.json').is_file()
            outcome['gpu_browser_windows_verified']=browser_windows and (directory/'window-lifecycle-result.json').is_file()
            outcome['gpu_browser_shutdown_verified']=validate_browser_gpu_stop((directory/'serial.log').read_text())
            import nvme_fixture
            outcome['nvme']=nvme_fixture.verify(directory,(directory/'serial.log').read_text())
            import intel_gpu_fixture
            outcome['intel']=intel_gpu_fixture.verify((directory/'serial.log').read_text(), qualification=False)
            import usb_input
            if usb_input.enabled():
                outcome['usb_service']=usb_input.verify_service((directory/'serial.log').read_text(),http=True)
                outcome['usb_audio']=usb_input.verify_audio(directory)
                outcome['usb_storage']=usb_input.verify_storage(directory)
                outcome['usb_hotplug_verified']=json.loads((directory/'usb-hotplug.json').read_text())['verified']
                outcome['usb_typing']=json.loads((directory/'usb-typing.json').read_text())
                outcome['usb_leds']=json.loads((directory/'usb-leds.json').read_text())
                if usb_input.pointer_model()=='usb-wacom-tablet':
                    outcome['usb_pen']=json.loads((directory/'usb-pen.json').read_text())
                outcome['usb_shutdown_verified']=usb_input.controllers_stopped((directory/'serial.log').read_text())
    except Exception as error:
        outcome['success'] = False
        outcome['error'] = str(error)
        raise
    finally:
        directory.mkdir(exist_ok=True)
        if (directory/'serial.log').is_file():
            sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'tests/desktop-ux'))
            from architecture_metrics import collect as collect_architecture_metrics
            try:
                metrics=collect_architecture_metrics((directory/'serial.log').read_text(errors='replace'))
                (directory/'architecture-metrics.json').write_text(json.dumps(metrics,indent=2))
                outcome['architecture_metrics']='architecture-metrics.json'
            except ValueError as error:
                outcome['architecture_metrics_error']=str(error)
                outcome['success']=False
        if native_probe=='game' and (directory/'serial.log').is_file():
            outcome['gameplay_input_verified']=(directory/'gameplay-input.json').is_file()
            sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'toolchains/vkquake'))
            from timing import parse, present_mode, require_gpu
            if root_volume is not None and (directory/'game-screenshot.json').is_file():
                try:
                    if not (directory/'game.png').is_file():
                        # The original boot disk remains the reproducible evidence.
                        # Do not retain and transfer a second complete root copy.
                        with tempfile.TemporaryDirectory(prefix='screenshot-',dir=directory) as temporary:
                            extracted=Path(temporary)/'root.raw'
                            run('python3',str(root_volume.root/'toolchains/boot/extract.py'),str(root_volume.boot_path),str(root_volume.manifest),str(extracted))
                            from screenshot import extract
                            extract(extracted,'/native/quake-benchmark/id1',directory)
                    outcome['game_screenshot']=json.loads((directory/'game-screenshot.json').read_text())
                except Exception as error:
                    outcome['game_screenshot_error']=str(error)
                    outcome['success']=False
            try:
                serial=(directory/'serial.log').read_text(errors='replace')
                gpu=require_gpu(serial,root_volume.gpu_timing if root_volume is not None else False)
                if gpu is not None:
                    (directory/'gpu-timings.json').write_text(json.dumps(gpu,indent=2))
                    outcome['gpu_timing_verified']=True
                timings=parse(serial)
                if timings is not None:
                    if root_volume is not None:
                        outcome['present_mode']=present_mode(serial,root_volume.vsync)
                    (directory/'frame-timings.json').write_text(json.dumps(timings,indent=2))
                    outcome['frame_timing_verified']=True
            except ValueError as error:
                outcome['frame_timing_error']=str(error)
                outcome['success']=False
        (directory/'outcome.json').write_text(json.dumps(outcome, indent=2))
        (directory/'diagnostic-outcome.txt').write_text(
            f'Selected guest diagnostic {diagnostic}. Its serial validator and exit status determine the result in outcome.json.\n' if diagnostic in TERMINAL_DIAGNOSTICS else
            'Acceptance scope: native Intel ANV instance/device/queue, two GPU-rendered offscreen triangles with full pixel comparison, owner allocation retirement, ordinary shutdown and root verification. See outcome.json for actual success. Physical display presentation is not exercised.\n' if native_probe == 'intel' else
            'Acceptance scope: native vkQuake timedemo completion, application GPU shutdown and disposable ext4 volume consistency. Rendered pixels, physical audio, interactive control and comparative performance still require separate verification.\n' if native_probe == 'game' else
            'Acceptance scope: native NVK Vulkan instance/device lifecycle, H264 hardware decode with exact NV12 pixel comparison, timeline64 sync, GPU buffer fill/copy, two optimal-tiled image extents and vertex/fragment pipelines with full pixel readback comparison, four direct tiled flips per device generation with full logical image readback and restoration of the previous pitch surface (physical visual correctness unverified), native display import and two Vulkan frames at the selected monitor mode with hardware retirement timestamps and full scanout pixel verification after presentation, four recreated compositor sessions with 1200 immutable-window motion frames, zero motion uploads, final pixel comparisons, released payload allocations and a measured process-pool plateau, and orderly shutdown. compositor-motion.json reports capacity under busy polling, not a 60-fps acceptance or production CPU-efficiency claim. See outcome.json for actual success. Browser integration is not tested.\n' if native_probe == 'mesa' else
            'Acceptance scope: base native DMA/GR lifecycle plus host-compiled NAK exit-only and two store shaders, QMD 3 launch, guarded result verification and final teardown. See outcome.json for actual success; Vulkan rendering and guest-side compilation are not tested by this profile.\n' if native_probe == 'compute' else
            'Acceptance scope: real browser/shell startup, composed shell pixels, completed Display presentation, normalized tablet motion and Shift press/release dispatched to the UI, and repeated window movement with return to its original geometry. Physical visual correctness, broader application interactions and FPS/input latency remain unverified. GPU shutdown is verified only when outcome.json explicitly sets gpu_browser_shutdown_verified=true.\n' if native_probe == 'browser' else
            'Acceptance scope: retained Display after prepare returns, independent C797 VASpace/queue with 1026 interleaved completions, 1026 source-released full-image CE uploads and VRAM readbacks through two GPFIFO wraps, plus independent per-output render leases and fast-output reacquisition while peers remain pending. Also checks orderly firmware unload, requester reset and DMA backing reclamation; see outcome.json for pass/fail. UI, input and FPS are not tested.\n' if native_probe == 'retained' else
            'Acceptance scope: PCI, FLR, BAR windows and Falcon coherent RAM read/write, pinned SEC2 booter upload and complete DMEM readback, VBIOS/FWSEC location, FWSEC FRTS, R615 GSP_INIT with authenticated HS callback, normal suspend/unload, WPR2 teardown and post-FLR GFW completion, base and per-window RM objects allocated/freed, C67D consumption of an owned coherent RAM pushbuffer and two UPDATE completions through an owned instance table and guarded notifier RAM, dynamic display discovery and raw EDID checksum/timing decoding, IMP-validated RGB modes, two host-owned VRAM scanout buffers registered with GSP, readback-verified uploads, ordered non-tearing frame and blanking notifiers, physical-output disable and RM alias teardown, C56F/C7B5 COPY2 submission and work token, external GMMU root bind/unbind, invalid-class rejection, 64 KiB GPU-VA RAM-VRAM-RAM copying with fence, unchanged input, guard and independent PRAMIN checks, two GPU leaf-trigger MSI deliveries with masking and acknowledgement/rearm, and a CE completion IRQ matched to the GSP interrupt table after an intentional unmapped-input MMU fault, bounded fence timeout, unchanged RAM/VRAM and channel recreation; C797 graphics and C7C0 compute semaphore execution with owned context buffers, explicit TLB invalidation, unchanged guards and channel teardown. HDA command DMA, codec topology and monitor-derived ELD pin readback are verified; PCM and audible output are not tested. Shaders and Vulkan rendering are not tested. See outcome.json for pass/fail; browser rendering and video acceleration are not tested.\n' if native_probe else
            'PCI assignment and VM lifecycle only; no GPU rendering, VRAM test or AluminOS host validators.\n')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--seconds', type=int, default=15)
    p.add_argument('--cycles', type=int, choices=(1,2), help='explicit browser/Mesa reset cycles; default 2, or 1 for observation')
    p.add_argument('--browser-observe', nargs='?', const='motion', choices=('motion','audio','interactive'), default=False, help='hold the desktop for interactive use, motion or audio observation until explicitly released')
    p.add_argument('--observation-video', type=Path, help='temporary user media for audio observation only; never a qualification fixture')
    p.add_argument('--browser-windows', action='store_true', help='resize, open an overlapping browser and close it through native chrome')
    p.add_argument('--ext4-read-diagnostic', action='store_true', help='qualify concurrent shared-root clients before application entry')
    p.add_argument('--browser-profile', action='store_true', help='write/read persistent ext4 profile across two orderly desktop shutdowns')
    p.add_argument('--browser-video', action='store_true', help='play real H264 and verify final GPU pixels; requires shutdown qualification image')
    p.add_argument('--video-stability', type=Path, help='authenticated long-playback fixture manifest; requires browser-video and one cycle')
    p.add_argument('--browser-scroll', action='store_true', help='wheel through viewport-relative bands and verify final GPU pixels; requires shutdown qualification image')
    p.add_argument('--browser-animation', action='store_true', help='navigate to owned rAF workload and require browser publication during interaction')
    p.add_argument('--drag-seconds', type=int, help='continuous browser window interaction within each cycle')
    p.add_argument('--pinning', help='explicit vCPU CPU list:emulator CPU, applied before cont')
    p.add_argument('--esp', type=Path, help='existing x86 AluminOS FAT directory; omitted = firmware diagnostic')
    p.add_argument('--reserve', action='store_true', help='persistently reserve A2000 on this host')
    p.add_argument('--native-probe', action='store_true', help='validate an explicit AluminOS NVIDIA test image')
    p.add_argument('--native-compute', action='store_true', help='require NAK shader execution and guarded results')
    p.add_argument('--require-skia', action='store_true', help='require Skia Ganesh/Vulkan pixel oracle and allocator reclamation')
    p.add_argument('--native-mesa', action='store_true', help='validate native Mesa task with retained GPU ownership')
    p.add_argument('--native-retained', action='store_true', help='validate retained NVIDIA display ownership')
    p.add_argument('--journal-peer', help='journal receiver IPv4:port; forward desktop control to runner loopback')
    p.add_argument('--game-assets', type=Path, help='native vkQuake with an owned ext4 game volume')
    p.add_argument('--intel-offscreen',action='store_true',help='Intel offscreen session in the ordinary system image')
    p.add_argument('--browser', action='store_true', help='validate real shell startup on the retained NVIDIA display')
    p.add_argument('--game-observe',action='store_true',help='hold the running game until observation-release; no automatic visual acceptance')
    p.add_argument('--game-vsync',type=int,choices=(0,1),default=1)
    p.add_argument('--game-gpu-timing',type=int,choices=(0,1),default=0)
    p.add_argument('--linux-game',type=Path,help='authenticated owned Linux comparison image selector')
    usb = p.add_mutually_exclusive_group()
    usb.add_argument('--usb-ethernet')
    p.add_argument('--usb-root', action='store_true')
    usb.add_argument('--usb-hub', action='store_true')
    opts = p.parse_args()
    port = ethernet_port('auto') if opts.usb_hub else None
    controller = ethernet_controller(port) if port else None
    branch = ethernet_hub_branch(port) if port else None
    if controller:
        opts.usb_ethernet = controller
    elif opts.usb_ethernet:
        opts.usb_ethernet = ethernet_port(opts.usb_ethernet)
    if opts.ext4_read_diagnostic and not (opts.browser or opts.game_assets):p.error("ext4-read-diagnostic requires the ordinary browser or game system root")
    try: cycles=gpu_cycle_count(opts.browser or opts.intel_offscreen,opts.browser_observe,opts.cycles,mesa=opts.native_mesa)
    except ValueError as error:p.error(str(error))
    if opts.browser and diagnostic_request() in PROGRAM_STEPS:
        cycles=PROGRAM_STEPS[diagnostic_request()]
    if opts.browser_profile and (not opts.browser or cycles!=2 or opts.browser_observe or opts.browser_video or opts.browser_scroll or opts.browser_windows or opts.browser_animation):p.error('browser-profile requires exclusive browser mode and exactly two cycles')
    if opts.require_skia and not opts.native_mesa:p.error('require-skia requires native-mesa')
    if opts.browser_observe and not opts.browser:p.error('browser-observe requires browser mode')
    if opts.browser_windows and (not opts.browser or opts.browser_animation or opts.seconds<150):p.error('browser-windows requires browser mode, at least 150 seconds and no animation workload')
    if opts.browser_animation and not opts.browser:p.error('browser-animation requires browser mode')
    if opts.browser_scroll and (not opts.browser or opts.browser_animation or opts.browser_windows or opts.browser_observe):p.error('browser-scroll requires exclusive browser qualification mode')
    if opts.browser_video and (not opts.browser or opts.browser_animation or opts.browser_windows or opts.browser_scroll or opts.browser_observe):p.error('browser-video requires exclusive browser qualification mode')
    stability_manifest=None
    os.environ.pop('ALUMINOS_PRIVATE_OBSERVATION_VIDEO',None)
    if opts.observation_video:
        if opts.browser_observe!='audio' or not opts.browser:p.error('observation-video requires audio observation')
        if not opts.observation_video.is_file():p.error('observation video is missing')
        os.environ['ALUMINOS_PRIVATE_OBSERVATION_VIDEO']=str(opts.observation_video.resolve())
    if opts.video_stability:
        if not opts.browser_video or cycles!=1 or opts.seconds<210:p.error('video-stability requires browser-video, one cycle and at least 210 seconds')
        from video_stability import load
        stability_manifest,_=load(opts.video_stability)
    if opts.drag_seconds is not None and (not opts.browser or not 1 <= opts.drag_seconds < opts.seconds):
        p.error('drag-seconds requires browser mode and must be positive and less than seconds')
    drag_seconds=(6 if opts.browser_observe else 30) if opts.drag_seconds is None else opts.drag_seconds
    if opts.pinning and (opts.reserve or not re.fullmatch(r'[0-9]+(?:,[0-9]+)*:[0-9]+',opts.pinning)):
        p.error('pinning requires a VM and vCPU-list:emulator syntax')
    if opts.intel_offscreen:
        if opts.browser or opts.native_probe or opts.native_mesa or opts.game_assets or opts.native_retained:p.error('choose one native application')
        opts.native_probe='intel'
    if opts.browser:
        if opts.native_probe or opts.native_retained: p.error('choose one native mode')
        opts.native_probe = 'browser'
    if opts.native_retained:
        if opts.native_probe: p.error('choose one native mode')
        opts.native_probe = 'retained'
    if opts.native_compute:
        if opts.native_probe: p.error('choose one native mode')
        opts.native_probe = 'compute'
    if opts.linux_game:
        if opts.native_probe or opts.browser or opts.native_mesa or opts.game_assets or opts.reserve or opts.esp is None:p.error('Linux comparison requires only its image and paired ESP')
        cycles=1
    if opts.journal_peer and (not opts.browser or opts.usb_ethernet or opts.usb_hub):
        p.error('desktop control forwarding requires the virtual network interface')
    if opts.game_observe and not opts.game_assets:p.error('game observation requires native game assets')
    if opts.game_assets:
        if opts.native_probe or opts.browser or opts.native_mesa:p.error('choose one native application')
        opts.native_probe='game'
        cycles=1
    if opts.native_mesa:
        if opts.native_probe: p.error('choose one native mode')
        opts.native_probe = 'mesa'
    if opts.native_probe and (opts.esp is None or opts.reserve):
        p.error('native-probe requires ESP and cannot reserve the host device')
    if opts.esp is not None:
        opts.esp, deployment = deployment_paths(opts.esp)
        if ',' in str(opts.esp) or not (opts.esp/'EFI/BOOT/BOOTX64.EFI').is_file():
            p.error('ESP must contain EFI/BOOT/BOOTX64.EFI and no comma in its path')
    if not 1 <= opts.seconds <= 300:
        p.error('seconds must be 1..300 per cycle')
    if os.geteuid() != 0:
        p.error('run via sudo')
    root = Path(__file__).resolve().parents[1]
    import intel_gpu_fixture
    if intel_gpu_fixture.enabled() and not (opts.browser or opts.intel_offscreen or opts.linux_game or opts.game_assets):p.error('Intel GPU requires browser, offscreen or Linux game selection')
    if opts.intel_offscreen and not intel_gpu_fixture.enabled():p.error('Intel offscreen requires Intel GPU selection')
    if opts.browser or opts.intel_offscreen:run('python3',str(root/'toolchains/boot/image.py'),'--check-tools')
    out = root/'target/xtask/logs'/f'run-{time.time_ns()}-{os.getpid()}'
    out.mkdir(parents=True)
    print(f'Invocation: {out}', flush=True)
    if stability_manifest is not None:(out/'video-stability-manifest.json').write_text(json.dumps(stability_manifest,indent=2))
    (out/'requested-command.json').write_text(json.dumps({'action': 'vfio-setup' if opts.reserve else 'vfio',
        'kind': 'native-dma' if opts.native_probe else 'assignment-only', 'seconds_per_cycle': opts.seconds, 'requested_cycles': cycles,
        'video_stability':str(opts.video_stability) if opts.video_stability else None,
        'esp': str(opts.esp) if opts.esp else None, 'pinning':opts.pinning, 'drag_seconds':drag_seconds if opts.browser else None, 'browser_video':opts.browser_video, 'browser_scroll':opts.browser_scroll, 'browser_animation':opts.browser_animation, 'browser_windows':opts.browser_windows, 'browser_observe':opts.browser_observe, 'require_skia':opts.require_skia}))
    result = {'kind': native_probe_kind(opts.native_probe),
              'gpu_rendering_tested': False, 'nak_compute_requested': opts.native_probe == 'compute', 'cycles': 0, 'passed': False}
    def interrupted(signum, frame):
        raise RuntimeError(f'interrupted by signal {signum}')
    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, interrupted)
    with open('/run/lock/aluminos-vfio.lock', 'w') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        try:
            if not intel_gpu_fixture.enabled():
                state = preflight()
                (out/'host-state.json').write_text(json.dumps(state, indent=2))
                if opts.reserve:
                    reserve(state)
                    result['kind'] = 'vfio-host-reservation'
                    result['passed'] = True
                    return
                require_reserved(state)
            def checks():
                if opts.linux_game:
                    sys.path.insert(0,str(root/'toolchains/vkquake'))
                    from linux_vm import run as run_linux
                    run_linux(sys.modules[__name__],opts.linux_game,opts.esp,out/'cycle-1',opts.seconds,opts.pinning,opts.game_vsync,bool(opts.game_gpu_timing),intel_gpu_fixture)
                    result['kind']='vkquake-linux-timedemo';result['cycles']=1
                    return
                root_volume=SystemVolume(root,opts.esp,out,profile=opts.browser_profile,assets=opts.game_assets,vsync=opts.game_vsync,gpu_timing=bool(opts.game_gpu_timing),read_diagnostic=opts.ext4_read_diagnostic or diagnostic_request() == 'smp-http-stress',usb_root=opts.usb_root,deployment=deployment) if opts.game_assets or opts.browser or opts.intel_offscreen else None
                if diagnostic_request() in PROGRAM_STEPS: root_volume.workload=ProgramQualification(diagnostic_request())
                if opts.game_assets:root_volume.observe=opts.game_observe
                for i in range(cycles):
                    if root_volume is not None and root_volume.profile:root_volume.phase='write' if i==0 else 'read'
                    directory = out/f'cycle-{i+1}'
                    run_cycle(directory, opts.seconds, opts.esp, opts.native_probe, opts.pinning, drag_seconds, opts.browser_animation, opts.browser_windows, opts.browser_observe if i==0 else False, require_skia=opts.require_skia, browser_scroll=opts.browser_scroll, browser_video=opts.browser_video, video_stability=opts.video_stability, root_volume=root_volume, usb_ethernet=opts.usb_ethernet,journal_peer=opts.journal_peer)
                    if branch:
                        verify_guest_hub_branch(branch, (directory/'serial.log').read_text())
                    result['cycles'] += 1
                return root_volume
            import intel_gpu_fixture
            with intel_gpu_fixture.assignment(out,cycles*opts.seconds), assign_usb_controller(controller):
                root_volume=checks()
            outcomes=[json.loads((out/f'cycle-{i+1}'/'outcome.json').read_text()) for i in range(cycles)]
            result['gpu_rendering_tested'] = gpu_cycles_verified(outcomes,expected=cycles,presentation=False)
            result['gpu_presentation_tested'] = gpu_cycles_verified(outcomes,expected=cycles)
            if root_volume is not None and diagnostic_request() not in TERMINAL_DIAGNOSTICS - SMP_ROOT_DIAGNOSTICS:
                publish_verified_root(root_volume,outcomes,cycles)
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
