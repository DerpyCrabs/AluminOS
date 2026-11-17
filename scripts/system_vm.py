"""Virtual-device backend for the shared machine runner.

Consumes the published system and the same persistent-root transaction used by
VFIO. It never builds a workload-specific kernel or publishes failed state.
"""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
import usb_input
import nvme_fixture


def vfio_helpers(root):
    spec = importlib.util.spec_from_file_location('system_devices', root/'scripts/vfio-gpu.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def pinned_inputs(root):
    pins = dict(line.split('=', 1) for line in (root/'xtask/dependencies.txt').read_text().splitlines() if '=' in line)
    home = Path.home()
    inputs = {
        'qemu': (home/'qemu-arm-net/build/qemu-system-aarch64', 'qemu_arm_network_binary'),
        'slirp': (home/'qemu-arm-net/sysroot/usr/lib/aarch64-linux-gnu/libslirp.so.0.4.0', 'qemu_arm_network_slirp'),
        'code': (root/'toolchains/firmware/arm/evidence/artifacts/AAVMF_CODE.no-net.fd', 'AAVMF_CODE.no-net.fd'),
        'vars': (root/'toolchains/firmware/arm/evidence/artifacts/AAVMF_VARS.no-net.fd', 'AAVMF_VARS.no-net.fd'),
        'rom': (root/'toolchains/firmware/arm/qemu-evidence/vgabios-ramfb.bin', 'qemu_arm_ramfb_rom'),
    }
    for path, key in inputs.values():
        with path.open('rb') as stream:
            if hashlib.file_digest(stream, 'sha256').hexdigest() != pins[key]:
                raise ValueError('VM input checksum mismatch: '+str(path))
    if not os.access('/dev/kvm', os.R_OK | os.W_OK):
        raise ValueError('KVM access is required for native virtual-device testing')
    return {name: path for name, (path, _) in inputs.items()}


def check_guest(serial, returncode=None, fixture_returncode=None):
    for line in serial.splitlines():
        if any(marker in line for marker in ('AluminOS: TEST FAIL', 'PANIC', 'VERIFICATION FAILED:')):
            raise RuntimeError('guest failure: '+line)
    if returncode is not None: raise RuntimeError('VM exited before validation')
    if fixture_returncode is not None: raise RuntimeError('HTTPS fixture exited')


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
    if 'AluminOS: TEST FAIL' in serial or 'PANIC' in serial:
        raise ValueError('guest failed during shutdown')


def run(root, config, application, timeout):
    if not 1 <= timeout <= 300: raise ValueError('timeout must be 1..300 seconds')
    inputs = pinned_inputs(root)
    v = vfio_helpers(root)
    deployment = root/'target/system'/config['name']
    published = deployment/'fat'
    receipt = json.loads((deployment/'build.json').read_text())
    if receipt.get('hardware') != config:
        raise ValueError('published image hardware differs from selected machine')
    actual = {}
    for path in published.rglob('*'):
        if path.is_file():
            with path.open('rb') as stream: actual[str(path.relative_to(published))] = hashlib.file_digest(stream, 'sha256').hexdigest()
    if actual != receipt['files']: raise ValueError('published image differs from its build receipt')
    directory = root/'target/xtask/logs'/f'run-{time.time_ns()}-{os.getpid()}'
    directory.mkdir(parents=True)
    print('Invocation: '+str(directory), flush=True)
    outcome = dict(success=False, machine=config, application=application, kernel_sha256=actual['kernel'])
    proc = fixture = qmp = None
    try:
        esp = directory/'esp'
        subprocess.run(['cp', '-a', '--reflink=auto', str(published)+'/.', str(esp)], check=True)
        for path in esp.rglob('*'):
            if path.is_file(): path.chmod(path.stat().st_mode | 0o200)
        fixture_dir = directory/'https'
        subprocess.run([sys.executable, str(root/'xtask/https_fixture.py'), 'prepare', str(fixture_dir)], check=True)
        for name in ('https-root.der', 'https-nonce'): shutil.copyfile(fixture_dir/name, esp/name)
        (esp/'boot-time').write_bytes(int(time.time()).to_bytes(8, 'little'))
        v.stage_application_request(esp, application)
        v.stage_browser_url(esp, 'https://aluminos.test/system-runner')
        read_diagnostic = os.environ.get('ALUMINOS_EXT4_READ_DIAGNOSTIC', '0') == '1'
        if read_diagnostic:
            from ext4_read_diagnostic import stage_request
            stage_request(esp)
        usb_input.stage_network_selection(esp)
        nvme_fixture.stage_request(esp)
        volume = v.SystemVolume(root, published, directory, read_diagnostic=read_diagnostic)
        volume.prepare_boot(esp, directory, boot_arch='BOOTAA64.EFI')
        shutil.copyfile(inputs['vars'], directory/'VARS.fd')
        (directory/'roms').mkdir()
        shutil.copyfile(inputs['rom'], directory/'roms/vgabios-ramfb.bin')
        fixture_log = (directory/'https.log').open('w')
        fixture = subprocess.Popen([sys.executable, str(root/'xtask/https_fixture.py'), 'serve_browser', str(fixture_dir)], stdout=fixture_log, stderr=subprocess.STDOUT)
        qmp_path = directory/'qmp.sock'
        args = [str(inputs['qemu']), '-machine', 'virt-8.2,gic-version=3,acpi=on,secure=off,virtualization=off',
                '-accel', 'kvm', '-cpu', 'host', '-m', '8192M', '-smp', '4',
                '-display', 'none', '-serial', 'stdio', '-monitor', 'none', '-nic', 'none',
                '-no-reboot', '-L', str(directory/'roms'),
                '-drive', f'if=pflash,format=raw,readonly=on,file={inputs["code"]}',
                '-drive', f'if=pflash,format=raw,file={directory}/VARS.fd',
                '-device', 'virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off,xres=1024,yres=768',
                *nvme_fixture.arguments(directory), *usb_input.arguments(), *usb_input.storage_arguments(directory), *usb_input.audio_arguments(directory),
                '-netdev', 'user,id=net0', '-device', 'virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=',
                *volume.arguments(), '-qmp', f'unix:{qmp_path},server=on,wait=off']
        (directory/'command.json').write_text(json.dumps(args, indent=2)+'\n')
        env = dict(os.environ, LD_LIBRARY_PATH=str(inputs['slirp'].parent))
        if usb_input.audio_enabled():
            import audio_capture_timing
            env=audio_capture_timing.environment(directory,env)
        with (directory/'serial.log').open('w') as serial, (directory/'qemu.stderr.log').open('w') as errors, (directory/'qmp.jsonl').open('w') as qmp_log:
            deadline = time.monotonic()+timeout
            proc = subprocess.Popen(args, cwd=directory, env=env, stdin=subprocess.DEVNULL, stdout=serial, stderr=errors)
            chronology = v.SerialChronology(directory)
            def progress():
                text = chronology.read()
                check_guest(text, proc.poll(), fixture.poll())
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
            startup = await_stage(lambda text: 'shell-start status=0' in text)
            if nvme_fixture.enabled():
                await_stage(nvme_fixture.probe_ready)
            engine = (root/'toolchains/cxx/current/source.lock').read_text().split()[2].rsplit('/', 1)[1]
            if f'current-browser engine={engine} ' not in startup:
                raise ValueError('guest did not confirm the current engine revision')
            outcome['engine_revision'] = engine
            (directory/'input-devices.json').write_text(json.dumps(qmp.call('query-mice'), indent=2)+'\n')
            sys.path.insert(0, str(root/"tests/desktop-ux"))
            from oracle import parse_ppm
            from system_interaction import exercise
            def capture():
                path = directory/'desktop.ppm'
                qmp.call('screendump', {'filename': str(path)})
                return parse_ppm(path.read_bytes())
            if usb_input.enabled():
                usb_input.exercise_storage(qmp, progress, deadline, directory)
                usb_input.hotplug(qmp, progress, deadline, directory)
                outcome['usb_hotplug_verified'] = True
                outcome['usb_network_reconnect'] = usb_input.network_reconnect(qmp,progress,deadline,directory)
                outcome['usb_pen'] = usb_input.verify_pen(qmp,directory,deadline,progress)
                outcome['usb_leds'] = usb_input.verify_leds(qmp, directory, deadline, progress)
            outcome['interaction'] = exercise(qmp, capture, directory,
                (fixture_dir/'https-nonce').read_text().strip(), deadline, progress)
            if usb_input.enabled(): outcome['usb_typing'] = usb_input.type_text(qmp, directory, (fixture_dir/'https-nonce').read_text().strip(), deadline, progress, capture)
            if usb_input.enabled():
                outcome['usb_composite'] = usb_input.exercise_composite(qmp, progress, deadline, directory)
                outcome['usb_scroll'] = (usb_input.verify_scroll(qmp, capture, directory, deadline, progress)
                    if usb_input.pointer_model()!='usb-wacom-tablet' else {'supported':False,'reason':'QEMU PenPartner vendor reports contain no wheel'})
            # The pinned QEMU exports PPM; the validated RGB captures above
            # are the authoritative scanout artifacts.
            usb_input.exercise_audio(progress,directory,deadline)
            usb_input.prepare_storage_shutdown(qmp,progress,deadline,directory)
            keys = ('ctrl', 'alt', 'delete')
            for down, group in ((True,keys),(False,reversed(keys))):
                qmp.call('input-send-event', {'events': [
                    {'type':'key','data':{'down':down,'key':{'type':'qcode','data':key}}}
                    for key in group]})
            text = await_stage(lambda text: 'system-shutdown completed' in text)
            validate_shutdown(text)
            if usb_input.enabled() and not usb_input.controllers_stopped(text):
                raise RuntimeError("USB controller shutdown was not verified")
            if usb_input.enabled():outcome['usb_service']=usb_input.verify_service(text,http=application=='browser')
            qmp.call('quit'); proc.wait(timeout=10)
            qmp.close(); qmp = None
        outcome['usb_audio']=usb_input.verify_audio(directory)
        outcome['usb_storage']=usb_input.verify_storage(directory)
        outcome['nvme']=nvme_fixture.verify(directory, (directory/'serial.log').read_text())
        volume.verify(directory)
        volume.commit()
        outcome.update(success=True, shutdown=True, root_verified=True)
        if read_diagnostic: outcome['ext4_smp_clients_verified'] = True
    except Exception as error:
        outcome['error'] = str(error)
        if qmp is not None:
            try:
                with (directory/'qmp.jsonl').open('a') as diagnostic_log:
                    qmp.log = diagnostic_log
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
        (directory/'failure-state.json').write_text(json.dumps({'error':str(error),'qemu_returncode':None if proc is None else proc.poll()}, indent=2)+'\n')
        raise
    finally:
        if qmp is not None: qmp.close()
        for child in (proc, fixture):
            if child is not None and child.poll() is None:
                child.terminate()
                try: child.wait(timeout=5)
                except subprocess.TimeoutExpired: child.kill(); child.wait()
        nvme_fixture.close(directory)
        (directory/'outcome.json').write_text(json.dumps(outcome, indent=2)+'\n')
