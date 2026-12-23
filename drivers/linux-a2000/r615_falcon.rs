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
//! GA106 SEC2 Booter and GSP EXEC_HS_BINARY handoff. Register sequence
//! from AluminOS nvidia_falcon.rs and nvidia_probe.rs. The caller retains
//! all DMA mappings until quiescence, including on a failed handoff.
#![forbid(unsafe_code)]

use super::{r615_args::Booter, r615_wire::HsBinary};
use crate::driver::Bar0;
use kernel::{
    io::{poll::read_poll_timeout, Io},
    prelude::*,
    sync::barrier::{dma_mb, Full},
    time::Delta,
};

const GSP: usize = 0x110000;
const SEC2: usize = 0x840000;
const GC6: usize = 0x118000;
const REG_TIMEOUT: Delta = Delta::from_millis(100);
const BOOT_TIMEOUT: Delta = Delta::from_millis(5000);
const DMA_END: u64 = 1 << 40;

fn read(bar: Bar0<'_>, addr: usize) -> Result<u32> {
    let v = bar.try_read32(addr)?;
    if v == u32::MAX || v & 0xffff0000 == 0xbadf0000 {
        pr_err!(
            "GA106 Falcon inaccessible register {:#x} = {:#x}\n",
            addr,
            v
        );
        return Err(EIO);
    }
    Ok(v)
}

fn poll(bar: Bar0<'_>, addr: usize, mask: u32, value: u32, timeout: Delta) -> Result {
    let mut last = 0;
    read_poll_timeout(
        || {
            last = read(bar, addr)?;
            Ok(last)
        },
        |v| *v & mask == value,
        Delta::from_micros(10),
        timeout,
    )
    .map_err(|e| {
        pr_err!(
            "GA106 Falcon poll {:#x} last={:#x} mask={:#x} want={:#x}\n",
            addr,
            last,
            mask,
            value
        );
        e
    })?;
    Ok(())
}

struct Falcon<'a> {
    bar: Bar0<'a>,
    base: usize,
}

impl Falcon<'_> {
    fn rd(&self, reg: usize) -> Result<u32> {
        read(self.bar, self.base + reg)
    }

    fn wr(&self, reg: usize, v: u32) -> Result {
        self.bar.try_write32(v, self.base + reg)
    }

    fn wait(&self, reg: usize, mask: u32, value: u32, timeout: Delta) -> Result {
        poll(self.bar, self.base + reg, mask, value, timeout)
    }

    fn reset(&self) -> Result {
        // RESET_READY is unreliable on GA10x. Only the 150 us readiness
        // timeout may be ignored. A failed MMIO read still aborts the boot.
        match read_poll_timeout(
            || self.rd(0xf4),
            |v| *v & (1 << 31) != 0,
            Delta::ZERO,
            Delta::from_micros(150),
        ) {
            Err(e) if e != ETIMEDOUT => return Err(e),
            _ => {}
        }
        let engine = self.rd(0x3c0)?;
        for v in [engine | 1, engine & !1] {
            self.wr(0x3c0, v)?;
            for _ in 0..10 {
                self.rd(0x3c0)?;
            }
        }
        self.wait(0xf4, 1 << 12, 0, REG_TIMEOUT)
    }

    fn prepare(&self) -> Result {
        self.reset()?;
        // If RISC-V owns the core, select Falcon and wait for acknowledgement.
        if self.rd(0x1668)? & 0x10 != 0 {
            self.wr(0x1668, 0)?;
            self.wait(0x1668, 0x11, 1, REG_TIMEOUT)?;
        }
        self.wr(0x624, self.rd(0x624)? | 0x80)?;
        self.wr(0x10c, 0)?;
        // FBIF physical, coherent system memory, context zero.
        let trans = (self.rd(0x600)? & !7) | 5;
        self.wr(0x600, trans)?;
        if self.rd(0x600)? != trans || self.rd(0x624)? & 0x80 == 0 {
            return Err(EIO);
        }
        Ok(())
    }

    /// One contiguous region in 256-byte transfers, serialized on DMACMD.
    fn transfer(&self, address: u64, source: u32, dest: u32, bytes: u32, imem: bool) -> Result {
        if address == 0
            || address >= DMA_END
            || address & 255 != 0
            || bytes == 0
            || (source | dest | bytes) & 255 != 0
            || u64::from(source) + u64::from(bytes) > DMA_END - address
            || source.checked_add(bytes).is_none()
            || u64::from(dest) + u64::from(bytes) > 65536
        {
            return Err(EINVAL);
        }
        self.wait(0x118, 3, 2, REG_TIMEOUT)?;
        for i in (0..bytes).step_by(256) {
            self.wr(0x110, (address >> 8) as u32)?;
            self.wr(0x128, (address >> 40) as u32)?;
            self.wr(0x114, dest + i)?;
            self.wr(0x11c, source + i)?;
            self.wr(0x118, if imem { 0x614 } else { 0x600 })?;
            self.wait(0x118, 3, 2, REG_TIMEOUT)?;
        }
        Ok(())
    }

    fn authenticate(&self, signature: u32, engine: u32, ucode: u32) -> Result {
        self.wr(0x1210, signature)?;
        self.wr(0x119c, engine)?;
        self.wr(0x1198, ucode)?;
        self.wr(0x1180, 1)
    }

    fn mailbox(&self, args: u64) -> Result {
        self.wr(0x40, args as u32)?;
        self.wr(0x44, (args >> 32) as u32)
    }

    fn start(&self) -> Result {
        let reg = if self.rd(0x100)? & 0x40 != 0 {
            0x130
        } else {
            0x100
        };
        self.wr(reg, 2)
    }

    fn execute(&self, entry: u32) -> Result {
        self.wr(0x104, entry)?;
        self.start()?;
        self.wait(0x100, 0x10, 0x10, BOOT_TIMEOUT)
    }

    fn check_mailbox(&self) -> Result {
        let value = self.rd(0x40)?;
        if value != 0 {
            pr_err!(
                "GA106 SEC2 boot failed mailbox={:#x} cpu={:#x}\n",
                value,
                self.rd(0x100)?
            );
            return Err(EIO);
        }
        Ok(())
    }
}

/// Run BooterLoad with the WPR metadata DMA address, or BooterUnload with
/// 0xff in both mailboxes (normal unload without suspend/resume metadata).
pub(super) fn run_booter(bar: Bar0<'_>, firmware: &Booter<'_>, dma: u64, args: u64) -> Result {
    if dma == 0
        || dma & 255 != 0
        || dma >= DMA_END
        || firmware.image.len() as u64 > DMA_END - dma
        || (args != 0x000000ff000000ff && (args == 0 || args & 4095 != 0 || args >= DMA_END))
    {
        return Err(EINVAL);
    }
    let sec2 = Falcon { bar, base: SEC2 };
    let boot0 = read(bar, 0)?;
    sec2.prepare()?;
    sec2.wr(0x84, boot0)?;
    dma_mb(Full);
    sec2.transfer(
        dma,
        firmware.code_offset as u32,
        0,
        firmware.code_bytes as u32,
        true,
    )?;
    sec2.transfer(
        dma,
        firmware.data_offset as u32,
        0,
        firmware.data_bytes as u32,
        false,
    )?;
    sec2.authenticate(
        (firmware.signature_offset - firmware.data_offset) as u32,
        firmware.engine_mask,
        firmware.ucode_id,
    )?;
    sec2.mailbox(args)?;
    sec2.execute(firmware.code_offset as u32)?;
    sec2.check_mailbox()
}

/// The caller has validated the EXEC_HS_BINARY payload against the non-WPR
/// VRAM limit and consumed the message slot before handing over the GSP.
pub(super) fn run_hs_binary(bar: Bar0<'_>, hs: &HsBinary, args: u64, version: u32) -> Result {
    if args == 0 || args & 4095 != 0 || args >= DMA_END {
        return Err(EINVAL);
    }
    let gsp = Falcon { bar, base: GSP };
    let sec2 = Falcon { bar, base: SEC2 };
    gsp.wait(0x40, 1 << 31, 1 << 31, BOOT_TIMEOUT)?;
    gsp.prepare()?;
    // The HS binary is in local VRAM. Switch FBIF from sysmem to physical FB.
    let trans = (gsp.rd(0x600)? & !(7 | 1 << 16)) | 4;
    gsp.wr(0x600, trans)?;
    if gsp.rd(0x600)? != trans {
        return Err(EIO);
    }
    gsp.transfer(hs.imem, hs.code_va, hs.code_pa, hs.code_bytes, true)?;
    gsp.transfer(hs.dmem, 0, hs.data_pa, hs.data_bytes, false)?;
    gsp.authenticate(hs.signature, 0x400, hs.ucode)?;
    gsp.wr(0x40, 0xfe)?;
    gsp.execute(hs.code_va)?;
    gsp.reset()?;
    gsp.wr(0x1668, 0x111)?;
    gsp.mailbox(args)?;
    // Resume the resident SEC2 image, preserving its vector and memory.
    sec2.start()?;
    poll(bar, GC6 + 0xf8, 1 << 26, 1 << 26, BOOT_TIMEOUT)?;
    sec2.check_mailbox()?;
    gsp.wr(0x80, version)?;
    let state = gsp.rd(0x1388)?;
    if state & 0x80 == 0 {
        pr_err!("GA106 GSP after HS callback riscv={:#x}\n", state);
        return Err(EIO);
    }
    Ok(())
}
