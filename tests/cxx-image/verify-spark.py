#!/usr/bin/env python3
"""Isolated Spark-only numeric tests and real x86 production module compile; no VM."""
import os, socket, subprocess, hashlib, json
from pathlib import Path
assert socket.gethostname() in ('spark-a862', 'spark-acb5')
root=Path(__file__).resolve().parents[2]
assert '/AluminOS-runs/cxx-image-' in str(root)
os.chdir(root)
evidence=root/'tests/cxx-image/evidence'; evidence.mkdir(exist_ok=True)
cargo=[str(Path.home()/'.cargo/bin/cargo'), '+nightly-2026-10-26']
elf=Path(os.environ['CXX_IMAGE_ELF'])
expected=(root/'tests/cxx-layout/evidence/native-final/kernel.sha256').read_text().split()[0]
assert hashlib.sha256(elf.read_bytes()).hexdigest()==expected
(evidence/'inputs.json').write_text(json.dumps({'elf':str(elf),'sha256':expected,'runner':socket.gethostname(),'target':'x86_64-unknown-none','jobs':8},indent=2)+'\n')
def run(name,args,ok=True):
    p=subprocess.run(args,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
    (evidence/name).write_bytes(p.stdout)
    assert (p.returncode==0)==ok,p.stdout.decode()
test=cargo+['test','--manifest-path','tests/cxx-image/Cargo.toml','-j8']
if not (root/'arch/x86_64/cxx_image.rs').exists():
    run('red-missing-module.log',test,False)
    raise SystemExit(0)
source=root/'arch/x86_64/cxx_image.rs'; original=source.read_text()
mutations={
    'red-relocation-kind.log': ('info != 37 ||', 'false ||'),
    'red-duplicate.log': ('if loaded[..index*24]', 'if false && loaded[..index*24]'),
    'red-file-offset.log': ('file_offset: off', 'file_offset: 0'),
    'red-frozen-table.log': ('if loaded != &self.original_rela[..self.rela_len]', 'if false && loaded != &self.original_rela[..self.rela_len]'),
}
if not os.environ.get('CXX_IMAGE_COMPILE_ONLY'):
    try:
        for name,(before,after) in mutations.items():
            assert before in original
            source.write_text(original.replace(before,after,1))
            run(name,test,False)
            assert b'test result: FAILED' in (evidence/name).read_bytes()
    finally: source.write_text(original)
    run('green.log',test)
main=root/'kernel/src/main.rs'; old=main.read_text()
fixture='''
#[path = "../../arch/x86_64/cxx_image.rs"]
mod cxx_image_fixture;
#[unsafe(no_mangle)]
pub fn cxx_image_compile_prepare(file: &[u8], image: boot_memory::Image, symbols: cxx_image_fixture::Symbols) {
    let _ = cxx_image_fixture::prepare(file, image, symbols);
    let _resolve = cxx_image_fixture::Prepared::resolve_once;
}
// Compile only: never called; no fabricated Image/Frames/Host authority.
#[unsafe(no_mangle)]
pub unsafe fn cxx_image_compile_resolve(p: &cxx_image_fixture::Prepared) -> Result<usize, cxx_image_fixture::Error> {
    unsafe { p.preinit()?; p.init()?; p.fini()?; p.resolve_once() }
}
'''
# Resolve the real TLS module at crate root for the helper's source contract.
if 'mod personality_tls;' not in old:
    fixture='\n#[path = "../../arch/x86_64/personality_tls.rs"]\nmod personality_tls;\n'+fixture
try:
    main.write_text(old+fixture)
    run('x86-compile.log',cargo+['rustc','-p','aluminos-kernel','--target','x86_64-unknown-none','-j8','--','--emit=obj='+str(root/'target/cxx-image-boundary.o'),'-C','codegen-units=1'])
finally: main.write_text(old)
(evidence/'fixture.rs.txt').write_text(fixture)

run('resolver.disasm', ['llvm-objdump','-d','--disassemble-symbols=__mlibc_resolve_strcmp',str(elf)])
obj=root/'target/cxx-image-boundary.o'
assert obj.is_file()
run('x86-object-header.log',['llvm-readelf','-h',str(obj)])
symbols=subprocess.check_output(['llvm-nm','--defined-only',str(obj)])
(evidence/'x86-boundary-symbols.log').write_bytes(b'\n'.join(line for line in symbols.splitlines() if b'cxx_image' in line)+b'\n')
assert all(name in (evidence/'x86-boundary-symbols.log').read_bytes() for name in [b'cxx_image_compile_resolve',b'cxx_image_compile_prepare'])
(evidence/'source.sha256').write_text(''.join(hashlib.sha256(p.read_bytes()).hexdigest()+'  '+str(p.relative_to(root))+'\n' for p in [source,root/'tests/cxx-image/src/lib.rs',root/'tests/cxx-image/verify-spark.py']))
