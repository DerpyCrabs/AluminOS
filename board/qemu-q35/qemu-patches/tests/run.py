#!/usr/bin/env python3
"""Bounded focused runner. Execute on Spark2/3 only; no AluminOS matrix."""
import json, os, pathlib, socket, subprocess, time
ROOT = pathlib.Path(__file__).resolve().parents[1]
assert socket.gethostname() in ('spark-a862', 'spark-acb5'), 'Spark2/3 only'
PROOF=ROOT/'proof'; PROOF.mkdir(exist_ok=True)
COMMANDS=[]
def record(name,cmd):
 COMMANDS.append({'name':name,'argv':cmd})
 (PROOF/'commands.json').write_text(json.dumps(COMMANDS,indent=2)+'\n')
CPU='Nehalem-v1,tcg-tsc-deadline=on,tsc-deadline=on,tsc-frequency=1000000000,enforce'
BASE=['-L',str(ROOT/'src/qemu-8.2.2/pc-bios'),'-machine','pc-q35-8.2','-accel','tcg','-smp','1','-m','128','-display','none','-monitor','none','-no-reboot']
def command(binary='build/qemu-system-x86_64',cpu=CPU):
 return [str(ROOT/binary),*BASE,'-cpu',cpu]
def run(name,cmd,expected,marker=None,timeout=25):
 record(name,cmd)
 r=subprocess.run(cmd,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,timeout=timeout)
 (PROOF/(name+'.log')).write_bytes(r.stdout)
 print(name,'exit',r.returncode,flush=True)
 assert r.returncode==expected,(name,r.returncode,r.stdout.decode())
 if marker: assert marker in r.stdout,(name,r.stdout.decode())
 return r.stdout
def guest_cmd(guest='guest.elf',**kw):
 return command(**kw)+['-serial','stdio','-device','isa-debug-exit,iobase=0xf4,iosize=4','-kernel',str(ROOT/'tests'/guest)]
def qmp_test(name,variant):
 path=str(PROOF/(name+'.qmp')); pathlib.Path(path).unlink(missing_ok=True)
 cmd=guest_cmd('guest-'+variant+'.elf')+['-qmp','unix:'+path+',server=on,wait=off']
 # RESET must reboot, whereas the normal tests fail on unexpected reboot.
 if variant in ('RESET','INIT'): cmd.remove('-no-reboot')
 qtpath=str(PROOF/(name+'.qtest'))
 if variant=='INIT': cmd += ['-qtest','unix:'+qtpath+',server=on,wait=off','-qtest-log','/dev/null']
 record(name,cmd)
 with (PROOF/(name+'.log')).open('wb') as log:
  p=subprocess.Popen(cmd,stdout=log,stderr=subprocess.STDOUT)
  try:
   limit=time.monotonic()+10
   while not pathlib.Path(path).exists():
    assert time.monotonic()<limit and p.poll() is None
    time.sleep(.01)
   s=socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect(path); f=s.makefile('rwb',buffering=0)
   json.loads(f.readline())
   def q(cmd):
    f.write(json.dumps({'execute':cmd}).encode()+b'\n')
    while True:
     r=json.loads(f.readline())
     if 'return' in r or 'error' in r: break
    assert 'return' in r,r
    return r['return']
   q('qmp_capabilities')
   while b'READY' not in (PROOF/(name+'.log')).read_bytes():
    assert time.monotonic()<limit and p.poll() is None
    time.sleep(.01)
   if variant=='PAUSE':
    q('stop'); assert q('query-status')['status']=='paused'
    time.sleep(2)  # longer than armed one-second guest deadline
    assert b'PAUSE VIRTUAL CLOCK PASS' not in (PROOF/(name+'.log')).read_bytes()
    q('cont')
   elif variant=='INIT':
    time.sleep(.1)
    qt=socket.socket(socket.AF_UNIX); qt.settimeout(5); qt.connect(qtpath)
    qt.sendall(b'writel 0xfee00000 0x608\n'); assert b'OK' in qt.recv(1024); qt.close()
   else: q('system_reset')
   assert p.wait(timeout=10)==1
   marker = b'PAUSE VIRTUAL CLOCK PASS' if variant=='PAUSE' else b'RESET INIT CLEAR PASS'
   assert marker in (PROOF/(name+'.log')).read_bytes()
   f.close(); s.close(); print(name,'PASS',flush=True)
  finally:
   if p.poll() is None: p.kill(); p.wait()
   pathlib.Path(path).unlink(missing_ok=True)

run('capability-frozen-red',guest_cmd('capability.elf',binary='qemu-system-x86_64-frozen'),3,b'CPUID80000007 EDX=00000000')
run('capability-candidate-green',guest_cmd('capability.elf'),1,b'CAPABILITY CONTRACT PASS')
run('guest-unpatched',guest_cmd(binary='qemu-system-x86_64-unpatched',cpu='Nehalem-v1,tsc-deadline=on'),3,b'FAIL')
run('guest-patched',guest_cmd(),1,b'ALL PASS')
run('guest-off',guest_cmd('guest-off.elf',cpu='Nehalem-v1,enforce'),1,b'ALL PASS')
run('guest-rdtscp',guest_cmd('guest-RDTSCP.elf',cpu=CPU+',rdtscp=on'),1,b'RDTSCP COHERENCE PASS')
qmp_test('guest-pause','PAUSE')
qmp_test('guest-reset','RESET')
qmp_test('guest-init','INIT')
for name,extra,cpu in [
 ('smp',['-smp','2'],CPU),('maxcpus',['-smp','1,maxcpus=2'],CPU),
 ('icount',['-icount','shift=0'],CPU),('frequency',[],CPU.replace('1000000000','2000000000')),
 ('frequency-fraction',[],CPU.replace('1000000000','1000000001')),
 ('cpu-model',[],CPU.replace('Nehalem-v1','SandyBridge-v1')),
 ('tsc-adjust',[],CPU+',tsc-adjust=on'),
 ('x2apic',[],CPU+',x2apic=on'),('svm',[],CPU+',svm=on'),('vmx',[],CPU+',vmx=on'),
 ('machine',['-machine','pc-i440fx-8.2'],CPU),('incoming',['-incoming','defer'],CPU),
 ('feature-disabled',[],CPU.replace('tsc-deadline=on,tsc-frequency','tsc-deadline=off,tsc-frequency'))]:
 run('reject-'+name,command(cpu=cpu)+extra+['-S','-serial','none'],1,b'tcg-tsc-deadline',timeout=5)
# Qtest's socket protocol covers control-plane rejection and actual shared
# scheduling arithmetic. CPL0 payloads above are the delivery proof.
env=os.environ.copy(); env['QTEST_QEMU_BINARY']=str(ROOT/'build/qemu-system-x86_64')
r=subprocess.run([str(ROOT/'build/tests/qtest/tsc-deadline-test')],env=env,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,timeout=30)
(PROOF/'qtest.log').write_bytes(r.stdout); assert r.returncode==0,r.stdout.decode()
print('qtest PASS',flush=True)
