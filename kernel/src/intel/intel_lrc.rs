//! Xe-LPG RCS initial logical-register context, CPU-owned construction only.
//! Based on Intel's mtl_rcs_offsets / __lrc_init_regs hardware layout.
//! This initial restore skeleton is not a complete engine initialization:
//! engine workarounds, full ADS and golden state must precede submission.
#![forbid(unsafe_code)]
pub const HARDWARE_BYTES:usize=14*4096;
pub const CLIENT_STATE_BYTES:usize=HARDWARE_BYTES-4096;
pub const INDIRECT:usize=HARDWARE_BYTES;
pub const PER_CONTEXT:usize=INDIRECT+4096;
pub const BYTES:usize=PER_CONTEXT+4096;
pub const VCS_BYTES: usize = 2 * 4096;
pub const GGTT:u64=0x0700_0000;
pub const RING_GGTT:u64=0x0710_0000;
pub const RING_BYTES:usize=4096;
#[derive(Debug,PartialEq,Eq)]
pub enum Error{Size,Address,Ring,Overlap,Identity}
/// GuC 70 single-context registration payload. Work-queue fields belong only
/// to multi-LRC contexts and remain zero. This action does not schedule it.
pub fn registration(id:u32,lrca:u32)->Result<[u32;11],Error>{
    engine_registration(id, lrca, 0)
}
pub fn vcs_registration(id:u32,lrca:u32)->Result<[u32;11],Error>{
    engine_registration(id, lrca, 1)
}
fn engine_registration(id:u32,lrca:u32,class:u32)->Result<[u32;11],Error>{
    if id>=65535 || !matches!(lrca&4095, 0x119 | 0x11d) || lrca&!4095==0{return Err(Error::Identity);}
    Ok([1,id,class,1,0,0,0,0,0,lrca,0])
}
fn span(base:u64,bytes:usize)->Result<core::ops::Range<u64>,Error>{
    let end=base.checked_add(bytes as u64).ok_or(Error::Address)?;
    if base==0 || base%4096!=0 || end>1<<32{return Err(Error::Address);}
    Ok(base..end)
}
/// The caller provides verified IP identity, distinct retained GGTT spans and
/// an owned DMA PML4 address. Ring starts empty; no hardware command is issued.
pub fn initialize(image:&mut[u8],ggtt:u64,ring:u64,ring_bytes:usize,pml4:u64,
    arch:u16,release:u8)->Result<u32,Error>{
    if !matches!((arch, release), (12, 74) | (30, 0)) { return Err(Error::Identity); }
    if image.len()!=BYTES{return Err(Error::Size);}
    initialize_registers(image, ggtt, ring, ring_bytes, pml4, false, arch == 30)
}

#[cfg(test)]
pub fn initialize_vcs0(image: &mut [u8], ggtt: u64, ring: u64, pml4: u64) -> Result<u32, Error> {
    initialize_vcs0_for(image, ggtt, ring, pml4, false)
}

pub fn initialize_vcs0_for(image: &mut [u8], ggtt: u64, ring: u64, pml4: u64, xe3: bool) -> Result<u32, Error> {
    if image.len() != VCS_BYTES { return Err(Error::Size); }
    initialize_registers(image, ggtt, ring, RING_BYTES, pml4, true, xe3)
}

fn initialize_page1(regs: &mut [u8], ggtt: u64, ring: u64, ring_bytes: usize, pml4: u64, vcs: bool, xe3: bool) {
    let put=|regs:&mut[u8],at:usize,value:u32|regs[at*4..at*4+4].copy_from_slice(&value.to_le_bytes());
    let engine_base = if vcs { 0x1c0000 } else { 0x2000 };
    let mut group=|at:usize,posted:bool,offsets:&[u32]|{
        put(regs,at,(0x22<<23)|(1<<19)|if posted{1<<12}else{0}|(2*offsets.len() as u32-1));
        for (i,offset) in offsets.iter().enumerate(){put(regs,at+1+i*2,engine_base+offset);}
    };
    group(1,true,&[0x244,0x034,0x030,0x038,0x03c,0x168,0x140,0x110,
        0x1c0,0x1c4,0x1c8,0x180,0x2b4,0x120,0x124]);
    if xe3 {
        // Xe3 (Panther Lake) LRC group 2 uses 0x3ac and 0x108 in place of 0x28c/0x288.
        group(0x21,true,&[0x3a8,0x3ac,0x108,0x284,0x280,0x27c,0x278,0x274,0x270]);
    } else {
        group(0x21,true,&[0x3a8,0x28c,0x288,0x284,0x280,0x27c,0x278,0x274,0x270]);
    }
    if !vcs {
    group(0x36,true,&[0x5a8,0x5ac]);
    group(0x41,false,&[0x0c8]);
    }
    put(regs,if vcs {0x34} else {0x44},(0x0a<<23)|1); // initial restore batch end
    put(regs,3,0x0009_0009); // masked inhibit synchronous switch + first restore
    put(regs,9,ring as u32);
    put(regs,11,(ring_bytes as u32-4096)|1);
    put(regs,0x31,(pml4>>32) as u32);
    put(regs,0x33,pml4 as u32);
    put(regs,0x71,1<<24); // masked clear STOP_RING
    if !vcs && !xe3 {
        let indirect=ggtt as u32+INDIRECT as u32;
        put(regs,0x13,(ggtt as u32+PER_CONTEXT as u32)|5); // force + valid
        put(regs,0x15,indirect|2); // two 64-byte cache lines
        put(regs,0x17,0xd<<6); // Gen12 indirect context restore offset
    }
}

fn initialize_registers(image: &mut [u8], ggtt: u64, ring: u64, ring_bytes: usize,
    pml4: u64, vcs: bool, xe3: bool) -> Result<u32, Error> {
    if ring_bytes<4096 || ring_bytes>512*4096 || ring_bytes%4096!=0{return Err(Error::Ring);}
    let context=span(ggtt,image.len())?;let commands=span(ring,ring_bytes)?;
    if context.start<commands.end && commands.start<context.end{return Err(Error::Overlap);}
    if pml4==0 || pml4%4096!=0 || pml4>=1<<40{return Err(Error::Address);}
    image.fill(0);
    initialize_page1(&mut image[4096..8192], ggtt, ring, ring_bytes, pml4, vcs, xe3);
    if vcs { return Ok(ggtt as u32 | if xe3 { 0x119 } else { 0x11d }); }
    let put=|regs:&mut[u8],at:usize,value:u32|regs[at*4..at*4+4].copy_from_slice(&value.to_le_bytes());
    let indirect=ggtt as u32+INDIRECT as u32;
    if !xe3 {
    // IP 12.74 RCS: timestamp restore, command-buffer control, scratch GPR
    // restore, then AUX invalidation (this platform has no flat CCS).
    // DG2-only and 12.70/12.71 early-stepping watermarks do not apply.
    let lrm=(0x29<<23)|2|(1<<22)|(1<<19);
    let lrr=(0x2a<<23)|1|(1<<18)|(1<<19);
    let state=ggtt as u32+4096;
    let commands=[
        lrm,0x600,state+0x23*4,0,
        lrr,0x600,0x3a8,lrr,0x600,0x3a8,
        lrm,0x600,state+0xc7*4,0,lrr,0x600,0x84,
        lrm,0x600,state+0x85*4,0,
        (0x22<<23)|1|(1<<17),0x4208,1,
        (0x1c<<23)|3|(1<<16)|(1<<15)|(4<<12),0,0x4208,0,0,
    ];
    for (i,value) in commands.into_iter().enumerate(){put(&mut image[INDIRECT..PER_CONTEXT],i,value);}
    // Zero padding completes the indirect batch's 128-byte extent; no END
    // there because hardware executes its length. PER_CTX_BB requires END and
    // executes privileged on every context restore, ensuring context-saved
    // IP 12.74 masked workarounds survive LRC resets and RC6 restores:
    //   0x209c RING_MI_MODE:          clear TGL_NESTED_BB_EN (bit 12)
    //   0x6208 CHICKEN_RASTER_2:      TBIMR_FAST_CLIP (bit 5)
    //   0x7004 CACHE_MODE_1:          Wa_18019271663 MSAA_OPTIMIZATION_REDUC_DISABLE (bit 11)
    //   0x7044 XEHP_PSS_CHICKEN:      Wa_14019877138 FD_END_COLLECT (bit 5)
    //   0x7304 COMMON_SLICE_CHICKEN3: StateCachePerfFixDisabled (bit 13, enables rt_change_needs_flush=false)
    let per_ctx = [
        0u32,
        (0x22 << 23) | (2 * 5 - 1),
        0x209c, 0x1000_0000,
        0x6208, 0x0020_0020,
        0x7004, 0x0800_0800,
        0x7044, 0x0020_0020,
        0x7304, 0x2000_2000,
        0,
        0x0a << 23,
    ];
    for (i, value) in per_ctx.into_iter().enumerate() {
        put(&mut image[PER_CONTEXT..], i, value);
    }
    }
    // Retained predication-disable helper, used by future request batches.
    // It sits outside the indirect batch extent and cannot run accidentally.
    let predicate=indirect+4096-8;
    let store=(0x20<<23)|2|(1<<22);
    let helper=[store,predicate,0,0,(0x0a<<23)|(1<<15),0x01<<23,
        store,predicate,0,1,0x0a<<23];
    for (i,value) in helper.into_iter().enumerate(){put(&mut image[INDIRECT+2048..PER_CONTEXT],i,value);}
    // 48-bit PPGTT, privileged, valid. Xe3 uses 0x119 (no FORCE_RESTORE bit 2);
    // MTL/ARL uses 0x11d. Priority is chosen by the registration owner.
    Ok(ggtt as u32 | if xe3 { 0x119 } else { 0x11d })
}

/// Build a clean initial hardware LRC state (pages 1..14) for a fresh client
/// sharing the same ring/PML4, preserving the live ring HEAD and TAIL.
#[cfg(test)]
pub fn reset_client_state(
    state: &mut [u8],
    ggtt: u64,
    ring: u64,
    ring_bytes: usize,
    pml4: u64,
    live_head: u32,
    live_tail: u32,
) -> Result<(), Error> {
    reset_client_state_for(state, ggtt, ring, ring_bytes, pml4, live_head, live_tail, false)
}

pub fn reset_client_state_for(
    state: &mut [u8],
    ggtt: u64,
    ring: u64,
    ring_bytes: usize,
    pml4: u64,
    live_head: u32,
    live_tail: u32,
    xe3: bool,
) -> Result<(), Error> {
    if state.len() != CLIENT_STATE_BYTES { return Err(Error::Size); }
    if ring_bytes < 4096 || ring_bytes > 512 * 4096 || ring_bytes % 4096 != 0 { return Err(Error::Ring); }
    let context = span(ggtt, BYTES)?;
    let commands = span(ring, ring_bytes)?;
    if context.start < commands.end && commands.start < context.end { return Err(Error::Overlap); }
    if pml4 == 0 || pml4 % 4096 != 0 || pml4 >= 1 << 40 { return Err(Error::Address); }
    state.fill(0);
    initialize_page1(&mut state[..4096], ggtt, ring, ring_bytes, pml4, false, xe3);
    state[5 * 4..6 * 4].copy_from_slice(&live_head.to_le_bytes());
    state[7 * 4..8 * 4].copy_from_slice(&live_tail.to_le_bytes());
    Ok(())
}

/// Copy live shared-ring executive registers (`RING_HEAD`, `RING_TAIL`,
/// `RING_START`, `RING_CTL`) from an outgoing hardware-saved LRC into the
/// incoming client's saved LRC, preserving all per-client 3D/compute state.
pub fn transfer_ring_state(incoming: &mut [u8], outgoing: &[u8]) -> Result<(), Error> {
    if incoming.len() != CLIENT_STATE_BYTES || outgoing.len() != CLIENT_STATE_BYTES {
        return Err(Error::Size);
    }
    for dword in [5usize, 7, 9, 11] {
        let range = dword * 4..(dword + 1) * 4;
        incoming[range.clone()].copy_from_slice(&outgoing[range]);
    }
    Ok(())
}

/// First RCS workload: ordered PPGTT post-sync write, user interrupt, then arbitration.
/// The zero-initialized destination must be a retained writable mapping.
pub fn completion_commands(address:u64,value:u32)->Result<[u32;8],Error>{
    if address==0 || address&7!=0 || address>=(1u64<<48){return Err(Error::Address);}
    Ok([0x7a000004,(1<<20)|(1<<14),address as u32,(address>>32) as u32,value,0,
        0x02<<23,0x05<<23])
}

/// Xe-LPG batch dispatch, including the predicate restore/disable workaround.
/// The batch is PPGTT; the retained workaround helper is GGTT. Completion
/// follows return from both batches, with no CPU fabrication of the receipt.
#[allow(dead_code)]
pub fn batch_commands(batch:u64,address:u64,value:u64)->Result<[u32;40],Error>{
    if batch==0 || batch&7!=0 || batch>=1u64<<48{return Err(Error::Address);}
    if address>=1u64<<32{return Err(Error::Address);}
    let indirect=GGTT as u32+INDIRECT as u32;
    let mut words=retirement_packet(address,value)?;
    // The GPU publishes the request identity before entering the user batch.
    // Offset 128 in the private GGTT status page is separate from both completion slots.
    let started=(address as u32 & !4095)+128;
    words[..6].copy_from_slice(&[(0x20<<23)|(1<<22)|(1<<21)|3,started,0,value as u32,(value>>32) as u32,0]);
    words[6..18].copy_from_slice(&[
        0x04000001, // MI_ARB_ON_OFF enable
        (0x29<<23)|2|(1<<22)|(1<<19),0x3b8,indirect+4096-8,0,
        (0x31<<23)|1|(1<<8),batch as u32,(batch>>32) as u32,
        (0x31<<23)|1,indirect+2048,0,
        0x04000000, // MI_ARB_ON_OFF disable
    ]);
    // Wa_14016712196 (12.70..12.74): depth-flush dummy before the real
    // cache flush. Batch stores may remain in GPU caches; CS stall alone is
    // not a CPU visibility barrier for the batch data or the receipt line.
    words[18..24].copy_from_slice(&[0x7a000004,1,0,0,0,0]);
    // Match the completion contract: drain caches first, then write the
    // receipt with a separate PIPE_CONTROL to the kernel GGTT status page.
    // PPGTT TLBs are invalidated explicitly via GuC on unmap/switch, not per batch.
    words[24..30].copy_from_slice(&[0x7a000204,0x101010a1,0,0,0,0]);
    Ok(words)
}

/// Pipelined intra-client Vulkan batch dispatch: omits the redundant full GPU
/// cache drain (`0x101010a1`) because ANV emits exact Vulkan barrier flushes
/// inside its command buffers. Cross-client switches and unbinds emit
/// `cache_flush_packet` to drain all caches before ownership changes.
#[allow(dead_code)]
pub fn pipelined_batch_commands(batch:u64,address:u64,value:u64)->Result<[u32;40],Error>{
    let mut words=batch_commands(batch,address,value)?;
    words[18..30].fill(0);
    Ok(words)
}

/// Standalone full GPU cache drain (`Wa_14016712196` + `0x101010a1`) followed
/// by a post-sync receipt write and user interrupt. Issued once at cross-client
/// switch or unbind boundaries after pipelined batches.
#[allow(dead_code)]
pub fn cache_flush_packet(address:u64,value:u64)->Result<[u32;40],Error>{
    let mut words=retirement_packet(address,value)?;
    words[18..24].copy_from_slice(&[0x7a000004,1,0,0,0,0]);
    words[24..30].copy_from_slice(&[0x7a000204,0x101010a1,0,0,0,0]);
    Ok(words)
}

/// Signal a receipt after an ordered prefix that already drained its batch caches.
#[allow(dead_code)]
pub fn retirement_packet(address:u64,value:u64)->Result<[u32;40],Error>{
    if address>=1u64<<32{return Err(Error::Address);}
    let mut completion=completion_commands(address,value as u32)?;
    completion[5]=(value>>32) as u32;
    let mut words=[0;40];
    completion[1]|=(1<<24)|(1<<7); // GGTT + FLUSH_ENABLE on status write
    // Batch dispatch disabled arbitration while draining/retiring. Re-enable
    // it after the receipt IRQ, then provide a preemption point. Without this
    // GuC can consume another kick while RCS remains at the previous tail.
    completion[7]=0x04000001;
    words[30..38].copy_from_slice(&completion);
    words[38]=0x02800000; // MI_ARB_CHECK; final zero is MI_NOOP

    Ok(words)
}
/// VCS fetches the batch through its process page table. On return,
/// Drain XCS before the separate post-sync write, then permit arbitration.
/// Each 64-byte packet fits wholly inside the page-sized ring at wrap.
pub fn vcs_batch_commands(batch: u64, fence: u64, value: u32) -> Result<[u32; 16], Error> {
    if batch == 0 || batch & 7 != 0 || batch >= 1 << 48 ||
       fence == 0 || fence & 7 != 0 || fence >= 1 << 32 {
        return Err(Error::Address);
    }
    Ok([0x04000001, (0x31 << 23) | (1 << 8) | 1, batch as u32, (batch >> 32) as u32,
        (0x26 << 23) | 2, 0, 0, 0,
        (0x26 << 23) | (1 << 14) | 2, fence as u32 | 4, 0, value,
        0x02 << 23, 0x04000001, 0x05 << 23, 0])
}

/// A diagnostic batch used to prove PPGTT instruction fetch and return to
/// the ring. The CPU stores this immediate in command memory, not its target.
pub fn store_batch(address:u64,value:u32)->Result<[u32;5],Error>{
    if address==0 || address&3!=0 || address>=1u64<<48{return Err(Error::Address);}
    Ok([(0x20<<23)|2,address as u32,(address>>32) as u32,value,0x0a<<23])
}
