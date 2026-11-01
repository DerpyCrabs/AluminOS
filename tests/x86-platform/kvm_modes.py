"""Authenticate a build-only shell image for the isolated mind mode replay."""
import hashlib
import importlib.util
import json
import re
from pathlib import Path
import shutil
import ssl
import struct
import subprocess
import time

_policy_spec=importlib.util.spec_from_file_location("kvm_clock_policy",Path(__file__).with_name("clock_policy.py"))
clock_policy=importlib.util.module_from_spec(_policy_spec);_policy_spec.loader.exec_module(clock_policy)

ROOT = Path(__file__).resolve().parents[2]
BUNDLE_MANIFEST = '2a5db285a31d70b6b43a8e9c47dce6c0eb4980d2a94c35379c355d64c53b4cdd'
spec = importlib.util.spec_from_file_location('platform_x86', ROOT/'tests/desktop-ux/x86.py')
x86 = importlib.util.module_from_spec(spec)
spec.loader.exec_module(x86)


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def scanout(data):
    """Pinned QEMU's P6 exporter writes zero-padded RGB24 rows at odd widths.

    Preserve the original file; normalize only the demonstrated exact 4-byte
    row envelope. Callers must authenticate the input-fixed emulator first.
    """
    parts = data.split(b'\n', 3)
    if len(parts) != 4 or parts[0] != b'P6' or parts[2] != b'255':
        raise ValueError('complete P6 RGB24 scanout required')
    if not re.fullmatch(rb'[1-9][0-9]* [1-9][0-9]*', parts[1]):
        raise ValueError('invalid scanout extent')
    width, height = map(int, parts[1].split())
    row = width*3
    payload = parts[3]
    if len(payload) == row*height:
        return width, height, payload
    stride = (row+3)//4*4
    if stride == row or len(payload) != stride*height:
        raise ValueError('incomplete or unexpected scanout row envelope')
    if any(payload[y*stride+row:(y+1)*stride] != bytes(stride-row) for y in range(height)):
        raise ValueError('nonzero scanout padding')
    return width, height, b''.join(payload[y*stride:y*stride+row] for y in range(height))


def verify_image(image):
    image = Path(image).resolve()
    manifest = json.loads((image/'image.json').read_text())
    actual = set()
    for path in image.rglob('*'):
        if path.is_symlink() or not (path.is_dir() or path.is_file()):
            raise ValueError('nonregular image entry')
        if path.is_file() and path != image/'image.json':
            name = path.relative_to(image).as_posix()
            actual.add(name)
            if manifest['files'].get(name) != sha(path):
                raise ValueError('image bytes changed: '+name)
    if actual != set(manifest['files']):
        raise ValueError('image file set differs')
    fat_files = {p.relative_to(image/'fat').as_posix() for p in (image/'fat').rglob('*') if p.is_file()}
    if fat_files != {'kernel', 'limine.conf', 'launch-contract', 'EFI/BOOT/BOOTX64.EFI',
                     'boot-time', 'https-root.der', 'https-nonce', 'browser-resources.tar'}:
        raise ValueError('closed browser FAT file set required')
    clock_policy.select(image)
    if (image/'fat/https-root.der').read_bytes() != (image/'https/https-root.der').read_bytes():
        raise ValueError('guest TLS root differs')
    if (image/'fat/https-nonce').read_bytes() != (image/'https/https-nonce').read_bytes():
        raise ValueError('guest TLS nonce differs')
    return manifest


def freeze(invocation, destination):
    """Package already built bytes; executes neither compiler nor guest."""
    invocation, destination = Path(invocation).resolve(), Path(destination).resolve()
    fats = list((invocation/'build').glob('x86_64/browser-gpu/fat'))
    if len(fats) != 1:
        raise ValueError('one build-only x86 browser-gpu FAT required')
    for source in (fats[0], fats[0].parent/'https'):
        if source.is_symlink() or any(p.is_symlink() for p in source.rglob('*')):
            raise ValueError('nonregular build input')
    destination.mkdir(parents=True, exist_ok=False)
    shutil.copytree(fats[0], destination/'fat')
    shutil.copytree(fats[0].parent/'https', destination/'https')
    for name in ('source-manifest.json', 'provenance.txt', 'requested-command.json'):
        shutil.copyfile(invocation/name, destination/name)
    shutil.copyfile(fats[0].parent/'build-command.txt', destination/'build-command.txt')
    manifest = {'source_invocation': str(invocation), 'files': {
        p.relative_to(destination).as_posix(): sha(p)
        for p in sorted(destination.rglob('*')) if p.is_file()}}
    (destination/'image.json').write_text(json.dumps(manifest, indent=2)+'\n')
    verify_image(destination)


def prepare(image, out, bundle, width=1024, height=768):
    return _prepare(image,out,bundle,width,height,False)


def prepare_workspace(image,out,bundle):
    return _prepare(image,out,bundle,1024,768,True)


def _prepare(image, out, bundle, width, height, workspace_gate):
    x86.require_mind_lane()
    image, out, bundle = map(lambda p: Path(p).resolve(), (image, out, bundle))
    manifest = verify_image(image)
    policy=clock_policy.select(image)
    if policy['kind'].startswith('fresh') and not workspace_gate:
        raise ValueError('fresh clock requires the selected workspace observation gate')
    # The bundle verifier checks every loader, library, ROM and firmware byte.
    if sha(bundle/'manifest.json') != BUNDLE_MANIFEST:
        raise ValueError('accepted mind loader/library closure required')
    prefix = x86.command_prefix(bundle)
    pins = x86._provision.pins(ROOT)
    if sha(bundle/'bin/qemu-system-x86_64') != pins['qemu_x86_desktop_input_binary']:
        raise ValueError('input-qualified QEMU required')
    for name in ('server.pem', 'ca.pem'):
        cert = ssl._ssl._test_decode_cert(str(image/'https'/name))
        if not ssl.cert_time_to_seconds(cert['notBefore']) <= time.time() < ssl.cert_time_to_seconds(cert['notAfter']):
            raise ValueError('replay certificate outside validity')
    shutil.copytree(image/'fat', out/'fat')
    shutil.copytree(image/'https', out/'https')
    stamp_mono_ns=time.monotonic_ns()
    stamp_real_ns=time.time_ns()
    fresh = stamp_real_ns//1_000_000_000
    clock = out/'fat/boot-time'
    original = clock.read_bytes()
    clock.chmod(0o600)
    clock.write_bytes(struct.pack('<Q', fresh))
    clock.chmod(0o444)
    shutil.copyfile(bundle/'firmware/VARS.fd', out/'VARS.fd')
    (out/'VARS.fd').chmod(0o600)
    helper = ROOT/'board/qemu-q35/spcr.py'
    subprocess.run(['python3', '-B', str(helper), str(out)], check=True, env=x86.environment())
    args = x86.build_command(bundle, out, out/'fat', width, height)
    # BrowserGpu has no sound device. Keep the exact remaining admitted topology.
    for key, value in (('-audiodev', f'wav,id=audio0,path={out}/audio.wav'),
                       ('-device', 'virtio-sound-pci,streams=1,audiodev=audio0,disable-legacy=on,disable-modern=off')):
        index = args.index(value)
        if args[index-1] != key:
            raise ValueError('unexpected sound option')
        del args[index-1:index+1]
    for key in ('-qmp', '-vnc'):
        index = args.index(key)
        del args[index:index+2]
    x86.record(out/'kvm-inputs.json', {'image': manifest, 'image_root':str(image),'clock_policy':policy, 'image_manifest_sha256': sha(image/'image.json'),
        'bundle_manifest_sha256': sha(bundle/'manifest.json'), 'loader_prefix': prefix,
        'cpu': x86.KVM_CPU, 'uart_helper_sha256': sha(helper),
        'initial_gpu_preference': [width, height],
        'clock': {'original': int.from_bytes(original, 'little'), 'fresh': fresh, 'stamp_realtime_ns':stamp_real_ns,'stamp_monotonic_ns':stamp_mono_ns,'only_changed_image_file': 'boot-time'},
        'adapter_sha256': sha(__file__), 'qemu_adapter_sha256': sha(ROOT/'tests/desktop-ux/x86.py')})
    executed = out/'executed-kvm'
    executed.mkdir()
    for source in (Path(__file__), ROOT/'tests/desktop-ux/x86.py', ROOT/'tests/desktop-ux/provision_x86.py', helper):
        shutil.copyfile(source, executed/source.name)
    x86.record(executed/'manifest.json', {p.name: sha(p) for p in executed.iterdir()})
    return args, x86.environment()


if __name__ == '__main__':
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('invocation', type=Path)
    parser.add_argument('destination', type=Path)
    options = parser.parse_args()
    freeze(options.invocation, options.destination)
