"""Guest diagnostics selectable on the system image and their serial evidence."""
import json
import re
import time
from pathlib import Path
import subprocess
import sys

MEMORY_DIAGNOSTICS = frozenset(("capacity", "malformed-table", "write-text", "write-rodata",
                                "execute-data", "retired-alias", "memory-post"))
NVIDIA_DIAGNOSTICS = frozenset(("nvidia-inventory", "nvidia-retained", "nvidia-compute", "mesa-nvidia", "skia-nvidia"))
MESA_DIAGNOSTICS = frozenset(("mesa-compiler", "mesa-nvidia", "skia-nvidia"))
NEGATIVE_DIAGNOSTICS = frozenset(("component-fatal", "fail"))
SMP_ROOT_DIAGNOSTICS = frozenset(("smp-browser-owner", "smp-http-stress"))
SMP_HTTP_DIAGNOSTICS = frozenset(("smp-foreign", "smp-browser-owner", "smp-http-stress"))
PROGRAM_STEPS = {"cxx-ext4": 3, "profile-ext4": 2, "git-ext4": 7}
TERMINAL_DIAGNOSTICS = frozenset(PROGRAM_STEPS) | NVIDIA_DIAGNOSTICS | MESA_DIAGNOSTICS | NEGATIVE_DIAGNOSTICS | {"smp", "smp-memory", "smp-topology", "smp-browser-owner", "smp-http-stress", "smp-foreign", "smp-personality", "smp-scheduler", "smp-runtime", "smp-deadlines"}
BLOCK_DIAGNOSTICS = frozenset(("ext4-namespace","ext4-read","ext4-replay","block", "block-ro", "block-bad-used-id", "block-short-used", "block-timeout"))
INPUT_DIAGNOSTICS = frozenset(("input", "text"))
BENCHMARK_DIAGNOSTICS = frozenset(('speedometer', 'deadline-trace'))
BROWSER_AUDIO_DIAGNOSTICS = frozenset(('browser-audio', 'desktop-media', 'audio-controls'))
BROWSER_DIAGNOSTICS = BENCHMARK_DIAGNOSTICS | BROWSER_AUDIO_DIAGNOSTICS | INPUT_DIAGNOSTICS | BLOCK_DIAGNOSTICS | TERMINAL_DIAGNOSTICS | MEMORY_DIAGNOSTICS | frozenset(("primary-idle", "primary-idle-activity", "primary-idle-legacy", "threads", "worker-panic", "idle-counters", "local-desktop", "derpbird-engine", "shell-input", "input-latency", "page-load", "gpu", "audio", "display", "smp-host", "network", "pass", "owner-ledger", "memory-compare", "mapping-benchmark", "component-restart", "compare-scanout"))


def verify_restart(text):
    lines = text.splitlines()
    component = [line for line in lines if 'AluminOS: COMPONENT' in line]
    if len(component) != 4 or component[0] != 'AluminOS: COMPONENT begin' or component[-1] != 'AluminOS: COMPONENT restart=ok':
        raise ValueError('incomplete component restart evidence')
    fs_marker = 'AluminOS: RAM-FS create/write/read/truncate/remove=ok'
    if fs_marker not in lines or lines.index(fs_marker) >= lines.index(component[0]):
        raise ValueError('missing filesystem smoke before component restart')
    baseline = None
    for cycle in (1, 2):
        match = re.fullmatch(r'AluminOS: COMPONENT cycle=' + str(cycle) +
            r' caught=1 drops=3 heap-before=(\d+) heap-after=(\d+) fresh=1 sentinel=1', component[cycle])
        if not match:
            raise ValueError('missing cleanup and fresh restart evidence')
        before, after = map(int, match.groups())
        if before != after or baseline not in (None, before):
            raise ValueError('component heap usage changed')
        baseline = before

def verify_terminal(serial, diagnostic, architecture, returncode, fixture=None):
    if diagnostic in PROGRAM_STEPS:
        lines=serial.splitlines()
        verdict=[line for line in lines if line.startswith('AluminOS: TEST ')]
        if returncode != {'x86_64':33,'aarch64':0}.get(architecture) or verdict != ['AluminOS: TEST PASS']:
            raise ValueError('native filesystem qualification did not exit cleanly')
        entry=[i for i,line in enumerate(lines) if re.fullmatch(r'AluminOS: CXX entry=0 constructors=[1-9][0-9]* tls=[1-9][0-9]* thread=[1-9][0-9]* returned=true',line)]
        clean='AluminOS: EXT4 C program owner=stopped mount=clean'
        if len(entry)!=1 or lines.count(clean)!=1 or not lines.index(clean)<entry[0]<lines.index(verdict[0]):
            raise ValueError('native filesystem service or task failed to retire')
        return dict(diagnostic=diagnostic,guest_exit_status=returncode)
    if diagnostic == 'mesa-compiler':
        expected_code={'x86_64':33,'aarch64':0}.get(architecture)
        lines=serial.splitlines()
        compiler='AluminOS: MESA compiler=nak sm=86 store-variants=3 qmd-version=3 program-address-bits=49 deterministic=true unwind-drops=1 nil=linear-tiled-mips-copy-recovery gpu-executed=false'
        entries=[line for line in lines if re.fullmatch(r'AluminOS: CXX entry=0 constructors=[1-9][0-9]* tls=[1-9][0-9]* thread=[1-9][0-9]* returned=true',line)]
        if expected_code is None or returncode!=expected_code or lines.count(compiler)!=1 or len(entries)!=1 or [line for line in lines if line.startswith('AluminOS: TEST ')]!=['AluminOS: TEST PASS'] or not lines.index(compiler)<lines.index(entries[0])<lines.index('AluminOS: TEST PASS'):
            raise ValueError('incomplete Mesa compiler, unwind or native task retirement evidence')
        return dict(diagnostic=diagnostic,guest_exit_status=returncode)
    if diagnostic in ('smp', 'smp-memory', 'smp-topology', 'smp-browser-owner', 'smp-http-stress', 'smp-foreign', 'smp-personality', 'smp-scheduler', 'smp-runtime', 'smp-deadlines'):
        if returncode != {'x86_64': 33, 'aarch64': 0}.get(architecture):
            raise ValueError('SMP runtime exit status mismatch')
        if [line for line in serial.splitlines() if line.startswith('AluminOS: TEST ')] != ['AluminOS: TEST PASS']:
            raise ValueError('missing or conflicting SMP verdict')
        xtask = Path(__file__).resolve().parents[1] / 'target/debug/xtask'
        command = [xtask, 'verify-'+diagnostic, architecture]
        if diagnostic in SMP_HTTP_DIAGNOSTICS:
            if fixture is None: raise ValueError('missing HTTPS fixture evidence')
            command.append(fixture)
        subprocess.run(command, input=serial, text=True, check=True)
        return dict(diagnostic=diagnostic, guest_exit_status=returncode)
    if diagnostic not in NEGATIVE_DIAGNOSTICS or architecture not in ('x86_64', 'aarch64'):
        raise ValueError('unsupported terminal diagnostic')
    expected_code = 35 if architecture == 'x86_64' else 0
    if returncode != expected_code:
        raise ValueError(f'guest exit status {returncode}, expected {expected_code}')
    expected = (['AluminOS: RAM-FS create/write/read/truncate/remove=ok',
                 'AluminOS: COMPONENT begin', 'AluminOS: COMPONENT FATAL recursive-panic']
                if diagnostic == 'component-fatal' else ['AluminOS: deliberate failure requested'])
    expected.append('AluminOS: TEST FAIL')
    lines = serial.splitlines()
    markers = ('AluminOS: RAM-FS', 'AluminOS: COMPONENT', 'AluminOS: deliberate failure',
               'AluminOS: TEST ', 'AluminOS: kernel panic at', 'VERIFICATION FAILED:')
    if [line for line in lines if line.startswith(markers)] != expected:
        raise ValueError('incomplete or conflicting terminal diagnostic transcript')
    if lines.count('AluminOS: ABI stack aligned=true') != 1 or lines.index('AluminOS: ABI stack aligned=true') >= lines.index(expected[0]):
        raise ValueError('missing bootstrap ABI evidence before diagnostic')
    return dict(diagnostic=diagnostic, guest_exit_status=returncode)

def boot_image_module():
    import importlib.util
    path = Path(__file__).resolve().parents[1]/'toolchains/boot/image.py'
    spec = importlib.util.spec_from_file_location('namespace_fixture_image', path)
    image = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(image)
    return image


class ProgramQualification:
    """Carry one isolated deployment-root transaction across qualified boots."""
    def __init__(self, diagnostic):
        self.diagnostic = diagnostic
        self.step = 0
        self.baseline = None
        self.previous = None

    def prepare(self, root, source, directory):
        from system_root_store import copy_owned
        self.oracle = root/'toolchains/ext4/program_oracle.py'
        candidate = directory/'program-root.raw'
        copy_owned(self.previous or source, candidate)
        if self.step == 0:
            subprocess.run([sys.executable,self.oracle,'--system','--prepare-system',candidate],check=True)
            self.baseline = directory/'program-baseline.raw'
            copy_owned(candidate,self.baseline)
        if self.diagnostic == 'git-ext4':
            subprocess.run([sys.executable,self.oracle,'--system','--git-command',candidate,str(self.step)],check=True)
        return candidate

    def verify(self, volume, directory):
        step = self.step
        serial = (directory/'serial.log').read_text()
        if self.diagnostic == 'profile-ext4':
            phase = ('persisted','reopened')[step]
            expected = 'current-storage: cookies=verified local-storage=verified hsts=verified profile-isolation=verified origin-isolation=verified phase='+phase
            if serial.splitlines().count(expected)!=1: raise ValueError('missing profile persistence or isolation evidence')
        xtask = volume.root/'target/debug/xtask'
        subprocess.run([xtask,'verify-program-metrics',self.diagnostic,directory],check=True)
        mode = {'cxx-ext4':'--sqlite','git-ext4':'--git','profile-ext4':'--profile'}[self.diagnostic]
        subprocess.run([sys.executable,self.oracle,'--system',self.baseline,volume.path,mode,str(step)],check=True)
        self.previous = volume.path
        self.step += 1


def namespace_image(directory, xtask):
    import json
    import os
    import shutil
    image = boot_image_module()
    shared = Path(os.environ['ALUMINOS_NAMESPACE_DISK'])
    path = directory/'namespace-gpt.raw'
    if os.environ['ALUMINOS_NAMESPACE_STEP'] == 'create':
        subprocess.run([xtask, 'prepare-block-fixture', 'ext4-namespace', shared],check=True)
        with (shared/'block-test.raw').open('rb') as source, path.open('xb') as disk:
            sectors = (shared/'block-test.raw').stat().st_size // image.SECTOR
            regions, layout = image.tables(65536, sectors, 'ext4-namespace')
            disk.truncate(layout['sectors'] * image.SECTOR)
            for sector, data in regions:
                disk.seek(sector * image.SECTOR)
                disk.write(data)
            disk.seek(layout['root']['start'] * image.SECTOR)
            shutil.copyfileobj(source,disk)
        layout['protected_sha256'] = image.protected_digest(path,layout)
        (shared/'layout.json').write_text(json.dumps(layout))
    else:
        subprocess.run(['cp','--reflink=auto','--sparse=always',shared/'created.raw',path],check=True)
    return path


def verify_namespace(directory, xtask):
    import json
    import os
    image = boot_image_module()
    shared = Path(os.environ['ALUMINOS_NAMESPACE_DISK'])
    step = os.environ['ALUMINOS_NAMESPACE_STEP']
    disk = directory/'namespace-gpt.raw'
    root = directory/'namespace-after.raw'
    image.extract_root(disk, json.loads((shared/'layout.json').read_text()), root)
    subprocess.run([xtask, 'verify-namespace-serial',step,directory], check=True)
    oracle = Path(__file__).resolve().parents[1]/'toolchains/ext4/namespace_oracle.py'
    subprocess.run([sys.executable,oracle,shared/'namespace-before.raw',root],check=True)
    if step == 'create':
        subprocess.run(['cp','--reflink=auto','--sparse=always',disk,shared/'created.raw'],check=True)

def block_arguments(directory, diagnostic):
    if diagnostic not in BLOCK_DIAGNOSTICS:
        return []
    xtask = Path(__file__).resolve().parents[1] / 'target/debug/xtask'
    if diagnostic == 'ext4-namespace':
        path = namespace_image(directory,xtask)
    else:
        subprocess.run([xtask, 'prepare-block-fixture', diagnostic, directory], check=True)
        path = directory/'block-test.raw'
    readonly = 'off' if diagnostic in ('block','ext4-replay','ext4-namespace') else 'on'
    return ['-drive', f'if=none,id=block_fixture,format=raw,cache=directsync,aio=threads,readonly={readonly},file={path}',
            '-device', 'virtio-blk-pci,drive=block_fixture,disable-legacy=on,disable-modern=off,addr=0x1e,serial=aluminos-block-test,romfile=']

def verify_block(directory, diagnostic):
    if diagnostic in BLOCK_DIAGNOSTICS:
        xtask = Path(__file__).resolve().parents[1] / 'target/debug/xtask'
        if diagnostic == 'ext4-namespace':
            verify_namespace(directory,xtask)
        else:
            subprocess.run([xtask, 'verify-block-fixture', diagnostic, directory], check=True)

def exercise_display(qmp, diagnostic, read_serial, deadline, directory):
    if diagnostic not in ('display','gpu'):
        return
    while 'AluminOS: GPU panels fenced=complete' not in read_serial().splitlines():
        if time.monotonic() >= deadline:
            raise TimeoutError('missing fenced display scene')
        time.sleep(.02)
    image = directory / 'display-panels.ppm'
    qmp.call('screendump', {'filename': str(image.resolve())})
    subprocess.run([sys.executable, Path(__file__).with_name('test-display.py'), image], check=True)
    if diagnostic == 'gpu':
        import runpy
        import socket
        mode = runpy.run_path(str(Path(__file__).with_name('test-gpu-mode.py')))
        with socket.socket(socket.AF_UNIX) as vnc:
            vnc.settimeout(max(.1, deadline-time.monotonic()))
            vnc.connect(str(directory/'gpu.sock'))
            mode['verify_modes'](vnc, directory, qmp.call)
    qmp.call('input-send-event', {'events': [
        {'type': 'key', 'data': {'down': down, 'key': {'type': 'qcode', 'data': 'd'}}}
        for down in (True, False)]})


def exercise_input(qmp, diagnostic, read_serial, deadline):
    if diagnostic not in INPUT_DIAGNOSTICS:
        return
    xtask = Path(__file__).resolve().parents[1] / 'target/debug/xtask'
    commands = json.loads(subprocess.check_output([xtask, 'input-diagnostic-commands', diagnostic]))
    def await_line(line):
        while time.monotonic() < deadline:
            lines=read_serial().splitlines()
            for actual in reversed(lines):
                if actual.startswith(('AluminOS: SMP-FOREIGN FAIL','AluminOS: SMP-FOREIGN error=',
                                      'AluminOS: TEST FAIL','AluminOS: kernel panic at ')):
                    raise ValueError(actual)
            if line in lines:
                return
            time.sleep(.02)
        raise TimeoutError('missing input diagnostic evidence: '+line)
    text = diagnostic == 'text'
    await_line('AluminOS: TEXT ready editors=2' if text else 'AluminOS: INPUT ready keyboard=1 pointer=1')
    for index, command in enumerate(commands):
        # Pointer and keyboard have independent virtqueues. Wait for the guest
        # to consume one device before issuing actions to the other.
        if text and index in (3, 42):
            await_line(f'AluminOS: text editor focused={0 if index == 3 else 1}')
        if text and index == 39:
            await_line('AluminOS: text source selection released')
        if text and index == 13:
            await_line('AluminOS: TEXT preedit=acute text=caf')
        if text and index == 31:
            await_line('AluminOS: TEXT preedit=pinyin spelling=nihao')
        if not text and index == 9:
            await_line('AluminOS: input pointer settled')
        qmp.call(command['execute'], command['arguments'])
    await_line('AluminOS: TEXT result source=café 你好 destination=café 你好 composition=system clipboard=system'
               if text else 'AluminOS: INPUT result keys=ab pointer=620,335 window=568,320 size=300x220')

def exercise_foreign_input(qmp, read_serial, deadline, fixture):
    exercise_input(qmp, 'input', read_serial, deadline)
    (fixture/'smp-input-complete').write_text('validated guest input result\n')
