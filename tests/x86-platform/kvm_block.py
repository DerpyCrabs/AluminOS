"""Build-only packages and isolated mind/KVM disposable virtio-block gates."""
import argparse
import importlib.util
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time

spec = importlib.util.spec_from_file_location('block_kvm_inputs', Path(__file__).with_name('kvm_modes.py'))
inputs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(inputs)
ROOT = inputs.ROOT
CASES = ('block', 'block-ro', 'block-short-used', 'block-bad-used-id', 'block-timeout')
DEVICE = 'virtio-blk-pci,drive=native_block,disable-legacy=on,disable-modern=off,serial=aluminos-block-test,romfile='
SOURCES = {
    'toolchains/firmware/evidence/binding-source/OvmfPkg/VirtioBlkDxe/VirtioBlk.c': '08502d1e84b1d786a9e38e231c3dfd1044e48eb6c548a63eff2d7ad4cc904b06',
    'toolchains/firmware/arm/qemu-evidence/source/hw/block/virtio-blk.c': '9a772b903cca961b780ca1da49a990dc6b55651900606b5a7abf7fb6ba1ecc9a',
}


def initial_bytes():
    return bytes(((i//512)*29+(i%512)*7+13)%251 for i in range(65536))


def verify_disk(data, case):
    if case not in CASES:raise ValueError('unknown block case')
    expected = bytearray(initial_bytes())
    if case == 'block':
        expected[17*512:18*512] = bytes((i*13+109)%256 for i in range(512))
    if data != expected:
        raise ValueError('whole disposable disk differs from expected sector changes')


def classify(serial, case):
    if re.search(r'TEST FAIL|BLOCK FAIL|panicked|VERIFICATION FAILED', serial):
        raise ValueError('guest failure')
    lines = [line for line in serial.splitlines() if line.startswith(('AluminOS: BLOCK ', 'AluminOS: TEST '))]
    expected = ['AluminOS: BLOCK handoff initial-status=0 reset-readback=0 boot1001=unclaimed']
    readonly = case != 'block'
    expected += [f'AluminOS: BLOCK geometry sectors=128 bytes=512 readonly={str(readonly).lower()}']
    if case in ('block', 'block-ro'):
        expected += ['AluminOS: BLOCK read lba=0 bytes=512 pattern=verified',
                     'AluminOS: BLOCK read lba=127 bytes=512 pattern=verified',
                     'AluminOS: BLOCK bounds end=rejected overflow=rejected']
        if readonly:
            expected += ['AluminOS: BLOCK readonly write=rejected before-submit']
        else:
            expected += ['AluminOS: BLOCK write lba=17 submitted=512 busy=preserved completed=512',
                         'AluminOS: BLOCK reread lba=17 bytes=512 pattern=verified']
    else:
        if case not in CASES:
            raise ValueError('unknown block case')
        kind = case.removeprefix('block-')
        actual, observed, error = {'short-used':(513,512,'Device'), 'bad-used-id':(0,1,'Device'), 'timeout':(1,0,'Timeout')}[kind]
        count = re.fullmatch(rf'AluminOS: BLOCK injected-observation kind={kind} actual={actual} observed={observed} count=([0-9]+)', lines[2] if len(lines)>2 else '')
        frames = re.fullmatch(r'AluminOS: BLOCK quarantine frames-before=([0-9]+) frames-after=\1 retained=true', lines[4] if len(lines)>4 else '')
        if not count or not 1 <= int(count[1]) <= 100000 or not frames or int(frames[1]) == 0:
            raise ValueError('missing actual observation or retained frames')
        expected += [count[0], f'AluminOS: BLOCK rejected error={error} sticky=true', frames[0]]
    expected += ['AluminOS: BLOCK PASS', 'AluminOS: TEST PASS']
    if lines != expected:
        raise ValueError('missing/duplicate/out-of-order block evidence')


def freeze(invocation, destination, case, code):
    if case not in CASES:
        raise ValueError('explicit block case required')
    invocation, destination = Path(invocation).resolve(), Path(destination).resolve()
    fat = invocation/'build/x86_64'/case/'fat'
    code = Path(code).resolve()
    contract = dict(line.split('=',1) for line in (fat/'launch-contract').read_text().splitlines() if '=' in line)
    if inputs.sha(code) != contract['ovmf-code-sha256']:
        raise ValueError('original pinned block firmware required')
    for path in fat.rglob('*'):
        if path.is_symlink():raise ValueError('nonregular build input')
    destination.mkdir(parents=True, exist_ok=False)
    shutil.copytree(fat, destination/'fat')
    (destination/'firmware').mkdir()
    shutil.copyfile(code, destination/'firmware/CODE.fd')
    (destination/'firmware/CODE.fd').chmod(0o444)
    for name in ('source-manifest.json', 'provenance.txt', 'requested-command.json'):
        shutil.copyfile(invocation/name, destination/name)
    shutil.copyfile(fat.parent/'build-command.txt', destination/'build-command.txt')
    for name, expected in SOURCES.items():
        source = invocation/'source'/name
        if source.is_symlink() or inputs.sha(source) != expected:
            raise ValueError('block handoff source differs')
        target = destination/'handoff'/name
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, target)
    manifest = {'case':case, 'source_invocation':str(invocation), 'firmware_code_source':str(code), 'files':{
        p.relative_to(destination).as_posix():inputs.sha(p) for p in sorted(destination.rglob('*')) if p.is_file()}}
    inputs.x86.record(destination/'image.json', manifest)
    verify_image(destination)


def verify_image(image):
    image = Path(image).resolve()
    manifest = json.loads((image/'image.json').read_text())
    case = manifest['case']
    if case not in CASES:raise ValueError('unknown block image')
    actual = set()
    for p in image.rglob('*'):
        if p.is_symlink() or not (p.is_file() or p.is_dir()):raise ValueError('nonregular block package')
        if p.is_file() and p != image/'image.json':
            name = p.relative_to(image).as_posix();actual.add(name)
            if manifest['files'].get(name) != inputs.sha(p):raise ValueError('block image bytes differ')
    if actual != set(manifest['files']):raise ValueError('block image file set differs')
    if {p.relative_to(image/'fat').as_posix() for p in (image/'fat').rglob('*') if p.is_file()} != {'kernel','limine.conf','launch-contract','EFI/BOOT/BOOTX64.EFI'}:
        raise ValueError('closed block FAT required')
    if (image/'fat/launch-contract').read_bytes() != (ROOT/f'board/qemu-q35/{case}-launch-contract.txt').read_bytes():
        raise ValueError('block contract differs')
    contract = dict(line.split('=',1) for line in (image/'fat/launch-contract').read_text().splitlines() if '=' in line)
    if inputs.sha(image/'firmware/CODE.fd') != contract['ovmf-code-sha256']:
        raise ValueError('block package firmware differs')
    for name, expected in SOURCES.items():
        if inputs.sha(image/'handoff'/name) != expected:raise ValueError('block reset premise differs')
    return manifest


def run(image, bundle, out):
    inputs.x86.require_mind_lane()
    image, bundle, out = map(lambda p:Path(p).resolve(), (image,bundle,out))
    if not any(out.is_relative_to(ROOT/name) for name in ('target','artifacts')):
        raise ValueError('ignored owned output required')
    manifest = verify_image(image);case = manifest['case']
    if inputs.sha(bundle/'manifest.json') != inputs.BUNDLE_MANIFEST:
        raise ValueError('accepted mind loader/library closure required')
    prefix = inputs.x86.command_prefix(bundle)
    contract = dict(line.split('=',1) for line in (image/'fat/launch-contract').read_text().splitlines() if '=' in line)
    if inputs.sha(bundle/'firmware/VARS.fd') != contract['ovmf-pristine-vars-sha256']:
        raise ValueError('block firmware differs from handoff premise')
    out.mkdir(parents=True, exist_ok=False)
    shutil.copytree(image/'fat',out/'fat')
    shutil.copyfile(image/'firmware/CODE.fd',out/'CODE.fd');(out/'CODE.fd').chmod(0o444)
    shutil.copyfile(bundle/'firmware/VARS.fd',out/'VARS.fd');(out/'VARS.fd').chmod(0o600)
    disk = out/'block-test.raw'
    with disk.open('xb') as file:file.write(initial_bytes())
    identity = (disk.stat().st_dev,disk.stat().st_ino)
    helper = ROOT/'board/qemu-q35/spcr.py'
    subprocess.run(['python3','-B',str(helper),str(out)],check=True,env=inputs.x86.environment())
    result = {'case':case, 'passed':False, 'image_manifest_sha256':inputs.sha(image/'image.json'),
        'bundle_manifest_sha256':inputs.sha(bundle/'manifest.json'), 'disk_initial_sha256':inputs.sha(disk),
        'image':manifest, 'cpu':inputs.x86.KVM_CPU, 'accelerator':'kvm',
        'runtime_difference_from_historical_contract':{'qemu_sha256':inputs.sha(bundle/'bin/qemu-system-x86_64'),
            'historic_qemu_sha256':contract['qemu-sha256'], 'historic_accelerator':'tcg',
            'policy':'accepted native input-fixed QEMU/loader closure; same explicit block topology and pinned reset premises'},
        'injection_scope':'negative cases modify guest observations after actual DMA; not a QEMU corruption claim'}
    inputs.x86.record(out/'inputs.json',result)
    executed=out/'executed';executed.mkdir()
    for source in (Path(__file__),Path(inputs.__file__),ROOT/'tests/desktop-ux/x86.py',ROOT/'tests/desktop-ux/provision_x86.py',helper):
        shutil.copyfile(source,executed/source.name)
    inputs.x86.record(executed/'manifest.json',{p.name:inputs.sha(p) for p in executed.iterdir()})
    process=qmp=None
    try:
        with tempfile.TemporaryDirectory(prefix='aluminos-block-') as sockets:
            path=Path(sockets)/'qmp'
            args=prefix+['-machine','pc-q35-8.2,acpi=on','-accel','kvm','-cpu',inputs.x86.KVM_CPU,
                '-device','isa-debug-exit,iobase=0xf4,iosize=0x04','-m','512M','-smp','1','-display','none','-monitor','none','-nic','none','-no-reboot','-S',
                '-drive',f'if=pflash,format=raw,readonly=on,file={out}/CODE.fd',
                '-drive',f'if=pflash,format=raw,file={out}/VARS.fd','-drive',f'if=none,id=esp,format=raw,readonly=on,file=fat:ro:{out}/fat',
                '-device','virtio-blk-pci,drive=esp','-drive',f'if=none,id=native_block,format=raw,cache=directsync,aio=threads,readonly={"off" if case=="block" else "on"},file={disk}',
                '-device',DEVICE,'-L',str(bundle/'roms'),'-qmp',f'unix:{path},server=on,wait=off']+(out/'uart.args').read_text().splitlines()
            inputs.x86.record(out/'argv.json',args)
            with (out/'serial.log').open('wb') as serial,(out/'stderr.log').open('wb') as error:
                process=subprocess.Popen(args,cwd=out,env=inputs.x86.environment(),stdout=serial,stderr=error,start_new_session=True)
                inputs.x86.record(out/'process.json',{'pid':process.pid,'start_ticks':Path(f'/proc/{process.pid}/stat').read_text().split()[21]})
                deadline=time.monotonic()+15
                while not path.exists():
                    if process.poll() is not None or time.monotonic()>deadline:raise RuntimeError('owned block QEMU startup failed')
                    time.sleep(.02)
                qmp=inputs.x86.Qmp(path,out/'qmp.jsonl')
                kvm=qmp.call('query-kvm')
                if kvm != {'enabled':True,'present':True}:raise ValueError('actual enabled mind KVM required')
                inputs.x86.record(out/'qmp-preflight.json',{'kvm':kvm,'cpus':qmp.call('query-cpus-fast'),'pci':qmp.call('query-pci')})
                qmp.call('cont')
                code=process.wait(timeout=120)
            if code!=33:raise ValueError('block guest exit differs from expected debug-exit33')
            classify((out/'serial.log').read_text(errors='replace'),case)
            if disk.is_symlink() or identity!=(disk.stat().st_dev,disk.stat().st_ino):raise ValueError('test disk identity changed')
            verify_disk(disk.read_bytes(),case)
            for name,digest in manifest['files'].items():
                if name.startswith('fat/') and inputs.sha(out/name)!=digest:raise ValueError('read-only boot image changed')
            if inputs.sha(out/'CODE.fd') != contract['ovmf-code-sha256']:raise ValueError('read-only firmware changed')
            result.update(passed=True,exit_code=code,disk_final_sha256=inputs.sha(disk),whole_disk_verified=True,changed_sectors=1 if case=='block' else 0)
    except BaseException as error:
        result['passed']=False
        result['error']=str(error)
        raise
    finally:
        if qmp is not None:qmp.close()
        if process is not None and process.poll() is None:
            process.terminate()
            try:process.wait(timeout=5)
            except subprocess.TimeoutExpired:process.kill();process.wait()
            result['forced_termination']=True
        result['owned_process_gone']=process is None or not Path(f'/proc/{process.pid}').exists()
        inputs.x86.record(out/'result.json',result)


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__);sub=parser.add_subparsers(dest='action',required=True)
    pack=sub.add_parser('freeze');pack.add_argument('case',choices=CASES);pack.add_argument('invocation',type=Path);pack.add_argument('destination',type=Path);pack.add_argument('--code',type=Path,required=True)
    gate=sub.add_parser('run');gate.add_argument('image',type=Path);gate.add_argument('bundle',type=Path);gate.add_argument('output',type=Path)
    options=parser.parse_args()
    if options.action=='freeze':freeze(options.invocation,options.destination,options.case,options.code)
    else:run(options.image,options.bundle,options.output)
