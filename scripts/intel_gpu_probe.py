#!/usr/bin/env python3
"""Bounded whole-IGD Linux qualification through the shared runner, no OS driver port."""
import argparse
from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

ROOT=Path(__file__).resolve().parents[1]
DEVICE='0000:00:02.0'
PCI=Path('/sys/bus/pci/devices')/DEVICE
VBT=Path('/sys/kernel/debug/dri')/DEVICE/'i915_vbt'
HOLD=Path('/run/aluminos-intel-hold.json')
BACKLIGHT=Path('/sys/class/backlight/intel_backlight/brightness')
SUPPORTED_IGDS = {
    '0x7d51': ('i915', 'gdm.service', bytes.fromhex('8680517d')),
    '0xb080': ('xe', 'sddm.service', bytes.fromhex('868080b0')),
}

def host_igd_profile():
    dev_id = (PCI/'device').read_text().strip()
    if dev_id not in SUPPORTED_IGDS:
        raise ValueError(f'unsupported Intel GPU PCI ID: {dev_id}')
    host_driver, dm_service, config_id = SUPPORTED_IGDS[dev_id]
    return dev_id, host_driver, dm_service, config_id

def held_directory():
    if not HOLD.exists():return None
    receipt=json.loads(HOLD.read_text())
    directory=Path(receipt['directory']).resolve()
    if receipt.get('device')!=DEVICE or not directory.is_relative_to(ROOT/'target/xtask/logs'):
        raise ValueError('invalid Intel hold receipt')
    state=json.loads((directory/'host-before.json').read_text())
    if state.get('device')!=DEVICE or not (state.get('retain_vfio') or state.get('release_pending')):
        raise ValueError('incomplete Intel hold receipt')
    return directory

def run(*args,**kwargs):
    return subprocess.run(list(map(str,args)),check=True,**kwargs)

def digest(path):
    with Path(path).open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()

def write_json(path,value):
    temporary=path.with_suffix('.pending');temporary.write_text(json.dumps(value,indent=2)+'\n');temporary.replace(path)

def validate_serial(serial,guest=True):
    devices=re.findall(r'^IGD DEVICE vendor=8086 device=(?:7d51|b080) type=1 name=(.+)$',serial,re.M)
    if len(devices)!=1:raise ValueError('missing unique physical Intel Vulkan device')
    expected=[f'IGD FILL cycle={i} bytes=1048576 pattern={p} verified=1' for i,p in enumerate(('12345678','a5c39e17','deadbeef'))]
    markers=expected+['IGD GPU PASS operations=3 bytes=3145728']
    if guest:markers+=['IGD GUEST status=0','IGD POWEROFF']
    previous=-1
    lines=serial.splitlines()
    for marker in markers:
        positions=[i for i,line in enumerate(lines) if line==marker]
        if len(positions)!=1 or positions[0]<=previous:raise ValueError('missing or unordered GPU evidence: '+marker)
        previous=positions[0]
    if guest and 'reboot: Power down' not in serial:raise ValueError('guest did not power off normally')
    if re.search(r'GPU HANG|GPU wedged|Resetting.*(chip|engine)|DMAR:.*fault',serial,re.I):raise ValueError('GPU/DMA fault in guest')
    return dict(vulkan_device=devices[0],operations=3,verified_bytes=3145728,shutdown=guest)

def submission_arguments(mode):
    if mode=='guc':return ''
    if mode=='execlists':return ' i915.enable_guc=0'
    raise ValueError('unknown Intel submission mode')

def prepare_probe(directory):
    probe=directory/'gpu-probe'
    run('cc','-std=c11','-O2','-Wall','-Wextra','-Werror',ROOT/'scripts/native/intel_gpu_probe.c','-lvulkan','-o',probe)
    return probe

def probe_host(directory):
    _, host_driver, _, _ = host_igd_profile()
    if driver() != host_driver:
        raise ValueError(f'host Vulkan qualification requires {host_driver} ownership')
    probe = directory/'gpu-probe'
    with (directory/'host-gpu.log').open('w') as output:
        run(probe, env=dict(os.environ,VK_DRIVER_FILES='/usr/share/vulkan/icd.d/intel_icd.json'),
            stdout=output, stderr=subprocess.STDOUT, timeout=30)
    return validate_serial((directory/'host-gpu.log').read_text(), guest=False)


def image_prepare(directory):
    modules=Path('/usr/lib/modules')/os.uname().release
    for name in ('virtio_pci','virtio_blk','ext4'):
        if subprocess.check_output(['modprobe','--show-depends',name],text=True).strip()!='builtin '+name:
            raise ValueError('direct-boot kernel lacks builtin '+name)
    probe=prepare_probe(directory)
    inputs={}
    with tempfile.TemporaryDirectory(prefix='root-',dir=directory) as temporary:
        root=Path(temporary);copied=set()
        for name in ('usr/bin','usr/lib','etc','dev','proc','sys','run','tmp','root'):(root/name).mkdir(parents=True,exist_ok=True)
        for name,target in (('bin','usr/bin'),('sbin','usr/bin'),('lib','usr/lib'),('lib64','usr/lib'),('usr/lib64','lib')):(root/name).symlink_to(target)
        def copy(source):
            source=Path(source)
            if source in copied:return
            dest=root/source.relative_to('/');dest.parent.mkdir(parents=True,exist_ok=True)
            shutil.copyfile(source,dest);dest.chmod(source.stat().st_mode&0o777);copied.add(source);inputs[str(source)]=digest(source)
        def binary(source):
            copy(source)
            result=subprocess.run(['ldd',str(source)],capture_output=True,text=True,check=True)
            if 'not found' in result.stdout:raise ValueError(result.stdout)
            for line in result.stdout.splitlines():
                match=re.search(r'(?:=>\s+)?(/\S+)\s+\(',line)
                if match:copy(Path(match[1]))
        for name in ('bash','mount','modprobe','sleep','sync','cat','mkdir','dmesg','poweroff','env','timeout'):
            binary(Path(shutil.which(name) or '/missing'))
        (root/'usr/bin/sh').symlink_to('bash')
        binary(probe);shutil.copyfile(probe,root/'usr/bin/gpu-probe');(root/'usr/bin/gpu-probe').chmod(0o755)
        icd=Path('/usr/share/vulkan/icd.d/intel_icd.json');copy(icd)
        library=json.loads(icd.read_text())['ICD']['library_path']
        binary(Path(library) if library.startswith('/') else Path('/usr/lib')/library)
        for line in subprocess.check_output(['modprobe','--show-depends','i915'],text=True).splitlines():
            if line.startswith('insmod '):copy(Path(line.split()[1]))
        for source in modules.glob('modules.*'):
            if source.is_file():copy(source)
        for source in Path('/usr/lib/firmware/i915').rglob('*'):
            if source.is_file():copy(source)
        (root/'init').write_text('''#!/bin/sh
export PATH=/usr/bin
mount -t proc proc /proc
mount -t sysfs sysfs /sys
mount -t devtmpfs devtmpfs /dev
mount -t tmpfs tmpfs /run
mount -t tmpfs tmpfs /tmp
export XDG_RUNTIME_DIR=/run VK_DRIVER_FILES=/usr/share/vulkan/icd.d/intel_icd.json
modprobe i915
sleep 2
mount -t debugfs debugfs /sys/kernel/debug
for connector in /sys/class/drm/card*-*; do
    [ -f "$connector/status" ] || continue
    echo "IGD CONNECTOR ${connector##*/} status=$(cat "$connector/status") enabled=$(cat "$connector/enabled")"
    cat "$connector/modes"
done
for card in /sys/kernel/debug/dri/[0-9]*; do
    case ${card##*/} in *[!0-9]*) continue ;; esac
    [ -e "/sys/class/drm/card${card##*/}" ] || continue
    for report in state i915_display_info i915_power_domain_info i915_ddb_info; do
        [ -r "$card/$report" ] || continue
        echo "IGD DISPLAY $report"
        cat "$card/$report"
    done
    /usr/bin/gpu-probe --display-registers "/sys/class/drm/card${card##*/}/device/resource0"
    crc="$card/crtc-0/crc"
    if [ -w "$crc/control" ]; then
        for source in plane1 pipe; do
            if echo "$source" > "$crc/control"; then
                echo "IGD CRC source=$source"
                timeout 2 bash -c 'cat "$1" | { for i in 1 2 3; do IFS= read -r sample || exit 1; echo "$sample"; done; }' sh "$crc/data"
                echo "IGD CRC read-status=$?"
                echo none > "$crc/control"
            fi
        done
    fi
done
dmesg
/usr/bin/gpu-probe
status=$?
echo "IGD GUEST status=$status"
sync
mount -o remount,ro / || exit 1
echo 'IGD POWEROFF'
poweroff -f -f
''');(root/'init').chmod(0o755)
        image=directory/'root.raw'
        with image.open('xb') as f:f.truncate(1024**3)
        with (directory/'image-build.log').open('w') as log:
            run('mke2fs','-F','-t','ext4','-b4096','-I256','-E','lazy_itable_init=0,lazy_journal_init=0,root_owner=0:0','-d',root,image,stdout=log,stderr=subprocess.STDOUT)
            run('debugfs','-w',image,input='cd /dev\nmknod console c 5 1\nmknod null c 1 3\n',text=True,stdout=log,stderr=subprocess.STDOUT)
    kernel=directory/'vmlinuz';shutil.copyfile(modules/'vmlinuz',kernel)
    manifest=dict(kernel=str(kernel),kernel_sha256=digest(kernel),root=str(image),root_sha256=digest(image),inputs=inputs,kernel_release=os.uname().release)
    write_json(directory/'image.json',manifest)
    return manifest

def syswrite(path,value):
    # Keep a potentially stuck kernel unbind outside the recovery coordinator.
    run(sys.executable,'-c','from pathlib import Path;import sys;Path(sys.argv[1]).write_text(sys.argv[2])',path,value,timeout=20)

def active(service):
    return subprocess.run(['systemctl','is-active','--quiet',service]).returncode==0

def driver():
    link=PCI/'driver';return link.resolve().name if link.exists() else None

def validate_dma(state):
    if state['default_domain'] not in ('identity','DMA','DMA-FQ') or state['noiommu']!='disabled' or state['unsafe_interrupts']!='N' or not state['iommu']:
        raise ValueError('unsafe or missing IOMMU: '+str(state))

def check_live_identity(device):
    # sysfs vendor/device attributes survive a failed FLR. Read the actual
    # configuration header before granting a new VM ownership.
    _, _, _, expected_id = host_igd_profile()
    with (device/'config').open('rb', buffering=0) as config:
        identity = config.read(4)
    if identity != expected_id:
        raise ValueError(f'Intel PCI configuration unavailable or mismatched: {identity.hex()}')

def inspect(*, releasing=False):
    held=held_directory()
    if held and json.loads((held/'host-before.json').read_text()).get('release_pending'):
        raise ValueError('Intel release pending; retry explicit release before launching a VM')
    group=PCI/'iommu_group'
    dev_id, host_driver, dm_service, _ = host_igd_profile()
    if not releasing:check_live_identity(PCI)
    backlight = int(BACKLIGHT.read_text().strip()) if BACKLIGHT.is_file() else None
    state=dict(device=DEVICE,vendor=(PCI/'vendor').read_text().strip(),id=dev_id,
               host_driver=host_driver,dm_service=dm_service,backlight=backlight,
               group=str(group.resolve()),members=sorted(p.name for p in (group/'devices').iterdir()),driver=driver(),
               reset=(PCI/'reset_method').read_text().split(),override=(PCI/'driver_override').read_text().strip(),gdm=active(dm_service))
    expected='vfio-pci' if held else host_driver
    if state['vendor']!='0x8086' or state['id'] not in SUPPORTED_IGDS or state['members']!=[DEVICE] or 'flr' not in state['reset'] or state['driver']!=expected:
        raise ValueError('unexpected host IGD ownership/isolation: '+str(state))
    if (PCI/'sriov_numvfs').read_text().strip()!='0':raise ValueError('active virtual functions')
    if state['override'] not in (('vfio-pci',) if held else ('','(null)')):raise ValueError('existing driver override')
    if held and state['gdm']:raise ValueError('display manager active during Intel hold')
    state['retain_vfio']=bool(held)
    if subprocess.run(['pgrep','-x','qemu-system-x86'],stdout=subprocess.DEVNULL).returncode==0:raise ValueError('another QEMU exists')
    # This is the host driver's DEFAULT domain, not the domain VFIO attaches.
    # Intel graphics may use identity on the host; VFIO's type1 container still
    # requires translated mappings. Never enable unsafe/no-IOMMU assignment.
    import gzip
    unsafe=Path('/sys/module/vfio/parameters/enable_unsafe_noiommu_mode')
    if unsafe.exists():noiommu='disabled' if unsafe.read_text().strip()=='N' else 'enabled'
    else:
        config=gzip.decompress(Path('/proc/config.gz').read_bytes()).decode()
        noiommu='disabled' if '# CONFIG_VFIO_NOIOMMU is not set' in config.splitlines() else 'unknown'
    unsafe_irq = Path('/sys/module/vfio_iommu_type1/parameters/allow_unsafe_interrupts')
    if not unsafe_irq.exists():
        run('modprobe', 'vfio_iommu_type1')
    state['dma']=dict(default_domain=(group/'type').read_text().strip(),noiommu=noiommu,
        unsafe_interrupts=unsafe_irq.read_text().strip(),
        iommu=str((PCI/'iommu').resolve(strict=True)))
    validate_dma(state['dma'])
    return state

def recover(directory):
    # Independent guard and normal cleanup serialize, and restoration is idempotent.
    with (directory/'recovery.lock').open('w') as lock:
        fcntl.flock(lock,fcntl.LOCK_EX)
        state=json.loads((directory/'host-before.json').read_text())
        host_driver=state.get('host_driver','i915')
        dm_service=state.get('dm_service','gdm.service')
        pidfile=directory/'qemu-owner.json'
        if pidfile.exists():
            owner=json.loads(pidfile.read_text());stat=Path(f'/proc/{owner["pid"]}/stat')
            if stat.exists() and stat.read_text().split()[21]==owner['start']:
                os.kill(owner['pid'],signal.SIGTERM)
                for _ in range(100):
                    if not stat.exists():break
                    time.sleep(.05)
                if stat.exists():os.kill(owner['pid'],signal.SIGKILL)
        if state.get('retain_vfio') and (not state.get('capture_hold') or HOLD.exists()):
            # A held session returns to VFIO, not to a Linux graphics owner.
            # QEMU still performs its ordinary device reset on open/close.
            if driver()!='vfio-pci':raise RuntimeError('lost retained Intel VFIO ownership')
            write_json(directory/'host-retained.json',dict(driver=driver(),success=True))
            return
        if driver()=='vfio-pci':syswrite(PCI/'driver/unbind',DEVICE)
        syswrite(PCI/'driver_override','\n')
        if driver() is None:syswrite(Path('/sys/bus/pci/drivers_probe'),DEVICE)
        if driver()!=host_driver:raise RuntimeError(f'failed to restore host {host_driver}')
        if state.get('backlight') is not None and BACKLIGHT.is_file():
            try:
                syswrite(BACKLIGHT, str(state['backlight']))
            except Exception:
                pass
        # Restore the host session even when the subsequent health check fails.
        if state['gdm']:
            run('systemctl','start',dm_service,timeout=30)
            if not active(dm_service):raise RuntimeError('host display manager did not recover')
            if state.get('backlight') is not None and BACKLIGHT.is_file():
                try:
                    syswrite(BACKLIGHT, str(state['backlight']))
                except Exception:
                    pass
        host_gpu=probe_host(directory)
        write_json(directory/'host-restored.json',dict(driver=driver(),gdm=active(dm_service),gpu=host_gpu,success=True))

@contextmanager
def assigned(directory, maximum_seconds):
    """Borrow the isolated IGD while the caller holds aluminos-vfio.lock.

    Shared by Linux qualification and ordinary AluminOS VM launches. Callers
    register their live QEMU in qemu-owner.json before waiting, and remove it
    only after reaping the process, so the independent guard can stop that VM.
    The directory is unique per invocation and retains all recovery evidence.
    """
    if not isinstance(maximum_seconds,int) or not 1<=maximum_seconds<=600:
        raise ValueError('Intel ownership duration must be 1..600 seconds')
    if not (directory/'gpu-probe').is_file():prepare_probe(directory)
    held = held_directory()
    vbt = held/'intel.vbt' if held else VBT
    if vbt.is_file():
        shutil.copyfile(vbt, directory/'intel.vbt')
    state=inspect();state['started']=int(time.time());write_json(directory/'host-before.json',state)
    unit=f'aluminos-igd-recover-{os.getpid()}'
    # No host mutation may precede a successfully armed independent guard.
    run('systemd-run','--unit',unit,f'--on-active={maximum_seconds+120}s',sys.executable,Path(__file__).resolve(),'--recover',directory)
    outcome=dict(success=False)
    try:
        if not state.get('retain_vfio'):
            if state['gdm']:run('systemctl','stop',state.get('dm_service','gdm.service'),timeout=30)
            run('modprobe','vfio-pci')
            syswrite(PCI/'driver_override','vfio-pci')
            syswrite(PCI/'driver/unbind',DEVICE)
            syswrite(Path('/sys/bus/pci/drivers_probe'),DEVICE)
        if driver()!='vfio-pci':raise ValueError('IGD did not bind VFIO')
        yield
        outcome['success']=True
    except BaseException as error:
        outcome['error']=str(error)
        raise
    finally:
        try:
            recover(directory)
            run('systemctl','stop',unit+'.timer')
            with (directory/'host-kernel.log').open('w') as log:
                run('journalctl','-k','--since','@'+str(state['started']),'--no-pager',stdout=log)
            if re.search(r'DMAR:.*fault|GPU HANG|GPU wedged', (directory/'host-kernel.log').read_text(),re.I):
                raise RuntimeError('host GPU/IOMMU fault during Intel ownership')
        except BaseException as error:
            outcome['success']=False;outcome['recovery_error']=str(error);raise
        finally:write_json(directory/'ownership-outcome.json',outcome)

def cycle(directory,image,seconds,number,submission='guc'):
    out=directory/f'cycle-{number}';out.mkdir()
    disk=out/'root.raw';run('cp','--reflink=auto','--sparse=always',image['root'],disk)
    args=['/usr/bin/qemu-system-x86_64','-machine','q35,accel=kvm','-cpu','host','-smp','4','-m','4096','-nodefaults','-display','none','-monitor','none',
          '-serial','file:'+str(out/'serial.log'),'-kernel',image['kernel'],'-append','root=/dev/vda rootwait rw init=/init console=ttyS0,115200 panic=-1'+submission_arguments(submission),
          '-drive',f'file={disk},if=none,id=root,format=raw','-device','virtio-blk-pci,drive=root,addr=04.0',
          '-device',f'vfio-pci,host={DEVICE},bus=pcie.0,addr=0x6,x-igd-opregion=off,rombar=0,ats=off','-no-reboot']
    write_json(out/'command.json',args)
    result=dict(success=False,scope='Linux headless Intel Vulkan buffer fill/readback; no AluminOS driver or physical display qualification')
    try:
        with (out/'qemu.stderr.log').open('w') as log:
            proc=subprocess.Popen(args,stdout=log,stderr=log)
            write_json(directory/'qemu-owner.json',dict(pid=proc.pid,start=Path(f'/proc/{proc.pid}/stat').read_text().split()[21]))
            try:status=proc.wait(timeout=seconds)
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    try:proc.wait(timeout=10)
                    except subprocess.TimeoutExpired:proc.kill();proc.wait()
                (directory/'qemu-owner.json').unlink(missing_ok=True)
        if status!=0:raise ValueError('QEMU failed: '+str(status))
        serial=(out/'serial.log').read_text(errors='replace')
        result.update(validate_serial(serial))
        result['submission']=submission
        if submission=='execlists' and 'GUC: submission enabled' in serial:raise ValueError('GuC submission unexpectedly enabled')
        with (out/'root-check.log').open('w') as log:
            run('e2fsck','-fn',disk,stdout=log,stderr=subprocess.STDOUT)
        result['root_verified']=True
        result['success']=True
    except Exception as error:
        result['error']=str(error);raise
    finally:write_json(out/'outcome.json',result)
    return result

def hold_device(directory):
    existing=held_directory()
    if existing:
        inspect()
        return dict(success=True,held=True,original=str(existing))
    with assigned(directory,30):
        state=json.loads((directory/'host-before.json').read_text())
        state['retain_vfio']=True
        state['capture_hold']=True
        # Commit retention only after binding succeeds. The independent guard
        # reads this same target state if the coordinator is lost afterwards.
        write_json(directory/'host-before.json',state)
        try:write_json(HOLD,dict(device=DEVICE,directory=str(directory)))
        except BaseException:
            state['retain_vfio']=False
            write_json(directory/'host-before.json',state)
            raise
    return dict(success=True,held=True,original=str(directory))

def release_device():
    directory=held_directory()
    if directory is None:raise ValueError('no retained Intel ownership')
    state=json.loads((directory/'host-before.json').read_text())
    if not state.get('release_pending'):
        inspect(releasing=True) # Reject a live VM or ownership changes before touching the host.
    elif subprocess.run(['pgrep','-x','qemu-system-x86'],stdout=subprocess.DEVNULL).returncode==0:
        raise ValueError('another QEMU exists')
    state['retain_vfio']=False
    state['release_pending']=True
    write_json(directory/'host-before.json',state)
    recover(directory) # Keep receipt on failure so explicit release can retry.
    HOLD.unlink()
    return dict(success=True,held=False,original=str(directory))

def main():
    parser=argparse.ArgumentParser();parser.add_argument('--prepare',action='store_true');parser.add_argument('--submission',choices=('guc','execlists'),default='guc');parser.add_argument('--recover',type=Path);parser.add_argument('--timeout',type=int,default=60)
    actions=parser.add_mutually_exclusive_group();actions.add_argument('--host-only',action='store_true');actions.add_argument('--hold',action='store_true');actions.add_argument('--release',action='store_true');opts=parser.parse_args()
    if opts.recover:recover(opts.recover);return
    if not 10<=opts.timeout<=120:raise ValueError('timeout must be 10..120 seconds per cycle')
    directory=ROOT/'target/xtask/logs'/f'run-{time.time_ns()}-{os.getpid()}';directory.mkdir(parents=True)
    print('Invocation: '+str(directory),flush=True)
    if opts.host_only:
        outcome = dict(success=False, scope='host Intel Vulkan buffer fill and readback')
        try:
            prepare_probe(directory)
            outcome.update(gpu=probe_host(directory),success=True)
        finally:
            write_json(directory/'outcome.json',outcome)
        print(json.dumps(outcome),flush=True)
        return
    if opts.hold or opts.release:
        if os.geteuid()!=0:raise ValueError('Intel ownership requires root')
        with open('/run/lock/aluminos-vfio.lock','w') as lock:
            fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
            result=hold_device(directory) if opts.hold else release_device()
            write_json(directory/'outcome.json',result)
            print(json.dumps(result),flush=True)
        return
    image=image_prepare(directory)
    if opts.prepare:return
    if os.geteuid()!=0:raise ValueError('hardware test requires root')
    with open('/run/lock/aluminos-vfio.lock','w') as lock:
        fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        outcome=dict(success=False)
        try:
            with assigned(directory,2*opts.timeout):
                outcome['cycles']=[cycle(directory,image,opts.timeout,n,opts.submission) for n in (1,2)]
            outcome['success']=True
        except BaseException as error:
            outcome['error']=str(error);raise
        finally:write_json(directory/'outcome.json',outcome)

if __name__=='__main__':main()
