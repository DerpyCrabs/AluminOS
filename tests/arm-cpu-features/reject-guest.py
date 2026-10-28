#!/usr/bin/env python3
"""Run a retained LSE foundation ELF on Cortex-A53; verify the rejection PC."""
import argparse,hashlib,json,pathlib,re,shlex,shutil,socket,subprocess,tempfile,time
p=argparse.ArgumentParser();p.add_argument('positive',type=pathlib.Path);p.add_argument('output',type=pathlib.Path);a=p.parse_args()
assert socket.gethostname().startswith('spark')
g=a.positive.resolve();out=a.output.resolve();assert 'AluminOS-runs' in g.parts and 'AluminOS-runs' in out.parts
out.mkdir();sockdir=pathlib.Path(tempfile.mkdtemp(prefix='aluminos-lse-reject-'))
elf=g.parent/'build/aarch64/pass/cargo/aarch64-unknown-none/release/aluminos-kernel'
nm=subprocess.check_output(['nm',str(elf)],text=True)
assert re.search(r'^0+1 A __aluminos_arm_required_lse$',nm,re.M)
entry=int(re.search(r'^([0-9a-f]+) T _start$',nm,re.M)[1],16)
asm=subprocess.check_output(['objdump','-d',f'--start-address={entry}',f'--stop-address={entry+256}',str(elf)],text=True)
assert 'id_aa64isar0_el1' in asm and 'ldaddal' in asm
halt=int(re.search(r'^([0-9a-f]+):\s+[0-9a-f]+\s+wfe$',asm,re.M)[1],16)
(out/'entry-disassembly.txt').write_text(asm)
argv=shlex.split((g/'command.txt').read_text());argv=argv[argv.index('&&')+1:]
assert argv[0]==str(g/'qemu-system-aarch64')
argv[argv.index('-accel')+1]='tcg';argv[argv.index('-cpu')+1]='cortex-a53'
argv[argv.index('-qmp')+1]=f'unix:{sockdir}/qmp,server=on,wait=off'
shutil.copyfile(g/'VARS.fd',out/'VARS.fd')
argv=[v.replace('file='+str(g/'VARS.fd'),'file='+str(out/'VARS.fd')) for v in argv]
(out/'command.json').write_text(json.dumps({'argv':argv,'elf_sha256':hashlib.sha256(elf.read_bytes()).hexdigest(),'qemu_sha256':hashlib.sha256(pathlib.Path(argv[0]).read_bytes()).hexdigest(),'expected_halt_pc':hex(halt),'mode':'negative admission only; no performance comparison'},indent=2)+'\n')
with (out/'serial.log').open('wb') as serial,(out/'qemu.stderr.log').open('wb') as err:
 child=subprocess.Popen(argv,stdin=subprocess.DEVNULL,stdout=serial,stderr=err)
 (out/'process.json').write_text(json.dumps({'pid':child.pid,'starttime':pathlib.Path(f'/proc/{child.pid}/stat').read_text().split(') ',1)[1].split()[19]})+'\n')
 connection=socket.socket(socket.AF_UNIX);connection.settimeout(5)
 try:
  deadline=time.monotonic()+5
  while True:
   try:connection.connect(str(sockdir/'qmp'));break
   except (FileNotFoundError,ConnectionRefusedError):
    assert child.poll() is None and time.monotonic()<deadline;time.sleep(.05)
  stream=connection.makefile('rwb',buffering=0);transcript=(out/'qmp.jsonl').open('w')
  def receive():
   line=stream.readline();assert line
   value=json.loads(line);transcript.write(json.dumps({'received':value})+'\n');transcript.flush();return value
  receive()
  def command(name,args=None):
   value={'execute':name}
   if args is not None:value['arguments']=args
   transcript.write(json.dumps({'sent':value})+'\n');transcript.flush();stream.write(json.dumps(value).encode()+b'\n')
   while True:
    reply=receive()
    if 'return' in reply:return reply['return']
    assert 'error' not in reply,reply
  command('qmp_capabilities');command('cont')
  deadline=time.monotonic()+30;verified=False;registers=''
  while time.monotonic()<deadline:
   assert child.poll() is None
   registers=command('human-monitor-command',{'command-line':'info registers'})
   match=re.search(r'PC=([0-9a-f]+)',registers,re.I)
   if match and int(match[1],16) in (halt,halt+4):
    assert re.search(r'X00=0+\b',registers,re.I),registers
    assert 'AluminOS:' not in (out/'serial.log').read_text(errors='replace')
    verified=True;break
   time.sleep(.5)
  (out/'registers.txt').write_text(registers)
  command('quit');child.wait(timeout=10)
  (out/'result.json').write_text(json.dumps({'verified':verified,'exit':child.returncode,'expected_halt_pc':hex(halt),'registers':registers},indent=2)+'\n')
  assert verified,'did not observe the CPU admission rejection PC'
  print('PASS: Cortex-A53 rejected before kernel_main at',hex(halt))
 finally:
  if child.poll() is None:child.terminate();child.wait(timeout=10)
  connection.close()
