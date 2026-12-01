"""Execute the actual selected wall hook/cadence over fixed inert sample/console state."""
from pathlib import Path
import json,os,subprocess,tempfile
ROOT=Path(__file__).resolve().parents[2]
def block(text,anchor):
 start=text.index(anchor);opening=text.index('{',start);depth=0
 for end in range(opening,len(text)):
  depth+=(text[end]=='{')-(text[end]=='}')
  if not depth:return text[start:end+1]
 raise ValueError(anchor)
source=(ROOT/'kernel/src/browser_guest.rs').read_text();wall=block(source,'fn wall()');clock=(ROOT/'arch/x86_64/wall_clock.rs').read_text()
observation=block((ROOT/'board/qemu-q35/network.rs').read_text(),'pub fn read_observed(')
cadence=block(clock,'pub struct Cadence')+'\n'+block(clock,'impl Cadence')
output=ROOT/'target/clock-evidence';output.mkdir(parents=True,exist_ok=True);out=Path(tempfile.mkdtemp(prefix='actual-wall-',dir=output))
fixture=(ROOT/'tests/x86-platform/fixtures/clock-evidence.rs').read_text().replace('/* CADENCE */',cadence).replace('/* WALL */',wall).replace('/* OBSERVATION */',observation)
(out/'fixture.rs').write_text(fixture)
commands=[]
def run(argv,name,check=True):
 commands.append(argv)
 with(out/name).open('wb')as f:return subprocess.run(argv,stdout=f,stderr=subprocess.STDOUT,check=check)
run(['rustc','--edition=2024','-A','dead_code',str(out/'fixture.rs'),'-o',str(out/'fixture')],'compile.log')
run([str(out/'fixture'),'ok'],'success.log')
for case in ('busy','writefail'):
 assert run([str(out/'fixture'),case],case+'.log',check=False).returncode!=0
(out/'commands.json').write_text(json.dumps(commands,indent=2)+'\n');print(out)
