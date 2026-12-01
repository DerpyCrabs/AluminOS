#!/usr/bin/env python3
"""Execute production DMA field accessors against aligned, CPU-owned storage."""
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
source = (ROOT / 'kernel/src/dma.rs').read_text()
fields = source[source.index('        fn check(&self, offset: usize, bytes: usize)'):source.index('        /// Prove this exact requester')]
# The final Safety heading belongs to reclaim_quiesced, outside this fixture.
fields = fields.rsplit('        /// # Safety', 1)[0]
fixture = r'''
#![deny(unsafe_op_in_unsafe_fn)]
use std::cell::Cell;
thread_local! {static READS:Cell<usize>=const {Cell::new(0)};static WRITES:Cell<usize>=const {Cell::new(0)};}
mod arch {pub mod dma {
 pub fn acquire(){crate::READS.with(|n|n.set(n.get()+1));}
 pub fn publish(){crate::WRITES.with(|n|n.set(n.get()+1));}
}}
#[derive(Debug,PartialEq)] enum Error {Bounds}
struct Buffer {base:*mut u8,length:usize}
impl Buffer {
''' + fields + r'''
}
fn main() {
 let mut storage=[0u64;4];
 let mut b=Buffer {base:storage.as_mut_ptr().cast(),length:32};
 unsafe {
  b.write_u64(8,0x0123456789abcdef).unwrap();
  assert_eq!(b.read_u64(8).unwrap(),0x0123456789abcdef);
  assert_eq!(WRITES.with(Cell::get),1);assert_eq!(READS.with(Cell::get),1);
  assert_eq!(std::slice::from_raw_parts(b.base.add(8),8),[0xef,0xcd,0xab,0x89,0x67,0x45,0x23,1]);
  b.write_u32(4,0x12345678).unwrap();assert_eq!(b.read_u32(4).unwrap(),0x12345678);
  b.write_u16(0,0x1234).unwrap();assert_eq!(b.read_u16(0).unwrap(),0x1234);
  b.write_u64(24,u64::MAX).unwrap();assert_eq!(b.read_u64(24).unwrap(),u64::MAX);
  let before=storage;
  for offset in [1,2,4,25,32,usize::MAX-7,usize::MAX] {
   assert_eq!(b.read_u64(offset),Err(Error::Bounds));
   assert_eq!(b.write_u64(offset,0),Err(Error::Bounds));
  }
  assert_eq!(storage,before);
  assert_eq!(WRITES.with(Cell::get),4);assert_eq!(READS.with(Cell::get),4);
 }
}
'''
parent = ROOT / 'target/dma-field-tests'
parent.mkdir(parents=True, exist_ok=True)
out = Path(tempfile.mkdtemp(dir=parent, prefix='run-'))
(out / 'fields.rs').write_text(fixture)
subprocess.run(['rustc', '--edition=2024', str(out / 'fields.rs'), '-o', str(out / 'fields')], check=True)
subprocess.run([str(out / 'fields')], check=True)
