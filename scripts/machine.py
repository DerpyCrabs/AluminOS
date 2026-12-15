#!/usr/bin/env python3
"""Shared system build and publication for the selected hardware configuration."""
import argparse
import hashlib
import json
import os
import platform
import shutil
from pathlib import Path
from runtime_diagnostics import BROWSER_DIAGNOSTICS, NVIDIA_DIAGNOSTICS
import subprocess
import sys
import time
from build_stage import content_digest, stage
from machine_config import configuration, NVIDIA_GPU, NVIDIA_AUDIO

ROOT = Path(__file__).resolve().parents[1]
MACHINE = os.environ.get('ALUMINOS_MACHINE', 'mind')

def system_path():
    return ROOT/'target/system'/MACHINE


def run(argv, env=None):
    lines=[]
    with subprocess.Popen(argv,cwd=ROOT,env=env,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True) as child:
        for line in child.stdout:
            print(line,end='',flush=True);lines.append(line)
        if child.wait():raise subprocess.CalledProcessError(child.returncode,argv)
    return ''.join(lines)

def digest_tree(directory):
    # Reuse file contents across FAT renames and publications. Metadata is local
    # build state (as with Cargo/Ninja), while the published manifest stays SHA256.
    cache_path=system_path()/'content-digests.json'
    cache=json.loads(cache_path.read_text()) if cache_path.exists() else {}
    before=len(cache)
    result={str(p.relative_to(directory)):content_digest(p,cache)
            for p in sorted(directory.rglob('*')) if p.is_file()}
    if len(cache)!=before:write_json(cache_path,cache)
    return result

KERNEL_SOURCE_ROOTS = (
    'kernel',
    'drivers',
    'services',
    'arch',
    'personality',
    'ui',
    'toolchains/mesa',
    'toolchains/cxx/current',
    'toolchains/sdl',
    'apps',
    'board',
    'Cargo.toml',
    'Cargo.lock',
)
SOURCE_IGNORE_PARTS = {'.git', 'target', '__pycache__'}


def kernel_source_digest(root=None, cache_path=None):
    root = Path(root or ROOT)
    cache_file = Path(cache_path) if cache_path is not None else None
    cache = json.loads(cache_file.read_text()) if cache_file and cache_file.exists() else {}
    before = len(cache)
    hasher = hashlib.sha256()
    for rel_root in KERNEL_SOURCE_ROOTS:
        entry = root / rel_root
        if entry.is_file():
            digest = content_digest(entry, cache)
            hasher.update(f'{rel_root}\0{digest}\n'.encode())
        elif entry.is_dir():
            for path in sorted(entry.rglob('*')):
                if not path.is_file():
                    continue
                rel = path.relative_to(root)
                if any(part in SOURCE_IGNORE_PARTS for part in rel.parts) or path.suffix == '.pyc':
                    continue
                digest = content_digest(path, cache)
                hasher.update(f'{rel}\0{digest}\n'.encode())
    if cache_file is not None and len(cache) != before:
        write_json(cache_file, cache)
    return hasher.hexdigest()


def verify_fresh_published_image(root, machine):
    if os.environ.get('ALUMINOS_ALLOW_STALE_IMAGE') == '1':
        return
    system_dir = Path(root) / 'target/system' / machine
    receipt_path = system_dir / 'build.json'
    if not receipt_path.exists():
        raise ValueError(
            f"missing published build receipt for {machine} ({receipt_path}); "
            f"run 'scripts/remote.sh build --machine {machine}' first"
        )
    receipt = json.loads(receipt_path.read_text())
    recorded = receipt.get('source_digest')
    if not isinstance(recorded, str) or not recorded:
        raise ValueError(
            f"published system image for {machine} lacks source_digest; "
            f"run 'scripts/remote.sh build --machine {machine}' first"
        )
    current = kernel_source_digest(root, system_dir / 'source-digests.json')
    if current != recorded:
        raise ValueError(
            f"published system image for {machine} is stale relative to current source tree "
            f"(built={recorded[:12]}, current={current[:12]}); "
            f"run 'scripts/remote.sh build --machine {machine}' first"
        )


def write_json(path,value):
    path.parent.mkdir(parents=True,exist_ok=True)
    pending=path.with_suffix('.pending')
    pending.write_text(json.dumps(value,indent=2)+'\n');pending.replace(path)

def build():
    config = configuration(MACHINE)
    if config['arch'] != platform.machine():
        raise ValueError('system builds require a runner with the selected native CPU architecture')
    os.environ.update(ALUMINOS_MACHINE=MACHINE, ALUMINOS_ARCH=config['arch'])
    cache=system_path()/'stages'
    cxx=ROOT/'toolchains/cxx'
    sdk=ROOT/'target/current-sdk'
    sdk_sources=[cxx/name for name in (
        'artifacts.lock','native-artifacts.lock','native.sh','native-prepare.py',
        'runtime.sh','runtime-prepare.py','current/bootstrap_sdk.py',
        'current/sdk_dependencies.py','current/host-sources.lock',
        'current/dependencies.lock','current/target.py')]
    # Recipes outside current/ also contain SDK patches and compiler drivers.
    sdk_sources += [p for p in cxx.iterdir()
                    if p.name not in ('current','__pycache__') and p not in sdk_sources]
    sdk_sources += [ROOT/'personality/libc/include', ROOT/'personality/libc/sysdeps',
                    ROOT/'personality/libc/patches']
    sdk_command=['python3','toolchains/cxx/current/bootstrap_sdk.py']
    def sdk_artifacts(_):
        # The stream stage owns libc.a. Updating it must not invalidate the
        # independent LLVM/ICU/dependency bootstrap on the next build.
        public=[p for p in (sdk/'sysroots').rglob('*') if p.is_file() and p.name!='libc.a']
        return [sdk/'bootstrap-runtime.complete',sdk/'host',sdk/'host-browser',sdk/'link-driver',*public]
    stage(cache/'sdk.json', sdk_sources,
          lambda: run(sdk_command) and 'ready',
          sdk_artifacts, dependency=dict(command=sdk_command, arch=config['arch']))
    sys.path.insert(0,str(cxx/'current'))
    from mlibc_bulk_read import ensure_sdk
    ensure_sdk(sdk)
    application_command=['python3','toolchains/cxx/current/rebuild-engine.py','--desktop']
    def applications():
        output=run(application_command)
        return next(line for line in reversed(output.splitlines()) if '/manifest.json@' in line)
    selector=stage(cache/'applications.json',
        [cxx,ROOT/'toolchains/sdl',ROOT/'toolchains/git',ROOT/'toolchains/ext4/filesystem_program.c',ROOT/'toolchains/vkquake',ROOT/'apps/camera',ROOT/'personality/sdl/camera-v1.h',
         *sorted((ROOT/'personality/sdl').glob('SDL_aluminos*')),ROOT/'personality/sdl/window-v1.h',
         ROOT/'personality/libc/patches/sdl-aluminos.patch',
         ROOT/'personality/libc/bridge',ROOT/'personality/libc/runtime/bridge',
         ROOT/'personality/libc/include',ROOT/'personality/libc/sysdeps',
         ROOT/'personality/libc/browser/include',
         ROOT/'personality/browser-shell',ROOT/'scripts/build_stage.py'],
        applications,lambda value: [Path(value.rsplit('@',1)[0]).parent],
        dependency=dict(command=application_command, arch=config['arch'],
            sdk=hashlib.sha256((cache/'sdk.json').read_bytes()).hexdigest(),
            streams=hashlib.sha256((sdk/'build/mlibc-stream.json').read_bytes()).hexdigest()),
        # Freezing admits the built closure for the kernel; it does not produce
        # C++ archives. Its own stage tracks these consumer-only recipes.
        ignored_sources=[cxx/'current/freeze.py',cxx/'current/test_freeze.py'])
    environment=dict(os.environ)
    # Private component interfaces; users select the machine, not its parts.
    environment.update(ALUMINOS_CURRENT_ENGINE=selector)
    source_digest = kernel_source_digest(ROOT, system_path()/'source-digests.json')
    output=run(['cargo','+nightly-2026-10-26','xtask','build','--machine',MACHINE],environment)
    fat=Path(next(line.removeprefix('FAT directory: ') for line in reversed(output.splitlines()) if line.startswith('FAT directory: ')))
    receipt=dict(fat=str(fat),files=digest_tree(fat),engine=selector,hardware=config,source_digest=source_digest)
    write_json(system_path()/'build.json',receipt)
    publish_build(fat,receipt)

def publish_build(fat,receipt):
    # Same-filesystem rename: no network relay or second FAT payload copy.
    stage=system_path()/('incoming-'+str(time.time_ns()))
    stage.mkdir(parents=True)
    fat.rename(stage/'fat')
    write_json(stage/'build.json',receipt)
    publish(stage)


def publish(stage):
    stage=stage.resolve();destination=system_path();destination.mkdir(parents=True,exist_ok=True)
    receipt=json.loads((stage/'build.json').read_text())
    if digest_tree(stage/'fat')!=receipt['files']:raise ValueError('incomplete transferred machine image')
    current=destination/'fat'
    if current.is_dir() and digest_tree(current)==receipt['files']:
        # Keep the authenticated receipt but do not retain a duplicate image.
        write_json(destination/'build.json',receipt)
        shutil.rmtree(stage)
        print('System image unchanged: '+str(current),flush=True)
        return
    generation=destination/'generations'/str(time.time_ns())
    generation.parent.mkdir(parents=True,exist_ok=True)
    stage.rename(generation)
    if current.exists() and not current.is_symlink():
        current.rename(destination/'generations'/('previous-'+str(time.time_ns())))
    link=destination/'fat.pending';link.unlink(missing_ok=True)
    link.symlink_to(generation/'fat',target_is_directory=True);link.replace(current)
    write_json(destination/'build.json',receipt)
    print('Published system image: '+str(current),flush=True)

def nvidia_attached(pci=Path('/sys/bus/pci/devices')):
    # A partial group or a relocated card must reach VFIO preflight, which
    # diagnoses the mismatch. Only absence selects the virtual display.
    if (pci / NVIDIA_GPU).exists() or (pci / NVIDIA_AUDIO).exists():
        return True
    return any((dev / 'vendor').read_text().strip() == '0x10de'
               and (dev / 'device').read_text().strip() == '0x2531'
               for dev in pci.iterdir())

def run_system(config, application, timeout, usb_ethernet=None, gpu=None, journal_peer=None, boot_media=None, stress_seed=None):
    diagnostic = os.environ.get('ALUMINOS_DIAGNOSTIC')
    if gpu is None and config['graphics'] == 'nvidia' and application == 'browser':
        physical = (usb_ethernet or diagnostic in NVIDIA_DIAGNOSTICS
                    or any(value not in ('', '0') for key, value in os.environ.items()
                           if key != 'ALUMINOS_VFIO_ESP' and key.startswith(('ALUMINOS_VFIO_', 'ALUMINOS_USB_', 'ALUMINOS_NVME', 'ALUMINOS_INTEL_GPU'))))
        if not physical and not nvidia_attached():
            gpu = 'virtio'
            print('A2000 absent; using the virtual display', flush=True)
    if diagnostic is not None and (application != 'browser' or diagnostic not in BROWSER_DIAGNOSTICS):
        raise ValueError('unknown runtime diagnostic for application')
    if diagnostic in NVIDIA_DIAGNOSTICS and (gpu or config["graphics"]) != "nvidia":
        raise ValueError(f"{diagnostic} requires the NVIDIA passthrough device")
    if diagnostic in ("display", "gpu", "audio", "browser-audio", "audio-controls", "desktop-media", "speedometer", "deadline-trace") and (gpu or config["graphics"]) != "virtio":
        raise ValueError(f"{diagnostic} requires the virtual device configuration")
    if diagnostic == 'ext4-namespace' and 'ALUMINOS_NAMESPACE_STEP' not in os.environ:
        import tempfile
        runs = ROOT/'target/xtask/logs'
        runs.mkdir(parents=True, exist_ok=True)
        fixture = tempfile.mkdtemp(prefix='namespace-', dir=runs)
        try:
            os.environ['ALUMINOS_NAMESPACE_DISK'] = fixture
            for step in ('create', 'reopen'):
                os.environ['ALUMINOS_NAMESPACE_STEP'] = step
                run_system(config, application, timeout, usb_ethernet, gpu, journal_peer, boot_media, stress_seed)
        finally:
            os.environ.pop('ALUMINOS_NAMESPACE_STEP', None)
            os.environ.pop('ALUMINOS_NAMESPACE_DISK', None)
        return
    usb_image = boot_media == Path("image")
    if usb_image and application != "browser":
        raise ValueError("USB image workflow requires browser")
    if boot_media and not usb_image:
        if application not in ("browser","boot-network") or gpu != "virtio" or config["arch"] != "x86_64" or usb_ethernet:
            raise ValueError("physical boot media verification requires virtual Q35")
        if not os.access(boot_media, os.R_OK) and os.geteuid() != 0:
            subprocess.run(['sudo', '-n', sys.executable, __file__, 'run', '--machine', config['name'],
                '--application', application, '--gpu', gpu, '--boot-media', str(boot_media),
                '--timeout', str(timeout)], check=True)
            return
        from system_vm import run as run_virtual
        return run_virtual(ROOT, config, application, timeout, boot_media=boot_media)
    if application in ("boot-network","boot-reboot","boot-recovery","boot-watchdog") and not journal_peer: raise ValueError("boot-network requires --journal-peer IPv4:port")
    if stress_seed is not None and (application != "browser" or not journal_peer or (gpu or config["graphics"]) != "virtio"):
        raise ValueError("--stress-seed requires the virtual desktop and a journal peer")
    if journal_peer and application not in ("boot-network","boot-reboot","boot-recovery","boot-watchdog") and application != "browser": raise ValueError("journal peer requires boot-network")
    if application in ("boot-console", "boot-network", "boot-reboot", "boot-recovery", "boot-watchdog") and (config["arch"] != "x86_64" or gpu != "virtio"):
        raise ValueError("boot-console requires x86 Q35 with --gpu virtio")
    if application in ('boot-network', 'boot-reboot') and usb_ethernet == 'hub':
        if os.geteuid() != 0:
            subprocess.run(['sudo', '-n', sys.executable, __file__, 'run', '--machine', config['name'],
                '--application', application, '--gpu', 'virtio', '--usb-hub', '--journal-peer', journal_peer,
                '--timeout', str(timeout)], check=True)
            return
        from system_vm import run as run_virtual
        return run_virtual(ROOT, config, application, timeout, journal_peer, physical_hub=True)
    if usb_ethernet and (config["graphics"] != "nvidia" or application != "browser"):
        raise ValueError("physical USB Ethernet requires the passthrough browser runner")
    import intel_gpu_fixture
    if intel_gpu_fixture.enabled() and (config['arch']!='x86_64' or application not in ('browser','vkquake','intel-offscreen')):
        raise ValueError('Intel physical qualification requires an x86_64 runner')
    if application=='intel-offscreen' and not intel_gpu_fixture.enabled():
        raise ValueError('Intel offscreen requires an admitted Intel GPU')
    session = os.environ.get('ALUMINOS_VM_INTERACTIVE', '0')
    if session != '0' and gpu == 'intel':
        if (not intel_gpu_fixture.enabled() or application != 'browser' or diagnostic
                or usb_ethernet or boot_media or not journal_peer or not journal_peer.startswith('127.0.0.1:')):
            raise ValueError('interactive Intel desktop requires loopback control and no extra fixtures')
        verify_fresh_published_image(ROOT, config['name'])
        if os.geteuid() != 0:
            env_vars = ['ALUMINOS_INTEL_GPU=1',
                        'ALUMINOS_VM_INTERACTIVE=' + session,
                        'ALUMINOS_VM_MEMORY_MIB=' + os.environ.get('ALUMINOS_VM_MEMORY_MIB', '8192')]
            host_input = os.environ.get('ALUMINOS_VM_HOST_INPUT', '0')
            if host_input != '0':
                env_vars.append('ALUMINOS_VM_HOST_INPUT=' + host_input)
            root_snapshot = os.environ.get('ALUMINOS_VM_ROOT_SNAPSHOT', '')
            if root_snapshot:
                env_vars.append('ALUMINOS_VM_ROOT_SNAPSHOT=' + root_snapshot)
            command = ['sudo', '-n', 'env', *env_vars,
                       sys.executable, '-B', __file__, 'run', '--machine', config['name'],
                       '--application', application, '--gpu', gpu, '--timeout', str(timeout),
                       '--journal-peer', journal_peer]
            subprocess.run(command, check=True)
            return
        from system_vm import run as run_virtual
        return run_virtual(ROOT, config, application, timeout, journal_peer, intel=True)
    if (gpu or config['graphics']) == 'virtio':
        if usb_ethernet: raise ValueError('USB Ethernet passthrough requires the physical-device runner')
        verify_fresh_published_image(ROOT, config['name'])
        if os.environ.get('ALUMINOS_VFIO_WIFI', '0') == '1' and os.geteuid() != 0:
            env_args = ['ALUMINOS_VFIO_WIFI=1']
            for key in ('ALUMINOS_WIFI_PROFILE', 'ALUMINOS_DIAGNOSTIC'):
                if os.environ.get(key):
                    env_args.append(f'{key}={os.environ[key]}')
            cmd = ['sudo', '-n', 'env', *env_args, sys.executable, __file__, 'run',
                   '--machine', config['name'], '--application', application, '--gpu', 'virtio',
                   '--timeout', str(timeout)]
            if journal_peer:
                cmd += ['--journal-peer', journal_peer]
            subprocess.run(cmd, check=True)
            return
        from system_vm import run as run_virtual
        return run_virtual(ROOT, config, application, timeout, journal_peer, usb_image=usb_image, stress_seed=stress_seed)
    verify_fresh_published_image(ROOT, config['name'])
    command = ['sudo', '-n', 'systemd-inhibit', '--what=sleep', '--mode=block',
               '--why=AluminOS system verification', sys.executable, str(ROOT/'scripts/vfio-gpu.py'),
               '--seconds', str(timeout), '--esp', str(system_path()/'fat')]
    if journal_peer: command += ["--journal-peer", journal_peer]
    if usb_image: command.append("--usb-root")
    if usb_ethernet == "hub": command.append("--usb-hub")
    elif usb_ethernet: command += ["--usb-ethernet", usb_ethernet]
    from usb_input import enabled as usb_enabled
    if usb_enabled():
        from usb_input import pointer_model,hub_depth,storage_enabled,storage_cancel_enabled,storage_model,usb_speed,network_mode,controller_count
        pointer_model() # Validate before entering the privileged runner.
        command[2:2] = ['env', 'ALUMINOS_USB_COMPOSITE='+os.environ.get('ALUMINOS_USB_COMPOSITE','0'), 'ALUMINOS_USB_INPUT=1','ALUMINOS_USB_CONTROLLERS='+str(controller_count()),'ALUMINOS_USB_NETWORK_MODE='+network_mode(),'ALUMINOS_USB_AUDIO='+os.environ.get('ALUMINOS_USB_AUDIO','0'),'ALUMINOS_USB_SPEED='+usb_speed(),'ALUMINOS_USB_NETWORK='+os.environ.get('ALUMINOS_USB_NETWORK','0'), 'ALUMINOS_USB_POINTER='+os.environ.get('ALUMINOS_USB_POINTER','mouse'),'ALUMINOS_USB_HUBS='+str(hub_depth()),'ALUMINOS_USB_STORAGE='+str(int(storage_enabled())),'ALUMINOS_USB_STORAGE_CANCEL='+str(int(storage_cancel_enabled())),'ALUMINOS_USB_STORAGE_MODEL='+storage_model().removeprefix('usb-')]
    import nvme_fixture
    nvme_fixture.enabled()  # Validate runtime selection before privilege transition.
    if command[2]!='env': command.insert(2,'env')
    command.insert(3,'ALUMINOS_NVME='+os.environ.get('ALUMINOS_NVME','0'))
    if diagnostic is not None: command.insert(3, 'ALUMINOS_DIAGNOSTIC='+diagnostic)
    command.insert(4,'ALUMINOS_INTEL_GPU='+os.environ.get('ALUMINOS_INTEL_GPU','0'))
    if os.environ.get('ALUMINOS_VFIO_LPSS_I2C', '0') == '1':
        command.insert(5, 'ALUMINOS_VFIO_LPSS_I2C=1')
    if os.environ.get('ALUMINOS_QEMU_PINNING'): command += ['--pinning', os.environ['ALUMINOS_QEMU_PINNING']]
    if os.environ.get('ALUMINOS_EXT4_READ_DIAGNOSTIC', '0') == '1': command.append('--ext4-read-diagnostic')
    if application == 'vkquake':
        command += ['--game-assets', str(ROOT/'target/vkquake-port/id1'),
                    '--game-vsync', os.environ.get('ALUMINOS_VKQUAKE_VSYNC', '1'),
                    '--game-gpu-timing', os.environ.get('ALUMINOS_VKQUAKE_GPU_TIMING', '0')]
        if os.environ.get('ALUMINOS_VKQUAKE_OBSERVE', '0') == '1': command.append('--game-observe')
    elif application=='intel-offscreen':
        command.append('--intel-offscreen')
        if os.environ.get('ALUMINOS_VFIO_CYCLES'):command += ['--cycles',os.environ['ALUMINOS_VFIO_CYCLES']]
    else:
        command.append('--browser')
        for suffix, option in [('PROFILE','--browser-profile'), ('VIDEO','--browser-video'),
                              ('SCROLL','--browser-scroll'), ('ANIMATION','--browser-animation'),
                              ('WINDOWS','--browser-windows')]:
            value = os.environ.get('ALUMINOS_VFIO_BROWSER_'+suffix, '0')
            if value not in ('0', '1'): raise ValueError('invalid browser '+suffix.lower())
            if value == '1': command.append(option)
        observation = os.environ.get('ALUMINOS_VFIO_BROWSER_OBSERVE', '0')
        if observation not in ('0', '1', 'audio', 'interactive'): raise ValueError('invalid browser observation')
        if observation != '0':
            command.append('--browser-observe')
            if observation != '1': command.append(observation)
        for variable, option in [('ALUMINOS_VFIO_OBSERVATION_VIDEO','--observation-video'),
                                 ('ALUMINOS_VFIO_CYCLES','--cycles'),
                                 ('ALUMINOS_VFIO_VIDEO_STABILITY','--video-stability'),
                                 ('ALUMINOS_VFIO_DRAG_SECONDS','--drag-seconds')]:
            if os.environ.get(variable): command += [option, os.environ[variable]]
    subprocess.run(command, cwd=ROOT, check=True)


if __name__=='__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=('build', 'publish', 'run', 'check-fresh'))
    parser.add_argument('directory', nargs='?', type=Path)
    parser.add_argument('--machine', required=True)
    parser.add_argument('--application', default='browser', choices=('browser', 'vkquake','intel-offscreen','boot-console','boot-network','boot-reboot','boot-recovery','boot-watchdog'))
    parser.add_argument('--gpu', choices=('virtio','nvidia','intel'))
    usb = parser.add_mutually_exclusive_group()
    parser.add_argument('--journal-peer')
    parser.add_argument('--stress-seed', type=int)
    parser.add_argument('--boot-media', type=Path)
    usb.add_argument('--usb-ethernet')
    usb.add_argument('--usb-hub', dest='usb_ethernet', action='store_const', const='hub')
    parser.add_argument('--timeout', type=int, default=120)
    args = parser.parse_args()
    MACHINE = args.machine
    config = configuration(MACHINE)
    os.environ.update(ALUMINOS_MACHINE=MACHINE, ALUMINOS_ARCH=config['arch'])
    if args.action == 'build': build()
    elif args.action == 'publish':
        if args.directory is None: parser.error('publish requires a staged directory')
        publish(args.directory)
    elif args.action == 'check-fresh':
        verify_fresh_published_image(ROOT, config['name'])
    else:
        run_system(config, args.application, args.timeout, args.usb_ethernet, args.gpu, args.journal_peer, args.boot_media, args.stress_seed)
