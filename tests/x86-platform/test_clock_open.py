"""Run image15's actual Clock/wall/Backend-open path over inert state on mind."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT=Path(__file__).resolve().parents[2]
PINS={'board/qemu-q35/network.rs':'d2749ae047702cbb439ecfed2e924a2d8df2b022734d18d960884e3bcd264bdb','kernel/src/browser_guest.rs':'3afcebd3448b7dabf9cc34d5aedfce410dbce5b8798f27c41ff45ca7d3199c0d','kernel/src/personality_backend.rs':'8dc9c5fe94690b367c52097cf19f895094fb1fa6fd98123684f9e6d1ddeb9950'}
PINS.update({'services/native/src/lib.rs': '75b5fcd11fcae013566ad8fd45a03f2b1db4a9a171959b1bfa099e6e6042dfed', 'personality/libc/runtime/src/abi.rs': '24eeb2b9abbbb0ebdf1ec7c945b27601e7fc7e7fd8b4fff864826c23105b1598'})
def method(text,anchor):
 if text.count(anchor)!=1:raise ValueError('one exact production method required')
 start=text.index(anchor);opening=text.index('{',start);depth=0
 for end in range(opening,len(text)):
  depth+=(text[end]=='{')-(text[end]=='}')
  if not depth:return text[start:end+1]
 raise ValueError('unterminated method')
def run(source):
 output=ROOT/'target/clock-open-controls';output.mkdir(parents=True,exist_ok=True)
 out=Path(tempfile.mkdtemp(prefix='production-',dir=output))
 for name,pin in PINS.items():
  if hashlib.sha256((source/name).read_bytes()).hexdigest()!=pin:raise ValueError('image15 source pin changed: '+name)
 backend=(source/'kernel/src/personality_backend.rs').read_text();clock=(source/'board/qemu-q35/network.rs').read_text()
 (out/'clock.inc').write_text('\n'.join(line for line in clock.splitlines() if not line.startswith('//!')))
 (out/'wall.inc').write_text(method((source/'kernel/src/browser_guest.rs').read_text(),'fn wall()'))
 (out/'valid-time.inc').write_text(method(backend,'fn valid_time('))
 open_method=method(backend,'fn open(&self, bytes:')
 methods=method(backend,'fn time(&self)')+'\n'+open_method
 # Rust include! cannot expand impl items; fill the inert fixture's exact slot.
 fixture=(ROOT/'tests/x86-platform/fixtures/clock-open.rs').read_text().replace(' include!(concat!(env!("CLOCK_FIXTURE"),"/methods.inc"));',methods)
 (out/'fixture.rs').write_text(fixture)
 (out/'errno.inc').write_text(method((source/'personality/libc/runtime/src/abi.rs').read_text(),'pub fn errno('))
 commands=[]
 def invoke(argv,log,**kw):
  commands.append(argv)
  with (out/log).open('wb') as stream:return subprocess.run(argv,stdout=stream,stderr=subprocess.STDOUT,**kw)
 lib=out/'libnative.rlib'
 invoke(['rustc','--edition=2024','--crate-name','aluminos_native_services','--crate-type','rlib',str(source/'services/native/src/lib.rs'),'-o',str(lib)],'native-compile.log',check=True)
 results=[]
 for name,features in [('browser',[]),('local',['--cfg','feature="test-browser-local-desktop"'])]:
  binary=out/name;env=dict(os.environ,CLOCK_FIXTURE=str(out))
  invoke(['rustc','--edition=2024','--cfg','feature="test-browser"',*features,'-A','dead_code','--extern','aluminos_native_services='+str(lib),str(out/'fixture.rs'),'-o',str(binary)],name+'-compile.log',env=env,check=True)
  for case in ('boundary','after','observed','missing','missing-after','denied'):
   invoke([str(binary),case],name+'-'+case+'.log',check=True);results.append([name,case])
 # Mutation must fail: skipping the actual clock gate cannot reproduce 110.
 (out/'mutation.rs').write_text(fixture.replace('let now = self.time()?;', 'let now = Timestamp {seconds: 1,nanos: 0};'))
 binary=out/'mutation'
 invoke(['rustc','--edition=2024','--cfg','feature="test-browser"','-A','dead_code','--extern','aluminos_native_services='+str(lib),str(out/'mutation.rs'),'-o',str(binary)],'mutation-compile.log',env=env,check=True)
 assert invoke([str(binary),'observed'],'mutation-red.log').returncode!=0
 (out/'commands.json').write_text(json.dumps(commands,indent=2)+'\n')
 (out/'result.json').write_text(json.dumps(dict(source=str(source),pins=PINS,passed_cases=results,clock_gate_mutation_rejected=True,scope='actual extracted methods/Clock; inert context/IRQ/filesystem; no hardware Host or guest'),indent=2)+'\n')
 print(out)
if __name__=='__main__':
 parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('source',type=Path);run(parser.parse_args().source.resolve(strict=True))
