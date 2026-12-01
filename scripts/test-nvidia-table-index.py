#!/usr/bin/env python3
"""Exercise production GPU table ownership lookup with discontiguous storage."""
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
source = (ROOT / 'kernel/src/nvidia/nvidia_gr_context.rs').read_text()
lookup = source[source.index("impl IdleTables<'_> {"):source.index('impl vm::Tables for IdleTables')]
fixture = r'''
use std::collections::BTreeMap;
mod vm { #[derive(Debug,PartialEq)] pub enum Error {Address,Bounds} }
struct Buffer(usize);
impl Buffer {fn len(&self)->usize {self.0}}
struct Context {tables:Vec<Buffer>,table_addresses:BTreeMap<u64,usize>}
struct IdleTables<'a>(&'a mut Context);
''' + lookup + r'''
fn main() {
    // Allocation order need not match physical order. The initial allocation
    // contains several table pages; later allocations may leave physical gaps.
    let mut context=Context {tables:vec![Buffer(12288),Buffer(4096),Buffer(4096)],
        table_addresses:BTreeMap::from([(0x10000,0),(0x30000,1),(0x8000,2)])};
    let idle=IdleTables(&mut context);
    for (address,index,offset) in [(0x10000,0,0),(0x12ff8,0,12280),(0x30000,1,0),
                                 (0x30ff8,1,4088),(0x8000,2,0),(0x8ff8,2,4088)] {
        assert_eq!(idle.locate(address),Ok((index,offset)));
    }
    for address in [0,0x7ff8,0x9000,0x13000,0x2fff8,0x31000,u64::MAX-7] {
        assert_eq!(idle.locate(address),Err(vm::Error::Bounds));
    }
    for address in [1,0x10001,0x12fff,u64::MAX] {
        assert_eq!(idle.locate(address),Err(vm::Error::Address));
    }
}
'''
parent = ROOT / 'target/nvidia-table-index-tests'
parent.mkdir(parents=True, exist_ok=True)
out = Path(tempfile.mkdtemp(dir=parent, prefix='run-'))
(out / 'index.rs').write_text(fixture)
subprocess.run(['rustc', '--edition=2024', str(out / 'index.rs'), '-o', str(out / 'index')], check=True)
subprocess.run([str(out / 'index')], check=True)
