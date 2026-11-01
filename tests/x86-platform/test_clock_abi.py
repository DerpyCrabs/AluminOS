"""Compile actual x86 hypercall ABI; execute only an inert instruction substitute."""
from pathlib import Path
import hashlib,json,os,platform,socket,subprocess,tempfile
if platform.machine()!='x86_64' or socket.gethostname()!='lunarempire':
 raise RuntimeError('x86 ABI execution requires the assigned mind runner')
ROOT=Path(__file__).resolve().parents[2]
source=(ROOT/'arch/x86_64/wall_clock.rs').read_text()
start=source.index('pub unsafe fn hypercall(');opening=source.index('{',start);depth=0
for end in range(opening,len(source)):
 depth+=(source[end]=='{')-(source[end]=='}')
 if not depth:break
actual=source[start:end+1]
assert all(bad not in actual for bad in ('nomem','readonly','pure','preserves_flags'))
assert actual.count('"push rbx"')==actual.count('"pop rbx"')==2
for register in ('rax','rcx','rdx','rsi'):assert actual.count('inout("'+register+'")')==2
out=ROOT/'target/x86-clock-abi';out.mkdir(parents=True,exist_ok=True);out=Path(tempfile.mkdtemp(prefix='abi-',dir=out))
header='use core::arch::asm; #[derive(Clone,Copy)] pub enum Conduit {Intel,Amd}\n'
export='\n#[unsafe(no_mangle)] pub unsafe extern "C" fn actual_probe(p:*mut u64,amd:u64)->i64 {unsafe{hypercall(if amd==0{Conduit::Intel}else{Conduit::Amd},p as u64)}}\n'
(out/'actual.rs').write_text(header+actual+export)
commands=[]
def run(argv,log,check=True):
 commands.append(argv)
 with(out/log).open('wb')as f:return subprocess.run(argv,stdout=f,stderr=subprocess.STDOUT,check=check)
run(['rustc','--edition=2024','--crate-type','lib','--emit=obj','-C','opt-level=2','-C','no-redzone=yes','-C','code-model=kernel','-C','relocation-model=static',str(out/'actual.rs'),'-o',str(out/'actual.o')],'actual-compile.log')
dis=subprocess.check_output(['objdump','-dr',str(out/'actual.o')],text=True);(out/'disassembly.txt').write_text(dis)
assert 'vmcall' in dis and 'vmmcall' in dis and 'push   %rbx' in dis and 'pop    %rbx' in dis
substitute='"mov qword ptr [rbx], rax","mov qword ptr [rbx+8], rcx","mov qword ptr [rbx+16], rdx","mov qword ptr [rbx+24], rsi","mov rax, 4660"'
inert=actual.replace('"vmcall"',substitute).replace('"vmmcall"',substitute)
probe=r'''
core::arch::global_asm!(".global abi_check", "abi_check:", "push rbx", "push r12", "sub rsp, 8", "mov rbx, 0x7766554433221100", "call actual_probe", "mov r12, rax", "mov rax, 0x7766554433221100", "cmp rbx, rax", "jne 2f", "mov rax, r12", "jmp 3f", "2: xor eax, eax", "3: add rsp, 8", "pop r12", "pop rbx", "ret");
unsafe extern "C"{fn abi_check(p:*mut u64,amd:u64)->u64;}
fn main(){for amd in [0,1]{let mut values=[0xffu64;8];let result=unsafe{abi_check(values.as_mut_ptr(),amd)};assert_eq!(result,4660);assert_eq!(&values[..4],&[9,0,0,0]);}}
'''
for name,body in [('preserved',inert),('lost-rbx',inert.replace('"push rbx"','"nop"').replace('"pop rbx"','"nop"'))]:
 (out/(name+'.rs')).write_text(header+body+export+probe)
 run(['rustc','--edition=2024','-C','opt-level=2',str(out/(name+'.rs')),'-o',str(out/name)],name+'-compile.log')
 result=run([str(out/name)],name+'.log',check=name=='preserved')
 if name=='lost-rbx':assert result.returncode!=0
(out/'commands.json').write_text(json.dumps(commands,indent=2)+'\n');(out/'result.json').write_text(json.dumps(dict(actual_source_sha256=hashlib.sha256(actual.encode()).hexdigest(),actual_conduits_compiled_not_executed=True,inert_register_and_memory_probe=True,lost_rbx_mutation_rejected=True),indent=2)+'\n');print(out)
