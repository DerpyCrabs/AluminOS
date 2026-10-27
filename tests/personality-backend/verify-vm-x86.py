#!/usr/bin/env python3
from pathlib import Path
import subprocess,socket,json,hashlib,os,re,runpy
assert socket.gethostname()=='spark-a862'
root=Path(__file__).resolve().parents[2]
assert 'AluminOS-runs/personality-vm-0070/source' in str(root)
out=root/'tests/personality-backend/evidence/vm-0070';out.mkdir(exist_ok=True)
inputs=Path('/home/crab/Projects/AluminOS-runs/owned-vm-guest.P0BpY4a2/target/xtask/logs/run-1793052156787533502-4045374/cxx-inputs')
assert (inputs/'link-inputs.txt').is_file()
os.environ['ALUMINOS_CXX_INPUTS']=str(inputs);os.environ['CARGO_BUILD_JOBS']='8'
cmd=[str(Path.home()/'.cargo/bin/cargo'),'+nightly-2026-10-26','rustc','-j8','-Zbuild-std=core,alloc','-Zbuild-std-features=','-p','aluminos-kernel','--release','--target','x86_64-unknown-none','--features','test-cxx','--','--emit=obj']
main=root/'kernel/src/main.rs';original=main.read_bytes();fixture=(root/'tests/personality-backend/vm-fixture.rs').read_bytes()
try:
 main.write_bytes(original+b'\n'+fixture)
 p=subprocess.run(cmd,cwd=root,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
 (out/'x86-fixture.log').write_bytes(p.stdout)
 (out/'x86-command.json').write_text(json.dumps(dict(argv=cmd,env=dict(ALUMINOS_CXX_INPUTS=str(inputs),CARGO_BUILD_JOBS='8'),exit=p.returncode,main_sha256=hashlib.sha256(original).hexdigest(),fixture_sha256=hashlib.sha256(fixture).hexdigest()),indent=2)+'\n')
 assert p.returncode==0,p.stdout.decode()[-6000:]
finally:main.write_bytes(original)
objects=list((root/'target/x86_64-unknown-none/release/build/aluminos-kernel').glob('*/out/aluminos_kernel.o'))
assert len(objects)==1,objects
nm=subprocess.check_output(['llvm-nm','--defined-only',str(objects[0])],text=True)
(out/'x86-symbols.log').write_text(nm)
expected=(root/'tests/personality-backend/expected-exports.txt').read_text().splitlines()
found=sorted(line.split()[-1] for line in nm.splitlines() if line.split() and line.split()[-1].startswith('aluminos_libc_'))
assert found==sorted(expected),(len(found),len(expected))
for symbol in ['personality_vm_admit_fixture','personality_vm_allocate_fixture']:assert symbol in nm
(out/'export-check.txt').write_text(f'{len(found)} actual Backend exports; opt-in admission/allocation fixture retained. x86 object only; no guest/fault/activation claim.\n')
(out/'object.sha256').write_text(hashlib.sha256(objects[0].read_bytes()).hexdigest()+'  '+str(objects[0])+'\n')
paths=[root/'kernel/src/personality_backend.rs',*sorted((root/'personality/libc/runtime/src').glob('*.rs')),root/'kernel/src/acpi_host.rs',root/'arch/x86_64/mapping_owner.rs',root/'arch/x86_64/memory.rs',root/'arch/x86_64/runtime.rs',root/'kernel/src/frame_owner.rs',root/'tests/personality-backend/vm-fixture.rs',Path(__file__)]
(out/'x86-tested.sha256').write_text(''.join(hashlib.sha256(p.read_bytes()).hexdigest()+'  '+str(p.relative_to(root))+'\n' for p in paths))
lexer=runpy.run_path(str(root/'scripts/arch-check.py'))
mask=lexer['code_only']
if mask:
 (out/'unsafe-counts.json').write_text(json.dumps({str(p.relative_to(root)):len(re.findall(r'\bunsafe\b',mask(p.read_text()))) for p in paths if p.suffix=='.rs'},indent=2)+'\n')
print('PASS',len(found),'x86 exports + genuine opt-in fixture')
