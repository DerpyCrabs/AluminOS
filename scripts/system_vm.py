"""Virtual-device backend for the shared machine runner.

Consumes the published system and the same persistent-root transaction used by
VFIO. It never builds a workload-specific kernel or publishes failed state.
"""
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
import hashlib
import importlib.util
import json
import os
import random
from pathlib import Path
import re
import shutil
import socket
from runtime_diagnostics import SMP_ROOT_DIAGNOSTICS, SMP_HTTP_DIAGNOSTICS, BENCHMARK_DIAGNOSTICS, PROGRAM_STEPS, ProgramQualification, BROWSER_AUDIO_DIAGNOSTICS, block_arguments, verify_block, MESA_DIAGNOSTICS, TERMINAL_DIAGNOSTICS, verify_terminal
from remote_control import decode_journal, control, query_peer, MonitorPeers, renew_boot
import subprocess
import sys
import tempfile
import time
import usb_input
import nvme_fixture


def _capture_timeout_crash_evidence(root, config, directory, qmp, qmp_path):
    """Best-effort live QMP register + FIRST_FATAL + addr2line capture before terminating QEMU."""
    summary = {}
    own_sock = None
    try:
        def qmp_exec(command, arguments=None):
            if qmp is not None:
                if getattr(qmp, 'socket', None) is not None:
                    qmp.socket.settimeout(3.0)
                return qmp.call(command, arguments)
            nonlocal own_sock
            if own_sock is None:
                s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                s.settimeout(3.0)
                s.connect(str(qmp_path))
                f = s.makefile('rwb', buffering=0)
                f.readline()
                f.write(b'{"execute":"qmp_capabilities"}\n')
                f.readline()
                own_sock = (s, f)
            _, f = own_sock
            payload = {'execute': command}
            if arguments is not None:
                payload['arguments'] = arguments
            f.write((json.dumps(payload) + '\n').encode('utf-8'))
            while True:
                line = f.readline()
                if not line:
                    raise EOFError('QMP closed')
                msg = json.loads(line)
                if 'return' in msg:
                    return msg['return']
                if 'error' in msg:
                    raise RuntimeError(str(msg['error']))

        if qmp is None and not qmp_path.exists():
            return summary

        regs = qmp_exec('human-monitor-command', {'command-line': 'info registers -a'})
        if isinstance(regs, str) and regs:
            (directory / 'qmp-registers.txt').write_text(regs)
            vcpu_pcs = []
            cur_cpu = None
            for line in regs.splitlines():
                m_cpu = re.match(r'^CPU#(\d+)', line)
                if m_cpu:
                    cur_cpu = int(m_cpu.group(1))
                for key in ('PC=', 'RIP=', 'X30='):
                    for tok in line.split():
                        if tok.startswith(key):
                            vcpu_pcs.append({'cpu': cur_cpu, 'reg': key[:-1], 'addr': '0x' + tok[len(key):]})
            summary['vcpu_pcs'] = vcpu_pcs

        elf = root / 'target' / f"{config['arch']}-unknown-none" / 'release' / 'aluminos-kernel'
        if elf.exists():
            nm_out = subprocess.run(['nm', '-C', str(elf)], capture_output=True, text=True, timeout=5)
            fatal_addr = None
            for line in nm_out.stdout.splitlines():
                if 'aluminos_kernel::boot_journal::FIRST_FATAL' in line:
                    fatal_addr = int(line.split()[0], 16)
                    break
            if fatal_addr is not None:
                signed_val = fatal_addr - (1 << 64) if fatal_addr >= (1 << 63) else fatal_addr
                raw_path = directory / 'first-fatal.bin'
                try:
                    qmp_exec('memsave', {'val': signed_val, 'size': 4096, 'filename': str(raw_path)})
                    if raw_path.exists():
                        raw = raw_path.read_bytes()
                        runs = [m.group(0).decode('ascii', 'replace').strip()
                                for m in re.finditer(rb'[\x20-\x7e\n]{6,}', raw)]
                        runs = [r for r in runs if r]
                        if runs:
                            fatal_text = '\n'.join(runs)
                            (directory / 'first-fatal.txt').write_text(fatal_text + '\n')
                            summary['first_fatal'] = fatal_text
                except Exception as exc:
                    summary['first_fatal_error'] = str(exc)

            sym_addrs = []
            for entry in summary.get('vcpu_pcs', []):
                if entry['addr'].startswith('0xffff'):
                    sym_addrs.append(entry['addr'])
            if 'first_fatal' in summary:
                sym_addrs.extend(re.findall(r'0xffff[0-9a-fA-F]{12}', summary['first_fatal']))
            if sym_addrs:
                tool = shutil.which('llvm-addr2line') or shutil.which('addr2line')
                if tool:
                    sym = subprocess.run([tool, '-e', str(elf), '-f', '-C', '-i', *sym_addrs],
                                         capture_output=True, text=True, timeout=5)
                    if sym.stdout.strip():
                        (directory / 'crash-backtrace.txt').write_text(sym.stdout)
                        summary['symbolized_lines'] = sym.stdout.strip().splitlines()[:32]
    except Exception as exc:
        summary['capture_error'] = str(exc)
    finally:
        if own_sock is not None:
            try:
                own_sock[0].close()
            except Exception:
                pass
    return summary


def vfio_helpers(root):
    spec = importlib.util.spec_from_file_location('system_devices', root/'scripts/vfio-gpu.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def vm_inputs(root, arch, vfio, diagnostic=None):
    home = Path.home()
    inputs = {
        'qemu': home/'qemu-arm-net/build/qemu-system-aarch64',
        'slirp': home/'qemu-arm-net/sysroot/usr/lib/aarch64-linux-gnu/libslirp.so.0.4.0',
        'code': root/'toolchains/firmware/arm/evidence/artifacts/AAVMF_CODE.no-net.fd',
        'vars': root/'toolchains/firmware/arm/evidence/artifacts/AAVMF_VARS.no-net.fd',
        'rom': root/'toolchains/firmware/arm/qemu-evidence/vgabios-ramfb.bin',
    }
    if arch == 'x86_64':
        inputs = dict(qemu=vfio.BROWSER_QEMU, slirp=vfio.BROWSER_SLIRP, code=vfio.BROWSER_CODE,
                      vars=Path('/usr/share/edk2/x64/OVMF_VARS.4m.fd'))
    elif diagnostic in ('audio', 'derpbird-engine', 'shell-input') or diagnostic in BROWSER_AUDIO_DIAGNOSTICS:
        # QEMU 8.2 PCM_INFO needs the pinned used-length correction. Use the
        # network-capable build for both standalone and browser sound.
        import hashlib
        pins = dict(line.split('=', 1) for line in (root/'xtask/dependencies.txt').read_text().splitlines()
                    if line and not line.startswith('#'))
        inputs['qemu'] = Path(os.environ.get('ALUMINOS_AUDIO_QEMU',
            root/'target/audio-qemu-network/build/qemu-system-aarch64'))
        with inputs['qemu'].open('rb') as binary:
            if hashlib.file_digest(binary, 'sha256').hexdigest() != pins['qemu_arm_browser_audio_binary']:
                raise ValueError('ARM PCM QEMU binary does not match the pinned build')
    for path in inputs.values():
        if not path.is_file():
            raise FileNotFoundError(path)
    if not os.access('/dev/kvm', os.R_OK | os.W_OK):
        raise ValueError('KVM access is required for native virtual-device testing')
    return inputs


def guest_failure(serial):
    for line in serial.splitlines():
        if line.startswith(('AluminOS: SMP-WORKER-PANIC PASS ', 'AluminOS: SMP-HTTP-PANIC PASS ', 'AluminOS: SMP-HTTP-OWNER-PANIC PASS ')):
            continue
        if line.startswith(('UNEXPECTED ERROR:', 'panicked at ', 'AluminOS: kernel panic at ')) or any(marker in line for marker in ('AluminOS: TEST FAIL', 'PANIC', 'VERIFICATION FAILED:')):
            return line
    return None


def primary_browser_ready(serial):
    opened = 'AluminOS: browser-native primary-browser open status=0'
    before, marker, _ = serial.partition(opened)
    if 'AluminOS: current-browser title=Can’t reach ladybird' in before and (
            'AluminOS: current-browser title=resource://ladybird/desktop/' in before):
        raise RuntimeError('desktop resource navigation failed before DerpBird startup')
    return bool(marker)


def check_guest(serial, returncode=None, fixture_returncode=None):
    failure = guest_failure(serial)
    if failure is not None:
        raise RuntimeError('guest failure: '+failure)
    if returncode is not None: raise RuntimeError('VM exited before validation')
    if fixture_returncode is not None: raise RuntimeError('HTTPS fixture exited')


@contextmanager
def hold_foreground_cpu(qmp, proc):
    """Stop only the guest foreground CPU while its independent service CPU runs."""
    import ctypes
    import signal

    cpus = qmp.call("query-cpus-fast")
    tid = next(cpu["thread-id"] for cpu in cpus if cpu["cpu-index"] == 0)
    if not Path(f"/proc/{proc.pid}/task/{tid}").is_dir():
        raise RuntimeError("QMP returned a thread outside this VM")
    libc = ctypes.CDLL(None, use_errno=True)
    def ptrace(request):
        if libc.ptrace(request, tid, None, None) == -1:
            code = ctypes.get_errno()
            raise OSError(code, os.strerror(code))

    ptrace(0x4206)  # PTRACE_SEIZE does not signal the thread group.
    ptrace(0x4207)  # PTRACE_INTERRUPT enters a single-thread ptrace stop.
    waited, status = os.waitpid(tid, 0x40000000)  # __WALL
    if waited != tid or not os.WIFSTOPPED(status):
        raise RuntimeError(f"unexpected vCPU wait status {status}")
    try:
        if os.WSTOPSIG(status) != signal.SIGTRAP:
            raise RuntimeError(f"unexpected vCPU stop signal {os.WSTOPSIG(status)}")
        yield
    finally:
        ptrace(17)  # PTRACE_DETACH resumes the foreground CPU.


def exercise_desktop_interleavings(peer, key, qmp, directory, seed):
    """Replay normal input bursts, management calls and overlapping journal reads."""
    rng = random.Random(seed)
    path = directory / "desktop-interleavings.jsonl"
    reference = b""
    reference_start = 0
    identity = bytes(16)
    with path.open("w", buffering=1) as trace:
        for step in range(24):
            action = rng.choice(("journal", "journal", "status", "devices", "input"))
            before = time.monotonic()
            cursor = reference_start + rng.randrange(len(reference) + 1)
            event = {"seed": seed, "step": step, "action": action, "cursor": cursor}
            if action == "input":
                relative = usb_input.enabled() and usb_input.relative_pointer()
                event["type"] = "rel" if relative else "abs"
                low, high = (-24, 24) if relative else (0, 32767)
                event["positions"] = [rng.randint(low, high) for _ in range(rng.randint(1, 12))]
            trace.write(json.dumps(event) + "\n")
            if action == "input":
                qmp.call("input-send-event", {"events": [
                    {"type": event["type"], "data": {"axis": "x", "value": x}} for x in event["positions"]]})
            elif action in ("status", "devices"):
                result = query_peer(peer, key, action)
                expected = b"network-owner=running" if action == "status" else b"pci "
                if expected not in result:
                    raise ValueError(f"{action} failed, seed={seed} step={step}")
            else:
                payload, fault = decode_journal(query_peer(peer, key, "journal", cursor, identity))
                start = int.from_bytes(payload[:8], "big")
                boot = payload[8:24]
                data = payload[24:]
                if fault or (any(identity) and identity != boot) or start < cursor:
                    raise ValueError(f"unexpected guest state, seed={seed} step={step}")
                overlap = min(reference_start + len(reference) - start, len(data))
                if overlap > 0 and reference[start-reference_start:start-reference_start+overlap] != data[:overlap]:
                    raise ValueError(f"journal bytes changed, seed={seed} step={step}")
                if data:
                    reference_start, reference = start, data
                identity = boot
            trace.write(json.dumps({"step":step, "elapsed_ms":round((time.monotonic()-before)*1000)}) + "\n")


def validate_shutdown(serial):
    stages = ['system-shutdown requested', 'shutdown-producers joined',
              'shutdown-http retired', 'shutdown-children joined',
              'shutdown-finalizers completed', 'ext4-shutdown completed handles=0 requests=0 dirty=0',
              'system-shutdown completed']
    previous = -1
    lines = serial.splitlines()
    for stage in stages:
        matches = [i for i, line in enumerate(lines) if line.startswith('AluminOS: browser-native '+stage)]
        if len(matches) != 1 or matches[0] <= previous:
            raise ValueError('missing, repeated or unordered shutdown stage: '+stage)
        previous = matches[0]
    failure = guest_failure(serial)
    if failure is not None:
        raise ValueError('guest failed during shutdown: '+failure)


@contextmanager
def assign_wifi_device():
    pci = Path('/sys/bus/pci/devices')
    target = None
    for dev in sorted(pci.iterdir()):
        try:
            vendor = int((dev / 'vendor').read_text().strip(), 16)
            device = int((dev / 'device').read_text().strip(), 16)
        except Exception:
            continue
        if vendor == 0x8086 and device in (0x7740, 0xe440):
            target = dev
            break
    if target is None:
        raise RuntimeError('No supported Intel CNVi Wi-Fi device (8086:7740 or 8086:e440) found')
    members = sorted(p.name for p in (target / 'iommu_group/devices').iterdir())
    if members != [target.name]:
        raise RuntimeError(f'Wi-Fi IOMMU group is not isolated: {members}')
    subprocess.run(['modprobe', 'vfio-pci'], check=True)
    bdf = target.name
    try:
        (target / 'driver_override').write_text('vfio-pci')
        if (target / 'driver').exists():
            (target / 'driver/unbind').write_text(bdf)
        Path('/sys/bus/pci/drivers_probe').write_text(bdf)
        if not (target / 'driver').exists() or (target / 'driver').resolve().name != 'vfio-pci':
            raise RuntimeError(f'Failed to bind {bdf} to vfio-pci')
        yield bdf
    finally:
        try:
            if (target / 'driver').exists() and (target / 'driver').resolve().name == 'vfio-pci':
                (target / 'driver/unbind').write_text(bdf)
            (target / 'driver_override').write_text('\n')
            if not (target / 'driver').exists():
                Path('/sys/bus/pci/drivers_probe').write_text(bdf)
        except Exception:
            pass


def staged_identity(esp, receipt):
    # Verify the actual boot payload before adding per-run fixtures and commands.
    files = receipt['files']
    for name, expected in files.items():
        with (esp/name).open('rb') as stream:
            if hashlib.file_digest(stream, 'sha256').hexdigest() != expected:
                raise ValueError(f'published image mismatch: {name}')
    if not files or not receipt.get('source_digest'):
        raise ValueError('incomplete published image identity')
    return dict(source_digest=receipt['source_digest'],
                image_digest=hashlib.sha256(json.dumps(files, sort_keys=True).encode()).hexdigest(),
                engine=receipt.get('engine'))


def capture_interactive_stacks(root, config, directory, qmp):
    """The host can request a bounded stack sample even if all guest CPUs spin."""
    try:
        (directory/'request-backtrace').unlink()
    except FileNotFoundError:
        return
    report = directory/f'cpu-stacks-{time.monotonic_ns()}.txt'
    elf = root/'target'/f"{config['arch']}-unknown-none"/'release'/'aluminos-kernel'
    with tempfile.TemporaryDirectory(prefix='aluminos-gdb-', dir='/tmp') as tmp:
        endpoint = Path(tmp)/'cpu'
        try:
            qmp.call('human-monitor-command', {'command-line':
                     f'gdbserver unix:{endpoint},server=on,wait=off'})
            # No startup files, auto-loaded scripts, guest calls or memory writes.
            args = ['gdb', '-nx', '-q', '-batch', '-iex', 'set auto-load off',
                    '-iex', 'set debuginfod enabled off', '-ex', 'set remotetimeout 3',
                    '-ex', 'set print frame-arguments none', '-ex', f'target remote {endpoint}',
                    '-ex', 'thread apply all bt 24']
            if config['arch'] == 'x86_64':
                # The terminal IST stack ends in the hardware frame. For an
                # instruction fetch fault recover the interrupted PC and walk
                # only plausible frame links, without dumping stack contents.
                observer = Path(tmp)/'fault.gdb'
                observer.write_text("""set language c
define fault-frame
  if $pc >= (unsigned long long)&aluminos_x86_fatal && $pc < (unsigned long long)&aluminos_x86_fatal+64
    set $obs_frame = (unsigned long long *)$rsp
    if $obs_frame[1] == 14 && ($obs_frame[2] & 16)
      set $obs_ip = $obs_frame[3]
      printf "Fetch fault pc=%#llx flags=%#llx sp=%#llx\\n", $obs_ip, $obs_frame[5], $obs_frame[6]
      if ($obs_ip & 4095) != 0 && ($obs_ip & 4095) < 16
        disassemble $obs_ip & ~4095ULL, $obs_ip
      end
      x/5i $obs_ip
      set $obs_fp = (unsigned long long)$rbp
      set $obs_lo = $obs_frame[6]
      set $obs_n = 0
      while $obs_fp >= $obs_lo && $obs_fp - $obs_frame[6] < 1048576 && !($obs_fp & 7) && $obs_n < 12
        printf "Caller %d pc=%#llx\\n", $obs_n, ((unsigned long long *)$obs_fp)[1]
        set $obs_lo = $obs_fp + 16
        set $obs_fp = *(unsigned long long *)$obs_fp
        set $obs_n = $obs_n + 1
      end
    end
  end
end
thread apply all -c fault-frame
""")
                args += ['-x', str(observer)]
            args += ['-ex', 'detach', str(elf)]
            result = subprocess.run(args, timeout=12, capture_output=True)
            report.write_bytes(result.stdout + result.stderr)
        except (OSError, subprocess.TimeoutExpired) as error:
            report.write_text(str(error) + '\n')
        finally:
            qmp.call('human-monitor-command', {'command-line': 'gdbserver none'})


def wait_for_interactive_shutdown(proc, chronology, deadline, sample=None):
    while proc.poll() is None:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError('interactive VM deadline expired before guest reboot')
        try:
            proc.wait(timeout=min(remaining, 0.5))
        except subprocess.TimeoutExpired:
            failure = guest_failure(chronology.read())
            if failure:
                raise RuntimeError('interactive guest failure: ' + failure)
            if sample and remaining > 15:
                sample()
    if proc.returncode != 0:
        raise ValueError("interactive VM exited abnormally")
    return chronology.read()


def interactive_session(value, verify_control, diagnostic, boot_media, stress_seed):
    if value not in ('0', '1', 'offline'):
        raise ValueError('ALUMINOS_VM_INTERACTIVE must be 0, 1 or offline')
    if value == '0':
        return False
    if not verify_control or diagnostic or boot_media or stress_seed is not None:
        raise ValueError('interactive VM requires a desktop and loopback --journal-peer without scripted diagnostics')
    return True


def host_input_arguments(interactive, existing_args=(), by_path=Path('/dev/input/by-path')):
    value = os.environ.get('ALUMINOS_VM_HOST_INPUT', '0')
    if value not in ('0', '1'):
        raise ValueError('ALUMINOS_VM_HOST_INPUT must be 0 or 1')
    if value == '0':
        return []
    if not interactive:
        raise ValueError('ALUMINOS_VM_HOST_INPUT requires ALUMINOS_VM_INTERACTIVE')
    if not by_path.is_dir():
        return []
    seen = set()
    kbds = []
    ptrs = []
    for entry in sorted(by_path.iterdir()):
        name = entry.name
        if not (name.endswith('-event-kbd') or name.endswith('-event-mouse')):
            continue
        if ',' in str(entry):
            continue
        resolved = entry.resolve()
        if resolved in seen or not resolved.exists():
            continue
        seen.add(resolved)
        if name.endswith('-event-kbd'):
            kbds.append(entry)
        else:
            ptrs.append(entry)
    extra = []
    if ptrs and not any(str(a).startswith('virtio-mouse-pci') for a in existing_args):
        extra += ['-device', 'virtio-mouse-pci,disable-legacy=on,disable-modern=off']
    for i, path in enumerate(kbds):
        extra += ['-object', f'input-linux,id=host-kbd-{i},evdev={path},grab_all=on,repeat=on']
    for i, path in enumerate(ptrs):
        extra += ['-object', f'input-linux,id=host-ptr-{i},evdev={path}']
    return extra


def offline_desktop(args, port, *, intel=False):
    # Keep only the explicit host-to-guest control connection. No NIC
    # passthrough or second backend can provide an alternate route.
    net = f'user,id=net0,hostfwd=tcp:127.0.0.1:{int(port)}-:{int(port)}'
    backends = [args[i+1:i+2] for i, arg in enumerate(args) if arg == '-netdev']
    nics = [args[i+1:i+2] for i, arg in enumerate(args) if arg == '-nic']
    passthrough = [arg for arg in args if str(arg).startswith('vfio-')]
    expected = []
    if intel:
        from intel_gpu_fixture import gpu_device
        expected = [gpu_device()]
    if (backends != [[net]] or nics != [['none']] or '-net' in args
            or passthrough != expected):
        raise ValueError('offline VM requires one loopback-controlled user network')
    args[args.index(net)] = net + ',restrict=on'


def finish_desktop_volume(volume, directory, offline):
    volume.verify(directory)
    if not offline:
        volume.commit()


def run(root, config, application, timeout, journal_peer=None, physical_hub=False, boot_media=None, usb_image=False, stress_seed=None, workload=None, *, intel=False):
    v = vfio_helpers(root)
    diagnostic = v.diagnostic_request()
    maximum = {"smp-deadlines": 1260, "smp-http-stress": 2400}.get(diagnostic, 300) if application == "browser" else 300
    if not 1 <= timeout <= maximum: raise ValueError(f'timeout must be 1..{maximum} seconds')
    watchdog_test = application == "boot-watchdog"
    if watchdog_test: application = "browser"
    recovery_test = application == "boot-recovery"
    if recovery_test and (physical_hub or not journal_peer.startswith("127.0.0.1:")):
        raise ValueError("boot-recovery requires a loopback control endpoint")
    reboot_test = recovery_test or application == 'boot-reboot'
    if reboot_test:
        application = 'boot-network'
    early_control = reboot_test and not physical_hub and journal_peer.rsplit(":", 1)[0] == "127.0.0.1"
    verify_control = application == "browser" and journal_peer is not None
    session = os.environ.get('ALUMINOS_VM_INTERACTIVE', '0')
    offline = session == 'offline'
    interactive = interactive_session(session,
                                      verify_control and not watchdog_test, diagnostic, boot_media, stress_seed)
    memory_mib = int(os.environ.get('ALUMINOS_VM_MEMORY_MIB', '8192'))
    if memory_mib != 8192 and (not interactive or not 8192 <= memory_mib <= 65536):
        raise ValueError('custom memory requires interactive mode and 8192..65536 MiB')
    early_boot = application in ('boot-console', 'boot-network')
    x86 = config["arch"] == "x86_64"
    if intel:
        import fcntl
        import intel_gpu_fixture as igd
        if not (x86 and interactive and igd.enabled() and not igd.lpss_i2c_enabled()
                and journal_peer.rsplit(':', 1)[0] == '127.0.0.1' and 1 <= int(journal_peer.rsplit(':', 1)[1]) <= 65535):
            raise ValueError('expected an interactive Intel GPU and loopback control')
        igd.preflight()
    inputs = vm_inputs(root, config["arch"], v, diagnostic)
    deployment = root/'target/system'/config['name']
    published = deployment/'fat'
    if diagnostic in PROGRAM_STEPS and workload is None:
        workload = ProgramQualification(diagnostic)
        for _ in range(PROGRAM_STEPS[diagnostic]):
            run(root,config,application,timeout,journal_peer,physical_hub,boot_media,usb_image,stress_seed,workload)
        return
    directory = root/'target/xtask/logs'/f'run-{time.time_ns()}-{os.getpid()}'
    directory.mkdir(parents=True, mode=0o700 if interactive else 0o777)
    print('Invocation: '+str(directory), flush=True)
    outcome = dict(success=False, machine=dict(config, graphics='intel' if intel else 'virtio'), application=application)
    outcome.update(invocation=directory.name, diagnostic=diagnostic, stress_seed=stress_seed)
    assignment = ExitStack()
    proc = fixture = qmp = None
    try:
        if boot_media:
            if boot_media.parent != Path('/dev/disk/by-id') or not boot_media.name.startswith('usb-') or not boot_media.is_block_device() or ',' in str(boot_media):
                raise ValueError('expected USB block device by stable ID')
            disk_args = ['-drive', f'if=none,format=raw,snapshot=on,file={boot_media},id=stick']
            if not early_boot:
                disk_args += ['-device','qemu-xhci,id=rootusb','-device',
                    'usb-storage,bus=rootusb.0,drive=stick,bootindex=1',
                    '-netdev','user,id=bootnet','-device','usb-net,bus=rootusb.0,netdev=bootnet']
        else:
            esp = directory/'esp'
            subprocess.run(['cp', '-a', '--reflink=auto', str(published)+'/.', str(esp)], check=True)
            outcome['image_identity'] = staged_identity(esp, json.loads((deployment/'build.json').read_text()))
            for path in esp.rglob('*'):
                if path.is_file(): path.chmod(path.stat().st_mode | 0o200)
            fixture_dir = directory/'https'
            subprocess.run([sys.executable, str(root/'xtask/https_fixture.py'), 'prepare', str(fixture_dir)], check=True)
            for name in ('https-root.der', 'https-nonce'): shutil.copyfile(fixture_dir/name, esp/name)
            (esp/'boot-time').write_bytes(int(time.time()).to_bytes(8, 'little'))
            v.stage_application_request(esp, 'browser' if early_boot else application)
            v.stage_diagnostic(esp, application, diagnostic)
            v.stage_browser_url(esp, 'https://aluminos.test/speedometer/' if diagnostic in BENCHMARK_DIAGNOSTICS else 'https://aluminos.test/system-runner')
            read_diagnostic = diagnostic == 'smp-http-stress' or os.environ.get('ALUMINOS_EXT4_READ_DIAGNOSTIC', '0') == '1'
            if read_diagnostic:
                from ext4_read_diagnostic import stage_request
                stage_request(esp)
            if application == 'boot-network' or verify_control:
                from ipaddress import IPv4Address
                address, port = journal_peer.rsplit(':', 1)
                if early_control:
                    collector = assignment.enter_context(socket.socket())
                    collector.bind(("127.0.0.1", 0))
                    collector.listen(1)
                    forward_port = int(port)
                    address, port = "10.0.2.2", collector.getsockname()[1]
                if reboot_test or verify_control:
                    key=os.urandom(32) if verify_control or early_control else (deployment/'journal.key').read_bytes()
                    if len(key)!=32: raise ValueError("expected a 32-byte journal key")
                    with (esp/'journal-key').open('xb') as keyfile:
                        os.fchmod(keyfile.fileno(), 0o600)
                        keyfile.write(key)
                    with (esp/'limine.conf').open('a') as config_file:
                        config_file.write('    module_path: boot():/journal-key\n    module_string: aluminos-journal-key-v1\n')
                (esp/'journal-peer').write_bytes(IPv4Address(address).packed + int(port).to_bytes(2, 'big'))
                with (esp/'limine.conf').open('a') as config_file:
                    config_file.write('    module_path: boot():/journal-peer\n    module_string: aluminos-journal-peer-v1\n')
            if watchdog_test:
                (esp/'trial-watchdog').write_bytes((30).to_bytes(2, 'big'))
                with (esp/'limine.conf').open('a') as cfg:
                    cfg.write('    module_path: boot():/trial-watchdog\n    module_string: aluminos-trial-watchdog-v1\n')
            usb_input.stage_network_selection(esp)
            nvme_fixture.stage_request(esp)
            wifi_profile = os.environ.get('ALUMINOS_WIFI_PROFILE')
            if wifi_profile:
                profile_path = Path(wifi_profile)
                if not profile_path.is_file():
                    raise ValueError(f'missing Wi-Fi profile: {profile_path}')
                shutil.copyfile(profile_path, esp/'wifi-profile')
                with (esp/'limine.conf').open('a') as cfg:
                    cfg.write('    module_path: boot():/wifi-profile\n    module_string: aluminos-wifi-profile-v1\n')
            media_backend = None
            root_snapshot = os.environ.get('ALUMINOS_VM_ROOT_SNAPSHOT')
            if root_snapshot:
                if not interactive:
                    raise ValueError('ALUMINOS_VM_ROOT_SNAPSHOT requires interactive mode')
                v.stage_sntp(esp)
                if intel:
                    lock = assignment.enter_context(open('/run/lock/aluminos-vfio.lock', 'w'))
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    assignment.enter_context(igd.assignment(directory, timeout))
                    v.dma_environment()
                    igd.stage_wiring(esp)
                nbd_sock = directory/'snapshot-disk.nbd'
                snap_esp = directory/'snapshot-esp.raw'
                snap_cmd = [
                    sys.executable, str(root/'toolchains/boot/snapshot_disk.py'),
                    '--fat', str(esp), '--root', root_snapshot,
                    '--socket', str(nbd_sock), '--esp-image', str(snap_esp),
                    '--arch', 'BOOTX64.EFI' if x86 else 'BOOTAA64.EFI',
                ]
                use_sudo = not os.access(root_snapshot, os.R_OK)
                if use_sudo:
                    snap_cmd = ['sudo', '-n', *snap_cmd, '--chown-uid', str(os.getuid()), '--chown-gid', str(os.getgid())]
                snap_proc = subprocess.Popen(snap_cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                def _stop_snap(p=snap_proc, s=use_sudo):
                    if p.poll() is None:
                        if s:
                            subprocess.run(['sudo', '-n', 'kill', '-TERM', str(p.pid)], check=False)
                        else:
                            p.terminate()
                        try:
                            p.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            if s:
                                subprocess.run(['sudo', '-n', 'kill', '-KILL', str(p.pid)], check=False)
                            else:
                                p.kill()
                assignment.callback(_stop_snap)
                ready_line = snap_proc.stdout.readline().strip()
                if ready_line != 'READY':
                    err_out = snap_proc.stderr.read()
                    raise RuntimeError(f'snapshot_disk failed: {ready_line!r} {err_out}')
                volume = None
                disk_args = [
                    '-drive', f'if=none,format=raw,snapshot=on,file=nbd+unix:///?socket={nbd_sock},id=rootfs',
                    '-device', 'virtio-blk-pci,drive=rootfs,disable-legacy=on,disable-modern=off',
                ]
                outcome['publish_root'] = False
            else:
                volume = v.SystemVolume(root, published, directory, read_diagnostic=read_diagnostic,usb_root=usb_image)
                media_backend = None
                if os.environ.get('ALUMINOS_DESKTOP_MEDIA_FIXTURE') == '1':
                    from desktop_media_fixture import serve
                    media_backend = assignment.enter_context(serve(root,directory))
                    volume.desktop_media_origin = 'https://aluminos.test'
                volume.workload=workload
                v.stage_sntp(esp)
                if intel:
                    lock = assignment.enter_context(open('/run/lock/aluminos-vfio.lock', 'w'))
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    assignment.enter_context(igd.assignment(directory, timeout))
                    v.dma_environment()
                    igd.stage_wiring(esp)
                volume.prepare_boot(esp, directory, boot_arch='BOOTX64.EFI' if x86 else 'BOOTAA64.EFI')
                disk_args = volume.arguments()
        shutil.copyfile(inputs['vars'], directory/'VARS.fd')
        if x86:
            subprocess.run([sys.executable, str(root/'toolchains/qemu/slirp/rom-snapshot.py'),
                            str(v.BROWSER_ROMS), str(directory/'roms'), str(directory/'roms.json')], check=True)
        else:
            (directory/'roms').mkdir()
            shutil.copyfile(inputs['rom'], directory/'roms/vgabios-ramfb.bin')
        if not boot_media and volume is not None:
            fixture_log = assignment.enter_context((directory/'https.log').open('w'))
            if diagnostic in BENCHMARK_DIAGNOSTICS:
                distribution = Path('/home/crab/Projects/AluminOS-runs/speedometer-2.0-67c14ad5-complete01/Speedometer2.0')
                command = [sys.executable, root/'toolchains/speedometer-2.0/server.py', distribution, fixture_dir, fixture_dir]
                if diagnostic == 'deadline-trace': command.append('--deadline-trace')
            else:
                mode = 'serve_stress' if diagnostic == 'smp-http-stress' else 'serve_worker' if diagnostic == 'smp-foreign' else 'serve_system_desktop' if diagnostic == 'local-desktop' else 'serve_browser'
                if diagnostic == 'derpbird-engine':
                    mode = 'serve_browser_video'
                    shutil.copyfile(root/'xtask/fixtures/native-motion.mp4', fixture_dir/'native-motion.mp4')
                command = [sys.executable, root/'xtask/https_fixture.py', mode, fixture_dir]
            requests = assignment.enter_context((fixture_dir/'requests.log').open('w')) if diagnostic in SMP_HTTP_DIAGNOSTICS else fixture_log
            fixture_env = os.environ.copy()
            if media_backend:
                fixture_env['ALUMINOS_DERP_ORIGIN'] = media_backend
            fixture = subprocess.Popen(command, stdout=requests, stderr=fixture_log, env=fixture_env)
        qmp_path = directory/'qmp.sock'
        args = [str(inputs['qemu']), '-machine', 'q35' if x86 else 'virt-8.2,gic-version=3,acpi=on,secure=off,virtualization=off',
                '-accel', 'kvm', '-cpu', 'host,migratable=off,invtsc=on,vmware-cpuid-freq=on,tsc-deadline=on,enforce' if x86 else 'host', '-m', f'{memory_mib}M', '-smp', '4',
                '-display', 'none', '-serial', 'stdio', '-monitor', 'none', '-nic', 'none',
                '-no-reboot', '-L', str(directory/'roms'),
                '-drive', f'if=pflash,format=raw,readonly=on,file={inputs["code"]}',
                '-drive', f'if=pflash,format=raw,file={directory}/VARS.fd',
                '-device', 'virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off,xres=1024,yres=768',
                *nvme_fixture.arguments(directory), *usb_input.arguments(), *usb_input.storage_arguments(directory), *usb_input.audio_arguments(directory),
                '-netdev', 'user,id=net0', '-device', 'virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=',
                *disk_args, '-qmp', f'unix:{qmp_path},server=on,wait=off']
        if diagnostic in ('audio', 'derpbird-engine', 'shell-input') or diagnostic in BROWSER_AUDIO_DIAGNOSTICS:
            audio_format = ',out.frequency=48000,out.channels=2,out.format=s16' if diagnostic != 'audio' else ''
            args += ['-audiodev', f'wav,id=audio0,path={directory}/virtio-audio.wav{audio_format}',
                     '-device', 'virtio-sound-pci,streams=1,audiodev=audio0,disable-legacy=on,disable-modern=off']
        if diagnostic == 'gpu':
            args += ['-vnc', f'unix:{directory}/gpu.sock']
        args += block_arguments(directory, diagnostic)
        if x86 and diagnostic in TERMINAL_DIAGNOSTICS:
            args += ['-device', 'isa-debug-exit,iobase=0xf4,iosize=0x04']
        if verify_control:
            if address != "127.0.0.1":
                raise ValueError("virtual desktop control verification requires a loopback endpoint")
            args[args.index("user,id=net0")] += f",hostfwd=tcp:127.0.0.1:{int(port)}-:{int(port)}"
        if watchdog_test:
            args.remove('-no-reboot')
        if reboot_test:
            # Cover physical-sized direct maps across both early network boots.
            if not physical_hub:
                args[args.index('-m') + 1] = '64G'
            args.remove('-no-reboot')
        if early_boot:
            # Exercise the normal kernel with GOP, no injected SPCR, and no input devices.
            args[args.index('virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off,xres=1024,yres=768')] = 'VGA'
            start = args.index('VGA') + 1
            end = args.index('-netdev', start)
            # Remove the virtual NIC as well. Only boot-network supplies Ethernet.
            del args[start:end + 4]
            if application == 'boot-network':
                for index, arg in enumerate(args):
                    if arg.startswith('virtio-blk-pci,'):
                        # Firmware can boot AHCI. Without a guest AHCI root driver,
                        # the recovery case reaches the real missing-root error.
                        args[index] = ('ide-hd,drive=rootfs,bootindex=1' if recovery_test else
                                       arg + ',iommu_platform=on,bootindex=1')
            if physical_hub:
                # A real controller may expose another bootable USB drive.
                args += ['-boot', 'strict=on']
                port = v.ethernet_port('auto')
                controller = v.ethernet_controller(port)
                outcome['usb_branch'] = v.ethernet_hub_branch(port)
                assignment.enter_context(v.assign_usb_controller(controller))
                args += ['-device', 'intel-iommu,intremap=off,caching-mode=on',
                         '-device', f'vfio-pci,host={controller.name}']
            elif application == 'boot-network':
                args += ['-device', 'intel-iommu,intremap=off', '-device', 'qemu-xhci,id=usb',
                         '-netdev', 'user,id=usbnet', '-device', 'usb-net,bus=usb.0,netdev=usbnet']
            if early_control:
                args[args.index("user,id=usbnet")] += f",hostfwd=tcp:127.0.0.1:{forward_port}-:{port}"
            if boot_media:
                args += ['-device', 'usb-storage,bus=usb.0,drive=stick,bootindex=1']
        elif x86:
            if boot_media:
                start = args.index('user,id=net0')-1
                del args[start:start+4]
            if os.environ.get('ALUMINOS_VFIO_WIFI', '0') == '1':
                wifi_bdf = assignment.enter_context(assign_wifi_device())
                outcome['wifi_bdf'] = wifi_bdf
                args += ['-device', f'vfio-pci,host={wifi_bdf},rombar=0']
            args = v.uart_arguments(args, directory) + ['-vga', 'none']
        if intel:
            args[0] = str(igd.QEMU)
            index = next(i for i, arg in enumerate(args) if arg.startswith('virtio-gpu-pci,'))
            args[index-1:index+1] = igd.arguments() + ['-mem-prealloc']
        args += host_input_arguments(interactive, args)
        if offline:
            offline_desktop(args, port, intel=intel)
            outcome.update(network_restricted=True, publish_root=False)
        (directory/'command.json').write_text(json.dumps(args, indent=2)+'\n')
        env = dict(os.environ, LD_LIBRARY_PATH=str(inputs['slirp'].parent))
        if usb_input.audio_enabled():
            import audio_capture_timing
            env=audio_capture_timing.environment(directory,env)
        with (directory/'serial.log').open('w') as serial, (directory/'qemu.stderr.log').open('w') as errors, (directory/'qmp.jsonl').open('w') as qmp_log:
            deadline = time.monotonic()+timeout
            proc = subprocess.Popen(args, cwd=directory, env=env, stdin=subprocess.DEVNULL, stdout=serial, stderr=errors)
            if intel:
                igd.started(proc)
                assignment.callback(igd.reaped, proc)
            chronology = v.SerialChronology(directory)
            if diagnostic in TERMINAL_DIAGNOSTICS:
                if diagnostic == 'smp-foreign':
                    from runtime_diagnostics import exercise_foreign_input
                    while not qmp_path.exists():
                        check_guest(chronology.read(), proc.poll(), fixture.poll())
                        if time.monotonic() >= deadline: raise TimeoutError('missing QMP for SMP input')
                        time.sleep(.02)
                    qmp = v.QMP(qmp_path, qmp_log)
                    exercise_foreign_input(qmp, chronology.read, deadline, fixture_dir)
                status = proc.wait(timeout=max(1, deadline-time.monotonic()))
                outcome.update(verify_terminal(chronology.read(), diagnostic, config['arch'], status, fixture_dir))
                verify_root = diagnostic in MESA_DIAGNOSTICS or diagnostic in SMP_ROOT_DIAGNOSTICS or bool(workload)
                if verify_root:
                    volume.verify(directory)
                    if workload: workload.verify(volume,directory)
                if diagnostic in SMP_ROOT_DIAGNOSTICS: volume.commit()
                outcome.update(success=True, shutdown=verify_root, root_verified=verify_root)
                return
            def progress():
                if interactive and qmp is not None:
                    capture_interactive_stacks(root, config, directory, qmp)
                text = chronology.read()
                check_guest(text, proc.poll(), fixture.poll() if fixture else None)
                return text
            def await_stage(predicate):
                while time.monotonic() < deadline:
                    text = progress()
                    if predicate(text): return text
                    time.sleep(.02)
                raise TimeoutError('system workflow exceeded timeout')
            await_stage(lambda _: qmp_path.exists())
            class LoggedQMP(v.QMP):
                def call(self, command, arguments=None):
                    self.log.write(json.dumps({'execute':command, 'arguments':arguments})+'\n')
                    self.log.flush()
                    return super().call(command, arguments)
            qmp = LoggedQMP(qmp_path, qmp_log)
            if early_boot:
                if early_control:
                    from boot_journal_receiver import receive
                    collector.settimeout(max(1, deadline - time.monotonic()))
                    conn, _ = collector.accept()
                    if recovery_test:
                        with conn:
                            conn.settimeout(10)
                            receive(conn, directory)
                        collector.settimeout(max(1, deadline - time.monotonic()))
                        conn, _ = collector.accept()
                        with conn:
                            conn.settimeout(10)
                            failure = receive(conn, directory).read_bytes()
                        if b"device initialization failure=MissingDevice" not in failure:
                            raise ValueError("missing root did not reach recovery")
                        # The upload connection has closed. The management service
                        # must still be able to return the failure and reboot.
                        with socket.create_connection(("127.0.0.1", forward_port), timeout=5) as inbound:
                            journal = control(inbound, key, "log")
                        if b"device initialization failure=MissingDevice" not in journal:
                            raise ValueError("recovery service lost the failure journal")
                        with socket.create_connection(("127.0.0.1", forward_port), timeout=5) as inbound:
                            if control(inbound, key, "reboot") != b"reboot\n":
                                raise ValueError("recovery reboot rejected")
                        collector.settimeout(max(1, deadline - time.monotonic()))
                        conn, _ = collector.accept()
                        with conn:
                            conn.settimeout(10)
                            receive(conn, directory)
                        # Exercise the emergency firmware path before any root
                        # is mounted. A fresh journal proves the reset occurred.
                        conn, _ = collector.accept()
                        with conn:
                            conn.settimeout(10)
                            with socket.create_connection(("127.0.0.1", forward_port), timeout=5) as inbound:
                                if control(inbound, key, "force-reset") != b"force-reset\n":
                                    raise ValueError("emergency reset rejected")
                        collector.settimeout(max(1, deadline - time.monotonic()))
                        conn, _ = collector.accept()
                        with conn:
                            conn.settimeout(10)
                            receive(conn, directory)
                        qmp.call("query-status")
                        events = [json.loads(line) for line in (directory/"qmp.jsonl").read_text().splitlines()]
                        if not any(e.get("event") == "RESET" and e.get("data", {}).get("reason") == "guest-reset" for e in events):
                            raise ValueError("recovery did not reset the guest")
                        outcome.update(success=True, recovery_reboot=True)
                        qmp.call("quit")
                        proc.wait(timeout=10)
                        qmp.close()
                        qmp = None
                        return
                    with conn:
                        # The kernel is delivering its boot journal, before GPU
                        # setup, root mount or application launch.
                        for command in ("status", "follow", "reboot"):
                            with socket.create_connection(("127.0.0.1", forward_port), timeout=5) as inbound:
                                result = control(inbound, key, command)
                            if command == "status" and b"network-owner=running" not in result:
                                raise ValueError("missing pre-application network status")
                            if command == "follow" and len(result) <= 24:
                                raise ValueError("empty pre-application journal")
                            if command == "reboot" and result != b"reboot\n":
                                raise ValueError("pre-application reboot rejected")
                        # A second outbound journal establishes that the guest
                        # rebooted. NAT may retain the first TCP flow across reset.
                        collector.settimeout(max(1, deadline - time.monotonic()))
                        next_boot, _ = collector.accept()
                    conn = next_boot
                    with conn:
                        conn.settimeout(10)
                        receive(conn, directory)
                    outcome["pre_application_control"] = True
                from boot_console_check import check
                outcome['boot_console'] = check(qmp, directory, root, deadline, application)
                if reboot_test:
                    events = [json.loads(line) for line in (directory/'qmp.jsonl').read_text().splitlines()]
                    if not any(e.get('event') == 'RESET' and e.get('data', {}).get('reason') == 'guest-reset' for e in events):
                        raise ValueError('guest did not reset before journal echo')
                    outcome['guest_reboot_verified'] = True
                if physical_hub:
                    v.verify_guest_hub_branch(outcome['usb_branch'], (directory/'boot-console.txt').read_text())
                outcome['shutdown'] = False  # This diagnostic ends at the early boot milestone.
                qmp.call('quit')
                proc.wait(timeout=10)
                qmp.close()
                qmp = None
                outcome['success'] = True
                return
            from runtime_diagnostics import exercise_display, exercise_input
            exercise_display(qmp, v.diagnostic_request(), progress, deadline, directory)
            exercise_input(qmp, v.diagnostic_request(), progress, deadline)
            if verify_control:
                while time.monotonic() < deadline:
                    try:
                        with socket.create_connection((address, int(port)), timeout=0.5) as conn:
                            initial_status = control(conn, key, "status")
                        break
                    except (OSError, EOFError):
                        progress()
                        time.sleep(0.02)
                else:
                    raise TimeoutError("system management unavailable during startup")
                outcome["first_control_status"] = initial_status.decode().strip()
            shell_ready = 'AluminOS: browser-native shell-start status=0'
            browser_open = 'AluminOS: browser-native primary-browser open status=0'
            startup = await_stage(primary_browser_ready)
            if shell_ready not in startup or startup.index(shell_ready) > startup.index(browser_open):
                raise ValueError("browser opened before the desktop shell")
            outcome['shell_before_browser'] = True
            if diagnostic == 'derpbird-engine':
                revision = (root/'toolchains/cxx/current/source.lock').read_text().strip().rsplit('/', 1)[1]
                if f'current-browser engine={revision} ' not in startup:
                    raise ValueError(f'guest browser did not start the pinned engine {revision}')
                checks = ('content-blocker userscript userstyle IME',
                          'script watchdog and cumulative buffer quota',
                          'WebContent restart restored both documents')
                for check in checks:
                    if f'DerpBird {check} PASS' not in startup:
                        raise ValueError(f'guest engine check failed: {check}')
                outcome['derpbird_engine_revision'] = revision
            if watchdog_test:
                peers = MonitorPeers([(address,int(port))], key)
                identity = renew_boot(peers, None)
                stale = bytes([identity[0]^1])+identity[1:]
                if stale == bytes(16):
                    stale = bytes([2])+identity[1:]
                if peers.query("renew-boot", boot_id=stale) != bytes([0])+identity:
                    raise ValueError("watchdog accepted a different boot identity")
                renew_boot(peers, identity)
                qmp.call("set_link", {"name": "net0", "up": False})
                while time.monotonic() < deadline:
                    qmp.call("query-status")
                    events = map(json.loads, (directory/"qmp.jsonl").read_text().splitlines())
                    if any(e.get("event") == "RESET" and e.get("data", {}).get("reason") == "guest-reset" for e in events):
                        break
                    time.sleep(.25)
                else:
                    raise TimeoutError("trial lease did not reset the VM after link loss")
                qmp.call("quit")
                proc.wait(timeout=10)
                outcome.update(success=True, watchdog_reset=True)
                return
            if nvme_fixture.enabled():
                await_stage(nvme_fixture.probe_ready)
            outcome['engine_revision'] = v.browser_engine_revision(startup, root)
            (directory/'input-devices.json').write_text(json.dumps(qmp.call('query-mice'), indent=2)+'\n')
            sys.path.insert(0, str(root/"tests/desktop-ux"))
            from oracle import parse_ppm
            from system_interaction import exercise
            def capture():
                path = directory/'desktop.ppm'
                qmp.call('screendump', {'filename': str(path)})
                return parse_ppm(path.read_bytes())
            if diagnostic == 'shell-input' and volume.desktop_media_origin:
                from desktop_media_fixture import verify_bottom_panel
                outcome['bottom_panel'] = verify_bottom_panel(startup, capture, directory, deadline)
            if usb_input.enabled():
                usb_input.exercise_storage(qmp, progress, deadline, directory)
                usb_input.hotplug(qmp, progress, deadline, directory)
                outcome['usb_hotplug_verified'] = True
                outcome['usb_network_reconnect'] = usb_input.network_reconnect(qmp,progress,deadline,directory)
                outcome['usb_pen'] = usb_input.verify_pen(qmp,directory,deadline,progress)
                outcome['usb_leds'] = usb_input.verify_leds(qmp, directory, deadline, progress)
            if diagnostic in BENCHMARK_DIAGNOSTICS:
                await_stage(lambda _: (fixture_dir/'qualification-ready').exists())
                qmp.call('send-key', {'keys': [{'type': 'qcode', 'data': 'ret'}]})
                result = fixture_dir/'speedometer-result.json'
                await_stage(lambda _: result.exists())
                subprocess.run([root/'target/debug/xtask', 'verify-speedometer-result', result], check=True)
                outcome['speedometer'] = json.loads(result.read_text())['resultsWithStatistics']
                capture()
            elif interactive:
                print(f'Interactive desktop ready at {address}:{port} (key in {esp}/journal-key)', flush=True)
                outcome['interactive'] = True
            elif boot_media:
                capture()
            else:
                outcome['interaction'] = exercise(qmp, capture, directory,
                (fixture_dir/'https-nonce').read_text().strip(), deadline, progress)
            if not boot_media and volume is not None and volume.desktop_media_origin:
                from desktop_media_fixture import exercise_launcher
                outcome['desktop_media'] = exercise_launcher(qmp,capture,directory,deadline,progress)
                if diagnostic == 'shell-input':
                    from desktop_media_fixture import exercise_drag_cancel
                    outcome['drag_cancel'] = exercise_drag_cancel(qmp,capture,directory,deadline,progress)
            if diagnostic == 'derpbird-engine':
                video_result = fixture_dir/'system-runner-video-ended'
                nonce = (fixture_dir/'https-nonce').read_text().strip()
                await_stage(lambda _: video_result.exists() and video_result.read_text() == nonce)
                outcome['browser_video_ended'] = True
            if usb_input.enabled(): outcome['usb_typing'] = usb_input.type_text(qmp, directory, (fixture_dir/'https-nonce').read_text().strip(), deadline, progress, capture)
            if usb_input.enabled():
                outcome['usb_composite'] = usb_input.exercise_composite(qmp, progress, deadline, directory)
                outcome['usb_scroll'] = (usb_input.verify_scroll(qmp, capture, directory, deadline, progress)
                    if usb_input.pointer_model()!='usb-wacom-tablet' else {'supported':False,'reason':'QEMU PenPartner vendor reports contain no wheel'})
            # The pinned QEMU exports PPM; the validated RGB captures above
            # are the authoritative scanout artifacts.
            if diagnostic in BROWSER_AUDIO_DIAGNOSTICS:
                nonce = (fixture_dir/'https-nonce').read_text().strip()
                def audio_key(key, marker, count=1):
                    qmp.call('send-key', {'keys': [{'type': 'qcode', 'data': key}]})
                    await_stage(lambda text: text.count(marker) >= count)

                for cycle in range(1, 4):
                    result = fixture_dir/f'usb-audio-result-{cycle}.json'
                    await_stage(lambda text: result.exists())
                    if diagnostic == 'audio-controls' and cycle > 1:
                        audio_key('n', 'AUDIO-MIX tone joined', cycle - 1)
                    await_stage(lambda text: text.count('AUDIO-CONSUMER end frames=') >= cycle)
                    if json.loads(result.read_text()) != {'nonce': nonce, 'cycle': cycle, 'ended': True}:
                        raise ValueError(f'Native playback cycle {cycle} failed')
                    if cycle < 3:
                        if diagnostic == 'audio-controls':
                            audio_key('m', 'AUDIO-MIX tone started', cycle)
                            if cycle == 2:
                                audio_key('j', 'AUDIO-MIX tone gain=50')
                        pending = fixture_dir/'audio-next.tmp'
                        pending.write_text(json.dumps({'nonce': nonce, 'cycle': cycle + 1}))
                        pending.replace(fixture_dir/'usb-audio-next.json')
                if diagnostic == 'audio-controls':
                    for key, marker in [('d', 'AUDIO-CONTROL discard-resolved'), ('f', 'AUDIO-CONTROL released')]:
                        qmp.call('send-key', {'keys': [{'type': 'qcode', 'data': key}]})
                        await_stage(lambda text: marker in text)
            if diagnostic == 'idle-counters':
                v.measure_static_desktop(chronology.read, deadline, directory)
            usb_input.exercise_audio(progress,directory,deadline)
            if diagnostic == 'derpbird-engine':
                from system_interaction import capture_derpbird_inspector, exercise_derpbird_split
                outcome['derpbird_split'] = exercise_derpbird_split(qmp, capture, directory, deadline, progress)
                sent = fixture_dir/'derpbird-download-sent'
                await_stage(lambda _: sent.exists() and sent.read_text() == nonce)
                outcome["derpbird_inspector"] = capture_derpbird_inspector(capture, directory, deadline, progress)
                tracker_control = fixture_dir/'derpbird-tracker-control'
                if not tracker_control.exists() or tracker_control.read_text() != nonce or (fixture_dir/'derpbird-tracker-blocked').exists():
                    raise ValueError('The HTTPS tracker must be reached before the blocking rule and suppressed after it')
                outcome['derpbird_content_blocking'] = {'control_received': True, 'filtered_request_received': False}
            usb_input.prepare_storage_shutdown(qmp,progress,deadline,directory)
            if os.environ.get('ALUMINOS_VFIO_WIFI', '0') == '1' and os.environ.get('ALUMINOS_WIFI_PROFILE'):
                wifi_deadline = min(deadline, time.monotonic() + 25.0)
                while time.monotonic() < wifi_deadline:
                    wtext = progress()
                    if 'secondary network IPv4 lease Some(' in wtext:
                        break
                    time.sleep(0.2)
                wtext = progress()
                outcome['wifi_associated'] = 'Wi-Fi associated aid=' in wtext
                outcome['wifi_ipv4_lease'] = 'secondary network IPv4 lease Some(' in wtext
                if not outcome['wifi_associated']:
                    raise RuntimeError('Physical Wi-Fi did not associate')
                if not outcome['wifi_ipv4_lease']:
                    raise RuntimeError('Physical Wi-Fi did not acquire an IPv4 DHCP lease')
            if interactive:
                # The operator drives the normal guest protocol up to reboot.
                # A clean QEMU exit alone is insufficient to publish a root.
                text = wait_for_interactive_shutdown(
                    proc, chronology, deadline,
                    lambda: capture_interactive_stacks(root, config, directory, qmp))
            elif verify_control:
                def request(command):
                    return query_peer((address, int(port)), key, command)
                if query_peer((address, int(port)), key, "launch", application="derpbird") != b"queued\n":
                    raise ValueError("remote browser launch rejected")
                await_stage(lambda text: "remote launch app=Some(1) accepted=true" in text and any("Shell browser startup" in line and line.rstrip().endswith("status=0") for line in text.splitlines()))
                # A client waiting to send its request must not serialize other
                # management connections behind its five-second handshake timeout.
                peer = (address, int(port))
                with socket.create_connection(peer, timeout=5) as first:
                    if len(first.recv(32, socket.MSG_WAITALL)) != 32:
                        raise ValueError("incomplete management challenge")
                    if b"network-owner=running" not in query_peer(peer, key, "status", timeout=2):
                        raise ValueError("concurrent desktop status missing")
                with socket.create_connection((address, int(port)), timeout=5) as conn:
                    chunk = control(conn, key, "follow", 0)
                if len(chunk) <= 24:
                    raise ValueError("empty live journal")
                offset = int.from_bytes(chunk[:8], "big") + len(chunk) - 24
                with socket.create_connection((address, int(port)), timeout=5) as conn:
                    following = control(conn, key, "follow", offset, chunk[8:24])
                if int.from_bytes(following[:8], "big") != offset or following[8:24] != chunk[8:24]:
                    raise ValueError("journal cursor lost on reconnection")
                # The network owner must serve management while other clients
                # copy and transmit journal data from the active desktop.
                with ThreadPoolExecutor(max_workers=3) as clients:
                    snapshots = [clients.submit(request, "log") for _ in range(2)]
                    live_status = clients.submit(request, "status")
                    if b"network-owner=running" not in live_status.result():
                        raise ValueError("status unavailable during journal reads")
                    if not all(snapshot.result() for snapshot in snapshots):
                        raise ValueError("empty concurrent desktop journal")
                exercise_desktop_interleavings((address, int(port)), key, qmp, directory,
                                               stress_seed if stress_seed is not None else int.from_bytes(os.urandom(4), "big"))
                with hold_foreground_cpu(qmp, proc):
                    stalled_status = request("status").decode().strip()
                    inventory = request("devices").decode()
                    if not any(line.startswith("pci ") and " class=02" in line for line in inventory.splitlines()):
                        raise ValueError("remote inventory missing PCI network controller")
                    (directory/"devices.txt").write_text(inventory)
                    if "foreground=" not in stalled_status or not request("log"):
                        raise ValueError("management failed with the foreground CPU stopped")
                    if request("reboot") != b"reboot\n":
                        raise ValueError("desktop reboot rejected while foreground was stopped")
                    outcome["stalled_foreground_status"] = stalled_status
                proc.wait(timeout=max(1, deadline-time.monotonic()))
                if proc.returncode != 0:
                    raise ValueError("guest failed during reboot")
                text = chronology.read()
                outcome["desktop_reboot"] = True
            else:
                keys = ('ctrl', 'alt', 'delete')
                for down, group in ((True,keys),(False,reversed(keys))):
                    qmp.call('input-send-event', {'events': [
                        {'type':'key','data':{'down':down,'key':{'type':'qcode','data':key}}}
                        for key in group]})
                text = await_stage(lambda text: 'system-shutdown completed' in text)
            validate_shutdown(text)
            if intel:
                outcome['intel'] = igd.verify(text, qualification=False)
                v.dma_environment()
                # Release and validate the host GPU before publishing the root.
                assignment.close()
            if os.environ.get('ALUMINOS_VFIO_WIFI', '0') == '1':
                if 'AluminOS: Wi-Fi shutdown master-disabled=true reset=Ok(())' not in text:
                    raise RuntimeError('Physical Wi-Fi shutdown was not verified')
                outcome['wifi_shutdown'] = True
            v.validate_diagnostic(text, v.diagnostic_request(), directory/'https')
            if usb_input.enabled() and not usb_input.controllers_stopped(text):
                raise RuntimeError("USB controller shutdown was not verified")
            if usb_input.enabled():outcome['usb_service']=usb_input.verify_service(text,http=application=='browser')
            if not verify_control:
                qmp.call('quit'); proc.wait(timeout=10)
            qmp.close(); qmp = None
        if diagnostic == 'audio':
            subprocess.run([sys.executable, root/'scripts/test-audio-capture.py', directory/'virtio-audio.wav'], check=True)
        if diagnostic == 'derpbird-engine' or diagnostic in BROWSER_AUDIO_DIAGNOSTICS:
            import array
            import wave
            with wave.open(str(directory/'virtio-audio.wav')) as capture:
                if (capture.getnchannels(), capture.getsampwidth(), capture.getframerate()) != (2, 2, 48000):
                    raise ValueError('Native playback capture format mismatch')
                samples = array.array('h', capture.readframes(capture.getnframes()))
            if sys.byteorder != 'little': samples.byteswap()
            left, right = samples[::2], samples[1::2]
            if diagnostic == 'derpbird-engine':
                from system_interaction import verify_movie_audio
                outcome['derpbird_movie_audio'] = verify_movie_audio(left, right)
            else:
                outcome['browser_audio'] = usb_input.verify_virtio_audio_cycles(text, left, right, mixed=diagnostic == 'audio-controls')
        verify_block(directory, diagnostic)
        outcome['usb_audio']=usb_input.verify_audio(directory)
        outcome['usb_storage']=usb_input.verify_storage(directory)
        outcome['nvme']=nvme_fixture.verify(directory, (directory/'serial.log').read_text())
        if not boot_media and volume is not None:
            if diagnostic == 'derpbird-engine':
                volume.verify(directory)
                from browser_volume import debug
                path = f'/home/browser/Downloads/derpbird-{nonce}.txt'
                payload = debug(directory/'root-after.raw', 'cat '+path)
                if payload != ('DerpBird download '+nonce+'\n').encode():
                    raise ValueError('Downloaded fixture on ext4 differs from the HTTPS response')
                outcome['derpbird_download'] = {'path':path,'bytes':len(payload)}
                volume.commit()
            else:
                finish_desktop_volume(volume, directory, offline)
            outcome['root_verified'] = True
        outcome.update(success=True, shutdown=True)
        if not boot_media and read_diagnostic: outcome['ext4_smp_clients_verified'] = True
    except Exception as error:
        outcome['error'] = str(error)
        crash_summary = {}
        if qmp is not None:
            try:
                with (directory/'qmp.jsonl').open('a') as diagnostic_log:
                    qmp.log = diagnostic_log
                    if proc is not None and proc.poll() is None:
                        crash_summary = _capture_timeout_crash_evidence(root, config, directory, qmp, qmp_path)
                        if crash_summary.get('first_fatal'):
                            print(f"QMP FIRST_FATAL:\n{crash_summary['first_fatal']}", file=sys.stderr, flush=True)
                        if crash_summary.get('symbolized_lines'):
                            print("QMP CRASH BACKTRACE:\n" + '\n'.join(crash_summary['symbolized_lines'][:16]), file=sys.stderr, flush=True)
                    devices = qmp.call('x-query-virtio')
                    state = {'devices':devices, 'status':qmp.call('query-status'),
                             'details':[qmp.call('x-query-virtio-status', {'path':device['path']}) for device in devices]}
                    state['input_queues'] = [
                        dict(path=device['path'], queue=queue,
                             state=qmp.call('x-query-virtio-queue-status', {'path':device['path'], 'queue':queue}))
                        for device in devices if device['name']=='virtio-input' for queue in (0,1)]
                    (directory/'virtio-state.json').write_text(json.dumps(state, indent=2)+'\n')
            except Exception as diagnostic_error:
                (directory/'virtio-state-error.txt').write_text(str(diagnostic_error)+'\n')
        elif proc is not None and proc.poll() is None:
            crash_summary = _capture_timeout_crash_evidence(root, config, directory, None, qmp_path)
            if crash_summary.get('first_fatal'):
                print(f"QMP FIRST_FATAL:\n{crash_summary['first_fatal']}", file=sys.stderr, flush=True)
            if crash_summary.get('symbolized_lines'):
                print("QMP CRASH BACKTRACE:\n" + '\n'.join(crash_summary['symbolized_lines'][:16]), file=sys.stderr, flush=True)
        failure_payload = {'error':str(error),'qemu_returncode':None if proc is None else proc.poll()}
        if crash_summary:
            failure_payload['crash_evidence'] = crash_summary
        (directory/'failure-state.json').write_text(json.dumps(failure_payload, indent=2)+'\n')
        raise
    finally:
        if qmp is not None: qmp.close()
        for child in (proc, fixture):
            if child is not None and child.poll() is None:
                child.terminate()
                try: child.wait(timeout=5)
                except subprocess.TimeoutExpired: child.kill(); child.wait()
        finish_run(directory, assignment, outcome, interactive, intel)


def finish_run(directory, assignment, outcome, interactive, intel):
    try:
        assignment.close()
    except Exception as error:
        outcome.update(success=False, recovery_error=str(error))
        raise
    finally:
        if interactive:
            (directory/'esp/journal-key').unlink(missing_ok=True)
        (directory/'esp/wifi-profile').unlink(missing_ok=True)
        try:
            nvme_fixture.close(directory)
        finally:
            (directory/'outcome.json').write_text(json.dumps(outcome, indent=2)+'\n')
        if os.geteuid() == 0 and not intel:
            subprocess.run(['chmod', '-R', 'a+rX', str(directory)], check=False)
