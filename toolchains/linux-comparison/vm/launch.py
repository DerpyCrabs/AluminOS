#!/usr/bin/env python3
"""Launch only the prepared isolated VM; loopback SSH and private QMP only."""
import argparse,hashlib,json,os,pathlib,socket,subprocess
parser=argparse.ArgumentParser()
parser.add_argument("--profile",choices=("benchmark","performance","build"),default="performance")
parser.add_argument("--linux-desktop",action="store_true",help="Add software-only virtio GPU for resizable Linux KMS output")
options=parser.parse_args()
profile=options.profile
cpus,memory={"build":("8","32768M"),"benchmark":("1","2048M"),"performance":("1","8192M")}[profile]
os.umask(0o077)
ROOT=pathlib.Path('/home/crab/Projects/AluminOS-linux-comparison')
QEMU='/home/crab/qemu-arm-net/build/qemu-system-aarch64'
def sha(p):
 with pathlib.Path(p).open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
pins=json.loads((ROOT/'evidence/provenance.json').read_text())
assert sha(QEMU)==pins['qemu_sha256']
assert sha('/home/crab/qemu-arm-net/sysroot/usr/lib/aarch64-linux-gnu/libslirp.so.0.4.0')==pins['slirp_sha256']
checks={line.split()[1].lstrip('*'):line.split()[0] for line in (ROOT/'base/SHA256SUMS').read_text().splitlines()}
for name in ['noble-server-cloudimg-arm64.img','noble-server-cloudimg-arm64.manifest']:
 assert sha(ROOT/'base'/name)==checks[name],name
for name in ['firmware/CODE.fd','firmware/VARS.pristine.fd','roms/vgabios-ramfb.bin','run/seed.iso']:
 assert sha(ROOT/name)==pins['artifacts'][name],name
assert not (ROOT/'run/qemu.pid').exists(), 'existing VM state; do not relaunch implicitly'
with socket.socket() as s:s.bind(('127.0.0.1',2233))
args=[QEMU,'-name','aluminos-linux-comparison','-machine','virt-8.2,gic-version=3,acpi=on,secure=off,virtualization=off',
 '-accel','kvm','-cpu','host','-m',memory,'-smp',cpus,'-display','none','-serial',f'file:{ROOT}/run/serial.log','-monitor','none','-nic','none','-no-reboot',
 '-drive',f'if=pflash,format=raw,readonly=on,file={ROOT}/firmware/CODE.fd','-drive',f'if=pflash,format=raw,file={ROOT}/run/VARS.fd',
 '-drive',f'if=none,id=os,format=qcow2,file={ROOT}/run/root.qcow2','-device','virtio-blk-pci,drive=os,disable-legacy=on,disable-modern=off',
 '-drive',f'if=none,id=seed,format=raw,readonly=on,file={ROOT}/run/seed.iso','-device','virtio-blk-pci,drive=seed,disable-legacy=on,disable-modern=off',
 '-device','ramfb','-device','virtio-keyboard-pci,disable-legacy=on,disable-modern=off','-device','virtio-tablet-pci,disable-legacy=on,disable-modern=off',
 '-netdev','user,id=net0,hostfwd=tcp:127.0.0.1:2233-:22','-device','virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=',
 '-L',str(ROOT/'roms'),'-qmp',f'unix:{ROOT}/run/qmp.sock,server=on,wait=off','-pidfile',str(ROOT/'run/qemu.pid'),'-daemonize']
if options.linux_desktop:
 # Use a single real display: QMP's default console must be the Linux desktop.
 ramfb_index=args.index('ramfb')
 del args[ramfb_index-1:ramfb_index+1]
 args += ['-device','virtio-gpu-pci,id=linux-display,disable-legacy=on,disable-modern=off,max_outputs=1']
env=os.environ.copy();env['LD_LIBRARY_PATH']='/home/crab/qemu-arm-net/sysroot/usr/lib/aarch64-linux-gnu'
(ROOT/f'evidence/command-{profile}.json').write_text(json.dumps({'cwd':str(ROOT/'run'),'argv':args,'environment':{'LD_LIBRARY_PATH':env['LD_LIBRARY_PATH']}},indent=2)+'\n')
with (ROOT/f'evidence/qemu-launch-{profile}.log').open('w') as log:
 subprocess.run(args,cwd=ROOT/'run',env=env,stdout=log,stderr=subprocess.STDOUT,check=True)
print('VM launched; SSH hostfwd is127.0.0.1:2233 only')
