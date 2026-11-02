/*
 * SPDX-FileCopyrightText: Copyright (c) 2021-2025 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
 * SPDX-License-Identifier: MIT
 *
 * Permission is hereby granted, free of charge, to any person obtaining a
 * copy of this software and associated documentation files (the "Software"),
 * to deal in the Software without restriction, including without limitation
 * the rights to use, copy, modify, merge, publish, distribute, sublicense,
 * and/or sell copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
 * THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
 * DEALINGS IN THE SOFTWARE.
 */
//! Native bounded Falcon DMA operations. Register protocol derived from NVIDIA
//! kernel_gsp_falcon_ga102.c and published/ampere/ga102 hardware declarations
//! at ca2d03e6fafd4d4b56b383497d931c25b283bfcf (MIT). No Linux interface.
#![forbid(unsafe_code)]
use aluminos_acpi::host::{HostError,Result};
pub(crate) trait Registers {
    fn read(&mut self,offset:usize)->Result<u32>;
    fn write(&mut self,offset:usize,value:u32)->Result<()>;
    fn now_ns(&self)->u64;
}
pub(crate) fn wait(r:&mut impl Registers,offset:usize,mask:u32,wanted:u32)->Result<()> {
    wait_bounded(r,offset,mask,wanted,100_000_000,100_000)
}
pub(crate) fn wait_bounded(r:&mut impl Registers,offset:usize,mask:u32,wanted:u32,timeout_ns:u64,max_reads:usize)->Result<()> {
    let start=r.now_ns();let mut previous=start;
    for _ in 0..max_reads {
        let value=r.read(offset)?;
        if value==u32::MAX || value&0xffff0000==0xbadf0000 {return Err(HostError::Denied);}
        if value&mask==wanted {return Ok(());}
        let now=r.now_ns();
        if now<previous {return Err(HostError::Internal);}
        previous=now;
        if now-start>=timeout_ns {return Err(HostError::Timeout);}
        core::hint::spin_loop();
    }
    Err(HostError::Timeout)
}
pub(crate) fn reset(r:&mut impl Registers)->Result<()> {
    // GA10x RESET_READY may remain clear due to a documented hardware issue;
    // NVIDIA permits reset after 150 us, but not after an access/clock error.
    match wait_bounded(r,0xf4,1<<31,1<<31,150_000,100_000) {
        Ok(()) | Err(HostError::Timeout)=>(),Err(error)=>return Err(error),
    }
    let engine=r.read(0x3c0)?;
    r.write(0x3c0,engine|1)?;
    for _ in 0..10 {r.read(0x3c0)?;}
    r.write(0x3c0,engine&!1)?;
    for _ in 0..10 {r.read(0x3c0)?;}
    wait(r,0xf4,1<<12,0)
}
/// PGC6 window: GFW must lower the scratch register's read protection before
/// its completion byte may be read. Only then may the caller reset GSP.
pub(crate) fn wait_gfw_boot(r:&mut impl Registers)->Result<()> {
    wait_bounded(r,0x128,1,1,2_050_000_000,10_000_000)?;
    wait_bounded(r,0x234,0xff,0xff,2_050_000_000,10_000_000)
}
pub(crate) fn configure(r:&mut impl Registers)->Result<()> {
    let ctl=r.read(0x624)?;
    r.write(0x624,ctl|0x80)?;
    r.write(0x10c,0)?;
    let trans=r.read(0x600)?;
    let value=(trans&!7)|5; // physical coherent system memory, context zero
    r.write(0x600,value)?;
    if r.read(0x600)?!=value || r.read(0x624)?&0x80==0 {return Err(HostError::Mapping);}
    Ok(())
}
#[derive(Clone,Copy)]
pub(crate) enum Transfer { ReadData, WriteData, SecureInstruction }
/// One 256-byte transfer, serialized through completion. The caller owns the
/// halted core and a live admitted DMA buffer covering base + host_offset.
pub(crate) fn transfer_block(r:&mut impl Registers,address:u64,host_offset:u32,local_offset:u32,kind:Transfer)->Result<()> {
    let end=address.checked_add(u64::from(host_offset)).and_then(|v|v.checked_add(256));
    if address==0 || address&255!=0 || host_offset&255!=0 || local_offset&255!=0
        || local_offset>0x00ffff00 || end.is_none_or(|end|end>(1u64<<40)) {
        return Err(HostError::Invalid);
    }
    wait(r,0x118,3,2)?;
    r.write(0x110,(address>>8) as u32)?;
    r.write(0x128,(address>>40) as u32)?;
    r.write(0x114,local_offset)?;
    r.write(0x11c,host_offset)?;
    let command=match kind {Transfer::ReadData=>0x600,Transfer::WriteData=>0x620,Transfer::SecureInstruction=>0x614};
    r.write(0x118,command)?;
    wait(r,0x118,3,2)
}
pub(crate) fn transfer(r:&mut impl Registers,address:u64,to_host:bool)->Result<()> {
    transfer_block(r,address,0,0,if to_host {Transfer::WriteData} else {Transfer::ReadData})
}
/// Caller has loaded and authenticated the container layout, selected the BROM
/// signature inputs, and owns the reset core. Completion still needs firmware
/// result validation; HALTED alone does not establish success.
pub(crate) fn execute(r:&mut impl Registers,entry:u32)->Result<()> {
    if entry&255!=0 {return Err(HostError::Invalid);}
    r.write(0x104,entry)?;
    start(r)?;
    wait_bounded(r,0x100,0x10,0x10,5_000_000_000,10_000_000)
}
/// Resume a retained SEC2 image without changing its boot vector or memory.
pub(crate) fn start(r:&mut impl Registers)->Result<()> {
    let alias=r.read(0x100)?&0x40!=0;
    r.write(if alias {0x130} else {0x100},2)
}

/// GA10x NISO window (BAR0 + 0x100000). System-memory flushes can issue
/// real reads, so the caller must retain this DMA page across firmware use.
/// Wire reference: NVIDIA MIT GA100 dev_fb.h and kern_mem_sys_ga100.c, R615.
pub(crate) fn configure_sysmem_flush(r: &mut impl Registers, address: u64) -> Result<()> {
    if address == 0 || address & 4095 != 0 || address > (1u64 << 40) - 4096 {
        return Err(HostError::Invalid);
    }
    let high = r.read(0xc40)?;
    if high == u32::MAX || high & 0xffff0000 == 0xbadf0000 { return Err(HostError::Denied); }
    // Our admitted DMA window is below 40 bits; preserve unrelated high bits.
    let high = high & 0xff000000;
    let low = (address >> 8) as u32;
    r.write(0xc40, high)?;
    r.write(0xc10, low)?;
    if r.read(0xc40)? != high || r.read(0xc10)? != low { return Err(HostError::Mapping); }
    Ok(())
}
