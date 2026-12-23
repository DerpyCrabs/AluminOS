// SPDX-License-Identifier: GPL-2.0
//! GA106 GR0 RM parameters for a restricted C56F channel, NVIDIA 615.78.08.
//! Bind the external VA root and allocate group, context share and channel.
//! Promote the mapped, zeroed GR buffers before the first C797/C7C0 allocation.
//! The transport owns RM handles and retains backing through channel teardown.
#![forbid(unsafe_code)]

use super::{compute_channel as rm, outputs, rm_pte::Block};

pub(crate) const GRAPHICS_CLASS: u32 = 0xc797;
pub(crate) const COMPUTE_CLASS: u32 = 0xc7c0;
pub(crate) const NVDEC_CLASS: u32 = 0xc7b0; // NVC7B0_VIDEO_DECODER
pub(crate) const NVENC_CLASS: u32 = 0xc7b7; // NVC7B7_VIDEO_ENCODER
pub(crate) const OFA_CLASS: u32 = 0xc7fa; // NVC7FA_VIDEO_OFA
pub(crate) const NVDEC0: u32 = 0x13; // NV2080_ENGINE_TYPE_NVDEC0
pub(crate) const NVENC0: u32 = 0x1b; // NV2080_ENGINE_TYPE_NVENC0
pub(crate) const OFA0: u32 = 0x33; // NV2080_ENGINE_TYPE_OFA0
const GR0: u32 = 1; // NV2080_ENGINE_TYPE_GRAPHICS

// ctrl2080internal.h: direct physical GR message IDs, not the host KGR
// proxy controls 0x20800a32 and 0x20800a48. Eight engines, GR0 is slot 0.
pub(crate) const BUFFER_INFO: u32 = 0x20800a33;
pub(crate) const BUFFER_BYTES: usize = 8 * 26 * 8;
pub(crate) const PDB_PROPERTIES: u32 = 0x20800a47;
pub(crate) const PDB_BYTES: usize = 8;
pub(crate) const GR_INFO: u32 = 0x20801228;
pub(crate) const GR_BYTES: usize = 528; // 63 pairs, alignment, route
const MAX_SUBCONTEXT_COUNT: u32 = 0x2c;
pub(crate) const PROMOTE_CTX: u32 = 0x2080012b;
pub(crate) const PROMOTE_BYTES: usize = 48 + 16 * 32;

// Keep discovery and setup on the same opt-in. Only advertise support
// after every graphics channel has completed its own context bind.
pub(crate) const ENABLE_ZCULL: bool = true;
pub(crate) const FIFO_CONTEXT_PROPERTIES: u32 = 0x00801707;
pub(crate) const ZCULL_BIND: u32 = 0x20801208;
const GRAPHICS_ZCULL: usize = 8; // ctrl0080fifo.h engine property

fn get(p: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([p[i], p[i + 1], p[i + 2], p[i + 3]])
}

fn put(p: &mut [u8], i: usize, value: u32) {
    p[i..i + 4].copy_from_slice(&value.to_le_bytes());
}

/// Reuse the R615 allocation layouts. Only the group and the channel select
/// GR0. The sibling's context(), class_query() and schedule() are unchanged.
pub(crate) fn group(vaspace: u32) -> Option<[u8; 28]> {
    let mut p = rm::group(vaspace)?;
    put(&mut p, 12, GR0);
    Some(p)
}

pub(crate) fn channel(
    context: u32,
    chid: u32,
    fifo_va: u64,
    instance_vram: u64,
    userd_vram: u64,
    methods_dma: u64,
    method_bytes: u32,
) -> Option<[u8; 376]> {
    let mut p = rm::channel(
        context,
        chid,
        fifo_va,
        instance_vram,
        userd_vram,
        methods_dma,
        method_bytes,
    )?;
    rm::restrict(&mut p);
    put(&mut p, 136, GR0);
    Some(p)
}

const PROMOTE_FAULT_METHOD_BUFFERS: u32 = 0xa06c010a;
const METHOD_PARAMS: usize = 88;

/// Private GA106 fault replay storage, one pin per runqueue for the entire TSG.
pub struct FaultMethods<B> {
    group: u32,
    space: u32,
    engine: u32,
    blocks: [B; 2],
    bytes: u32,
}

/// R615 kernel_channel_group_api.c promotes both buffers after ALLOC and
/// before any CTXSHARE. Use the supported FB aperture for the two scrubbed,
/// CPU-inaccessible blocks. No address supplied by the RM client is accepted.
pub(crate) fn icd_group<B: Block>(
    q: &mut impl outputs::Transport,
    group: u32,
    space: u32,
    engine: u32,
    blocks: [B; 2],
) -> Result<FaultMethods<B>, outputs::Error> {
    use outputs::{Error, CONTROL};
    // MULTIPLE_VASPACES allows a group without an initial VA. Every
    // context share still needs an explicit, owned physical space.
    let mut params = [0; 28];
    put(&mut params, 8, space);
    put(&mut params, 12, engine);
    let [a, b] = blocks.each_ref().map(Block::private_base);
    let (Some(a), Some(b)) = (a, b) else {
        return Err(Error::Buffer);
    };
    if group == 0
        || group == space
        || a == b
        || [a, b]
            .iter()
            .any(|&p| p == 0 || p & 65535 != 0 || p >= 1 << 37)
    {
        return Err(Error::Buffer);
    }

    let mut scratch = [0; CONTROL + METHOD_PARAMS];
    let bytes = rm::method_bytes(outputs::object_control(
        q,
        &mut scratch,
        outputs::OBJECTS[2].1,
        rm::GET_METHOD_SIZE,
        4,
        |_| Ok(()),
    )?)
    .filter(|&n| n <= 65536)
    .ok_or(Error::Reply)?;
    outputs::child(q, outputs::DEVICE, group, rm::GROUP_CLASS, &params)?;
    let promoted = outputs::object_control(
        q,
        &mut scratch,
        group,
        PROMOTE_FAULT_METHOD_BUFFERS,
        METHOD_PARAMS,
        |p| {
            for (i, base) in [a, b].into_iter().enumerate() {
                let at = i * 32;
                p[at..at + 8].copy_from_slice(&base.to_le_bytes());
                put(p, at + 8, bytes); // exact size, not the backing capacity
                put(p, at + 16, 1); // alignment
                put(p, at + 24, 2); // ADDR_FBMEM
                put(p, at + 28, 0); // NV_MEMORY_CACHED
            }
            // bar2Addr[2] is zero outside full SR-IOV.
            put(p, 80, 2);
            Ok(())
        },
    );
    if let Err(e) = promoted {
        if outputs::free(q, group).is_err() {
            // The GSP may have installed the descriptors before losing
            // its reply. Never reuse their pages without a FREE ack.
            core::mem::forget(blocks);
        }
        return Err(e);
    }
    Ok(FaultMethods {
        group,
        space,
        engine,
        blocks,
        bytes,
    })
}

/// RM client channel. All DMA addresses originate in checked kernel
/// allocations. GA106 uses 512-byte USERD slots within 4 KiB pages.
pub(crate) fn icd_channel(
    ctx: u32,
    engine: u32,
    subctx: u32,
    queue_flags: u32,
    chid: u32,
    fifo: u64,
    entries: u32,
    instance: u64,
    userd: u64,
    group: u32,
    methods: &FaultMethods<impl Block>,
    notifier: u64,
    error_bytes: u64,
) -> Option<[u8; 376]> {
    // R615 kchannelAllocMem_GM107 validates SCG/thread and runqueue
    // separately from the share's VEID. CUDA uses both runqueues in
    // one share. Never let the caller set any other GSP channel flags.
    let runqueue = match (engine, subctx, queue_flags) {
        (_, 0, 0) if channel_engine(engine) => 0,
        (GR0, 1..=63, 0) => 0,
        (GR0, 0..=63, 0x10) | (GR0, 1..=63, 0x1000_0010) => 1,
        _ => return None,
    };
    if !entries.is_power_of_two()
        || !(512..=32768).contains(&entries)
        || fifo.checked_add(u64::from(entries) * 8)? > 1 << 40
        || instance & 65535 != 0
        || group != methods.group
        || engine != methods.engine
        || userd & 511 != 0
        || (userd >> 9) & 7 != u64::from(chid & 7)
        || userd >> 16 == instance >> 16
        || notifier == 0
        || notifier & 15 != 0
        || error_bytes < 32
        || error_bytes & 15 != 0
        || notifier.checked_add(error_bytes)? > 1 << 40
    {
        return None;
    }
    let method = methods.blocks[runqueue].private_base()?;
    if method == instance || method >> 16 == userd >> 16 {
        return None;
    }
    let mut p = if ctx == 0 {
        if methods.space == 0 || !matches!(engine, 11 | 12 | NVDEC0 | NVENC0) {
            return None;
        }
        rm::inherited_copy_channel(chid, fifo, instance, userd & !4095, method, methods.bytes)?
    } else {
        let mut p = channel(ctx, chid, fifo, instance, userd & !4095, method, methods.bytes)?;
        put(&mut p, 136, engine);
        p
    };
    put(&mut p, 16, entries);
    let flags = get(&p, 20) | queue_flags;
    put(&mut p, 20, flags);
    p[176..184].copy_from_slice(&userd.to_le_bytes());
    put(&mut p, 192, 2); // USERD in framebuffer, WC BAR1
    put(&mut p, 196, 2);
    put(&mut p, 240, 2); // same FB descriptor as TSG promotion
    put(&mut p, 244, 0);
    put(&mut p, 252, (2 << 2) | (1 << 4)); // user, CTXDMA, no ECC notifier
    p[256..264].copy_from_slice(&notifier.to_le_bytes());
    p[264..272].copy_from_slice(&error_bytes.to_le_bytes());
    put(&mut p, 272, 1); // pinned host memory, WB
    Some(p)
}

#[cfg(test)]
mod icd_tests {
    use super::*;
    use core::cell::Cell;
    use outputs::{Error, Function, Transport, CONTROL};

    const GROUP: u32 = 0xd1000004;
    const BASES: [u64; 2] = [0x104000000, 0x105000000];
    struct Pin<'a>(u64, &'a Cell<usize>);

    impl Block for Pin<'_> {
        fn private_base(&self) -> Option<u64> {
            Some(self.0)
        }
    }

    impl Drop for Pin<'_> {
        fn drop(&mut self) {
            self.1.set(self.1.get() + 1);
        }
    }

    struct Queue {
        bytes: u32,
        engine: u32,
        space: u32,
        calls: Vec<u32>,
        reject: bool,
        lose_free: bool,
    }

    impl Queue {
        fn new() -> Self {
            Self {
                bytes: 0x4020,
                engine: GR0,
                space: 0xd1000003,
                calls: Vec::new(),
                reject: false,
                lose_free: false,
            }
        }
    }

    impl Transport for Queue {
        fn exchange(&mut self, f: Function, p: &mut [u8]) -> Result<(), Error> {
            assert_eq!(get(p, 0), outputs::CLIENT);
            match f {
                Function::Alloc => {
                    assert_eq!((get(p, 4), get(p, 8)), (outputs::DEVICE, GROUP));
                    assert_eq!((get(p, 12), get(p, 20)), (0xa06c, 28));
                    assert_eq!((get(p, 40), get(p, 44)), (self.space, self.engine));
                    self.calls.push(0xa06c);
                }
                Function::Control if get(p, 8) == rm::GET_METHOD_SIZE => {
                    assert_eq!(get(p, 4), outputs::OBJECTS[2].1);
                    assert_eq!(&p[CONTROL..], &[0; 4]);
                    self.calls.push(rm::GET_METHOD_SIZE);
                    put(p, CONTROL, self.bytes);
                }
                Function::Control => {
                    assert_eq!((get(p, 4), get(p, 8), get(p, 16)), (GROUP, 0xa06c010a, 88));
                    self.calls.push(0xa06c010a);
                    let mut expected = [0u8; 88];
                    for (i, base) in BASES.into_iter().enumerate() {
                        let at = i * 32;
                        expected[at..at + 8].copy_from_slice(&base.to_le_bytes());
                        put(&mut expected, at + 8, self.bytes);
                        expected[at + 16] = 1;
                        expected[at + 24] = 2;
                    }
                    expected[80] = 2;
                    assert_eq!(&p[CONTROL..], &expected);
                    if self.reject {
                        put(p, 12, 0x56);
                    }
                }
                Function::Free => {
                    assert_eq!(get(p, 8), GROUP);
                    self.calls.push(GROUP);
                    if self.lose_free {
                        return Err(Error::Transport);
                    }
                }
            }
            Ok(())
        }
    }

    fn create<'a>(q: &mut Queue, drops: &'a Cell<usize>) -> Result<FaultMethods<Pin<'a>>, Error> {
        let engine = q.engine;
        icd_group(
            q,
            GROUP,
            q.space,
            engine,
            BASES.map(|base| Pin(base, drops)),
        )
    }

    #[test]
    fn multi_space_group_can_defer_va_selection_to_context_share() {
        let drops = Cell::new(0);
        let mut q = Queue::new();
        q.space = 0;
        drop(create(&mut q, &drops).unwrap());
        assert_eq!(q.calls, [rm::GET_METHOD_SIZE, 0xa06c, 0xa06c010a]);
        assert_eq!(drops.get(), 2);
    }

    #[test]
    fn fault_buffers_retain_both_pins_until_confirmed_retirement() {
        for lose_free in [false, true] {
            let drops = Cell::new(0);
            let mut q = Queue::new();
            q.reject = true;
            q.lose_free = lose_free;
            assert_eq!(
                create(&mut q, &drops).err(),
                Some(Error::Status(0xa06c010a, 0x56))
            );
            assert_eq!(q.calls, [rm::GET_METHOD_SIZE, 0xa06c, 0xa06c010a, GROUP]);
            assert_eq!(drops.get(), if lose_free { 0 } else { 2 });
        }
    }

    #[test]
    fn invalid_fault_size_or_storage_never_allocates_a_group() {
        for bytes in [0, 65537] {
            let drops = Cell::new(0);
            let mut q = Queue::new();
            q.bytes = bytes;
            assert_eq!(create(&mut q, &drops).err(), Some(Error::Reply));
            assert_eq!(q.calls, [rm::GET_METHOD_SIZE]);
            assert_eq!(drops.get(), 2);
        }
        for bad in [0, 4096, BASES[0], 1 << 37] {
            let drops = Cell::new(0);
            let mut q = Queue::new();
            let pins = [Pin(BASES[0], &drops), Pin(bad, &drops)];
            assert_eq!(
                icd_group(&mut q, GROUP, 1, GR0, pins).err(),
                Some(Error::Buffer)
            );
            assert!(q.calls.is_empty());
            assert_eq!(drops.get(), 2);
        }
    }

    #[test]
    fn assigned_client_cannot_replace_the_channel_descriptors() {
        let drops = Cell::new(0);
        let methods = create(&mut Queue::new(), &drops).unwrap();
        let make = |slot, offset: u64, bytes| {
            icd_channel(
                0xd1000005,
                GR0,
                0,
                0,
                slot,
                0x4020000,
                32768,
                0x2000000,
                0x3000000 + offset,
                GROUP,
                &methods,
                0x12345050,
                bytes,
            )
        };
        let p = make(71, 0x7fe00, 4016).unwrap();
        assert_eq!(get(&p, 16), 32768);
        assert_eq!(get(&p, 20), 0x608780);
        assert_eq!(get(&p, 176), 0x307fe00);
        assert_eq!(get(&p, 224), 0x4000000);
        assert_eq!(get(&p, 228), 1);
        assert_eq!(get(&p, 232), 0x4020);
        assert_eq!(get(&p, 240), 2);
        assert_eq!(get(&p, 244), 0);
        assert_eq!(get(&p, 252), 24);
        assert_eq!(get(&p, 264), 4016);
        assert!(make(70, 0x7fe00, 4016).is_none());
        assert!(make(71, 0x7fe01, 4016).is_none());
        assert!(make(71, 0x7fe00, 15).is_none());
    }

    #[test]
    fn async_compute_changes_thread_runqueue_and_method_descriptor_together() {
        let drops = Cell::new(0);
        let mut q = Queue::new();
        let methods = create(&mut q, &drops).unwrap();
        assert_eq!(q.calls, [rm::GET_METHOD_SIZE, 0xa06c, 0xa06c010a]);
        let make = |engine, subctx, flags| {
            icd_channel(
                0xd1000006, engine, subctx, flags, 71, 0x4020000, 32768, 0x2000000, 0x307fe00, GROUP,
                &methods, 0x12345050, 4016,
            )
        };
        let mut expected = make(GR0, 0, 0).unwrap();
        assert_eq!(make(GR0, 63, 0), Some(expected));
        put(&mut expected, 20, 0x608790);
        expected[224..232].copy_from_slice(&BASES[1].to_le_bytes());
        assert_eq!(make(GR0, 63, 0x10), Some(expected));
        put(&mut expected, 20, 0x10608790);
        for id in [1, 2, 63] {
            assert_eq!(make(GR0, id, 0x1000_0010), Some(expected));
        }
        for engine in [11, 12, OFA0] {
            assert!(make(engine, 0, 0).is_none());
        }
        for bad in [1, 0x1000_0000, 0x1000_0011, 0x2000_0010, 0xffff_ffff] {
            assert!(make(GR0, 63, bad).is_none());
        }
        assert!(make(GR0, 0, 0x1000_0010).is_none());
        assert!(make(GR0, 64, 0).is_none());
        assert!(make(9, 0, 0).is_none());
        assert!(icd_channel(
            0xd1000006,
            GR0,
            0,
            0,
            71,
            0x4020000,
            32768,
            0x2000000,
            0x307fe00,
            GROUP + 1,
            &methods,
            0x12345050,
            4016,
        )
        .is_none());
        assert_eq!(drops.get(), 0);
        drop(methods);
        assert_eq!(drops.get(), 2);
    }

    #[test]
    fn legacy_copy_inherits_only_a_matching_tsg_with_a_pdb() {
        for engine in [11, 12, GR0, OFA0] {
            for space in [0, 0xd1000003] {
                let drops = Cell::new(0);
                let mut q = Queue::new();
                q.engine = engine;
                q.space = space;
                let methods = create(&mut q, &drops).unwrap();
                let packet = icd_channel(
                    0, engine, 0, 0, 128, 0x200218000, 1024, 0x2000000, 0x301a000, GROUP,
                    &methods, 0x12345000, 4096,
                );
                if matches!(engine, 11 | 12) && space != 0 {
                    let p = packet.unwrap();
                    assert_eq!((get(&p, 24), get(&p, 28), get(&p, 136)), (0, 0, 0));
                    // Restricted user channel with CTXDMA error notifier.
                    assert_eq!((get(&p, 20), get(&p, 252)), (0x610080, 0x18));
                    assert_eq!(get(&p, 224), BASES[0] as u32);
                } else {
                    assert!(packet.is_none());
                }
            }
        }
    }

    #[test]
    fn direct_engines_require_matching_groups_and_synchronous_shares() {
        for engine in [11, 12, OFA0] {
            let drops = Cell::new(0);
            let mut q = Queue::new();
            q.engine = engine;
            let methods = create(&mut q, &drops).unwrap();
            let make = |target, subctx| {
                icd_channel(
                    0xd1000006, target, subctx, 0, 65, 0x7500000, 32768, 0x2000000, 0x307c200, GROUP,
                    &methods, 0x12345050, 4016,
                )
            };
            let p = make(engine, 0).unwrap();
            assert_eq!((get(&p, 20), get(&p, 136)), (0x608180, engine));
            assert_eq!(get(&p, 224), BASES[0] as u32);
            assert!(make(engine, 1).is_none());
            assert!(make(GR0, 0).is_none());
            assert!(make(0x3e, 0).is_none());
        }
    }
}

/// nvos.h NV_GR_ALLOCATION_PARAMETERS version 2. Both Ampere B objects
/// share the same channel and use separate handles. Caps is output only.
pub(crate) fn object() -> [u8; 16] {
    let mut p = [0; 16];
    put(&mut p, 0, 2);
    put(&mut p, 8, 16);
    p
}

/// NV_{BSP,MSENC,OFA}_ALLOCATION_PARAMETERS (nvos.h). GA106 selects instance
/// zero for C7B0/C7B7/C7FA. Only the single-instance policy is configurable.
pub(crate) fn video_object(parent: u32, engine: u32, prohibit: u32) -> Option<[u8; 12]> {
    if !matches!(parent, NVDEC0 | NVENC0 | OFA0) || engine != parent || prohibit > 1 {
        return None;
    }
    let mut params = [0; 12];
    put(&mut params, 0, 12);
    put(&mut params, 4, prohibit);
    Some(params)
}

pub(crate) fn ofa_object(parent: u32, engine: u32, prohibit: u32) -> Option<[u8; 12]> {
    if parent != OFA0 {
        return None;
    }
    video_object(parent, engine, prohibit)
}

pub(crate) fn class_engine(handle: u32, class: u32, reply: &[u8]) -> Option<u32> {
    if handle == 0
        || !matches!(class, GRAPHICS_CLASS | COMPUTE_CLASS)
        || reply.len() != 16
        || get(reply, 0) != handle
        || get(reply, 8) != class
        || get(reply, 12) != GR0
    {
        return None;
    }
    let operand = get(reply, 4);
    valid_operand(operand, class).then_some(operand)
}

fn valid_operand(operand: u32, class: u32) -> bool {
    // Both SET_OBJECT encodings have a 5-bit engine selector. 31 is software.
    operand & 0xffff == class && operand >> 16 < 31
}

// R615 clc56f.h DMA_INCR, addressing consecutive methods in dwords.
const fn method(subchannel: u32, offset: u32, count: u32) -> u32 {
    (1 << 29) | (count << 16) | (subchannel << 13) | (offset >> 2)
}

// Both GR report methods have only eight bits for the high GPU VA.
fn valid_report(fence: u64, value: u32) -> bool {
    value != 0 && fence != 0 && fence & 3 == 0 && fence <= LIMIT - 4
}

/// C797 probe on subchannel 0. Supply the returned classEngineID and a
/// private, zeroed word in coherent memory mapped at `fence`. Retain the
/// mappings until both the expected value and GP_GET have been observed.
pub(crate) fn graphics_release(operand: u32, fence: u64, value: u32) -> Option<[u32; 7]> {
    if !valid_operand(operand, GRAPHICS_CLASS) || !valid_report(fence, value) {
        return None;
    }
    // clc797.h SET_REPORT_SEMAPHORE_D: one word after all preceding
    // writes, all pipeline stages, system flush enabled.
    const RELEASE: u32 = (1 << 28) | (15 << 12) | (1 << 4);
    Some([
        method(0, 0, 1),
        operand,
        method(0, 0x1b00, 4),
        (fence >> 32) as u32,
        fence as u32,
        value,
        RELEASE,
    ])
}

/// C7C0 probe on subchannel 1. Use a separate coherent word under the
/// same lifetime rules as graphics_release. This front-end release tests
/// command delivery only. A shader dispatch would also require idle ordering.
pub(crate) fn compute_release(operand: u32, fence: u64, value: u32) -> Option<[u32; 8]> {
    if !valid_operand(operand, COMPUTE_CLASS) || !valid_report(fence, value) {
        return None;
    }
    // clc7c0.h REPORT_SEMAPHORE_EXECUTE: release one word, flush enabled.
    Some([
        method(1, 0, 1),
        operand,
        method(1, 0x0158, 5),
        value,
        0,
        fence as u32,
        (fence >> 32) as u32,
        1 << 3,
    ])
}

pub(crate) fn query_gr(p: &mut [u8]) -> Option<()> {
    query_engine(p, GR0)
}

pub(crate) fn channel_engine(engine: u32) -> bool {
    matches!(engine, GR0 | 11 | 12 | NVDEC0 | NVENC0 | OFA0)
}

pub(crate) fn query_engine(p: &mut [u8], engine: u32) -> Option<()> {
    if !channel_engine(engine) || p.len() != rm::LIST_BYTES {
        return None;
    }
    p.fill(0);
    put(p, 0, engine);
    Some(())
}

/// Same PF token format as CE. Runlist zero is valid, including for GR0.
pub(crate) fn doorbell(reply: &[u8], chid: u32) -> Option<u32> {
    engine_token(reply, chid, GR0)
}

pub(crate) fn engine_token(reply: &[u8], chid: u32, engine: u32) -> Option<u32> {
    if !channel_engine(engine)
        || reply.len() != rm::LIST_BYTES
        || get(reply, 0) != engine
        || chid >= 4096
    {
        return None;
    }
    let stride = rm::LIST_BYTES / 3;
    let pri = get(reply, stride);
    let runlist = get(reply, 2 * stride);
    (pri != 0 && pri & 0x3ff == 0 && runlist < 128).then_some((runlist << 16) | chid)
}

pub(crate) fn query_subcontexts(p: &mut [u8]) -> Option<()> {
    if p.len() != GR_BYTES {
        return None;
    }
    p.fill(0);
    put(p, 0, 1);
    put(p, 4, MAX_SUBCONTEXT_COUNT);
    Some(())
}

pub(crate) fn subcontexts(reply: &[u8]) -> Option<u32> {
    if reply.len() != GR_BYTES
        || get(reply, 0) != 1
        || get(reply, 4) != MAX_SUBCONTEXT_COUNT
        || reply[GR_BYTES - 16..] != [0; 16]
    {
        return None;
    }
    Some(get(reply, 8))
}

pub(crate) fn per_veid(reply: &[u8]) -> Option<bool> {
    (reply.len() == PDB_BYTES && reply[0] <= 1).then(|| reply[0] != 0)
}

const PAGE: u64 = 4096;
const LIMIT: u64 = 1 << 40;
const MAX_REGION: u64 = 128 << 20;

// ctrl0080fifo.h property -> ctrl2080gpu.h promotion ID, WFI preemption.
// No profiling, GFXP or unrestricted register access on this channel.
pub(crate) const PRIV_MAP: u16 = 10;
// In registration order, before the group that references them. R615
// kgraphicsConstructEngine prefers FB for each TSG's MAIN and PATCH,
// plus BUNDLE_CB, PAGEPOOL, ATTRIBUTE_CB and RTV_CB. FECS_EVENT (9) is in
// system memory. The shared restricted map has its own lifetime.
pub(crate) const LOCAL_IDS: [u16; 6] = [0, 2, 3, 4, 5, 6];
const GRAPHICS_PM: usize = 9;
const PM: u16 = 1;
pub(crate) const ICD_LOCAL_IDS: [u16; 7] = [0, PM, 2, 3, 4, 5, 6];
const IDS: [(usize, u16); 8] = [
    (0, 0),
    (16, 2),
    (17, 3),
    (18, 4),
    (19, 5),
    (20, 6),
    (23, 9),
    (24, PRIV_MAP),
];

#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Region {
    pub(crate) id: u16,
    pub(crate) va: u64,
    /// Exact size reported to RM, including any per-VEID headers.
    pub(crate) size: u64,
    /// Page-rounded extent to allocate, zero and map into this private VM.
    pub(crate) bytes: u64,
    pub(crate) alignment: u64,
}

#[derive(Clone, Copy)]
pub(crate) struct Layout {
    slots: [Region; IDS.len() + 1],
    count: usize,
    pub(crate) header_pages: u32,
    pm_size: u32,
    pm_alignment: u32,
    zcull: Option<Zcull>,
}

/// Private save area for one GR channel. R615 binds it separately by
/// byte-addressed GPU VA. No PROMOTE_CTX entry names this allocation.
#[derive(Clone, Copy)]
pub(crate) struct Zcull {
    pub(crate) va: u64,
    pub(crate) size: u32,
    pub(crate) alignment: u32,
}

impl Zcull {
    pub(crate) fn bytes(self) -> u64 {
        u64::from(self.size).next_multiple_of(PAGE)
    }

    pub(crate) fn alignment(self) -> u64 {
        u64::from(self.alignment).max(PAGE)
    }

    pub(crate) fn query(self) -> [u8; 12] {
        let mut p = [0; 12];
        put(&mut p, 0, GRAPHICS_ZCULL as u32);
        p
    }

    // ctrl0080fifo.h returns alignment before size, unlike the physical
    // engine table. Require agreement before giving firmware the VA.
    pub(crate) fn bind(self, client: u32, channel: u32, reply: &[u8]) -> Option<[u8; 24]> {
        if client == 0
            || channel == 0
            || client == channel
            || reply.len() != 12
            || get(reply, 0) != GRAPHICS_ZCULL as u32
            || !get(reply, 4).is_power_of_two()
            || u64::from(get(reply, 4)).max(PAGE) != self.alignment()
            || get(reply, 8) != self.size
        {
            return None;
        }
        let mut p = [0; 24];
        put(&mut p, 0, client);
        put(&mut p, 4, channel);
        p[8..16].copy_from_slice(&self.va.to_le_bytes());
        put(&mut p, 16, 2); // ctrl2080gr.h CTXSW_ZCULL_MODE_SEPARATE_BUFFER
        Some(p)
    }
}

/// Plan GR0 inside a caller-reserved VA interval disjoint from all other
/// mappings. The physical RM reports the main image without the VEID pages.
pub(crate) fn layout(
    info: &[u8],
    per_veid: bool,
    count: u32,
    base: u64,
    limit: u64,
) -> Option<Layout> {
    plan_layout(info, per_veid, count, base, limit, ENABLE_ZCULL)
}

fn plan_layout(
    info: &[u8],
    per_veid: bool,
    count: u32,
    base: u64,
    limit: u64,
    zcull: bool,
) -> Option<Layout> {
    if info.len() != BUFFER_BYTES
        || base == 0
        || base >= limit
        || limit > LIMIT
        || (base | limit) & (PAGE - 1) != 0
        || (per_veid && count == 0)
    {
        return None;
    }
    let mut plan = Layout {
        slots: [Region::default(); IDS.len() + 1],
        count: 0,
        header_pages: if per_veid { count } else { 0 },
        pm_size: get(info, GRAPHICS_PM * 8),
        pm_alignment: get(info, GRAPHICS_PM * 8 + 4),
        zcull: None,
    };
    let mut next = base;
    for (property, id) in IDS {
        let mut size = u64::from(get(info, property * 8));
        if size == 0 {
            if matches!(id, 0 | 2) {
                return None;
            }
            continue;
        }
        let alignment = u64::from(get(info, property * 8 + 4));
        if !alignment.is_power_of_two() {
            return None;
        }
        let alignment = alignment.max(PAGE);
        // kgraphicsGetMainCtxBufferSize: round once before adding one
        // page per possible subcontext, even for one synchronous share.
        if id == 0 && per_veid {
            size = size.next_multiple_of(PAGE) + u64::from(count) * PAGE;
        }
        if size > MAX_REGION {
            return None;
        }
        let bytes = size.next_multiple_of(PAGE);
        let va = next.checked_next_multiple_of(alignment)?;
        next = va.checked_add(bytes).filter(|end| *end <= limit)?;
        plan.slots[plan.count] = Region {
            id,
            va,
            size,
            bytes,
            alignment,
        };
        plan.count += 1;
    }
    if zcull {
        let size = get(info, GRAPHICS_ZCULL * 8);
        let alignment = get(info, GRAPHICS_ZCULL * 8 + 4);
        if size == 0
            || u64::from(size) > MAX_REGION
            || !alignment.is_power_of_two()
            || u64::from(alignment) > MAX_REGION
        {
            return None;
        }
        let va = next.checked_next_multiple_of(u64::from(alignment).max(PAGE))?;
        let ctx = Zcull {
            va,
            size,
            alignment,
        };
        if va.checked_add(ctx.bytes())? > limit {
            return None;
        }
        plan.zcull = Some(ctx);
    }
    Some(plan)
}

/// Contiguous, pinned storage in the GPU's DMA or VRAM address space.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Backing {
    pub(crate) address: u64,
    pub(crate) bytes: u64,
    pub(crate) vram: bool,
}

impl Layout {
    /// kgrctxShouldPreAllocPmBuffer_PF requires PM backing at channel
    /// creation for externally owned VAs. Only the diagnostic ICD uses
    /// this copy. The native queues retain their existing placement.
    pub(crate) fn for_icd(mut self) -> Option<Self> {
        let size = u64::from(self.pm_size);
        let alignment = u64::from(self.pm_alignment);
        if !(1..=MAX_REGION).contains(&size)
            || (alignment != 0 && !alignment.is_power_of_two())
            || alignment > MAX_REGION
            || self.count > IDS.len()
            || self.regions().get(1)?.id != 2
        {
            return None;
        }
        self.slots.copy_within(1..self.count, 2);
        self.slots[1] = Region {
            id: PM,
            va: 0, // assigned by the TSG in its private VA window
            size,
            bytes: size.next_multiple_of(PAGE),
            alignment: alignment.max(PAGE),
        };
        self.count += 1;
        self.zcull = None; // ICD binds its own ZCULL storage
        Some(self)
    }

    pub(crate) fn zcull(&self) -> Option<Zcull> {
        self.zcull
    }

    pub(crate) fn regions(&self) -> &[Region] {
        &self.slots[..self.count]
    }

    /// Encode NV2080_CTRL_GPU_PROMOTE_CTX_PARAMS in the transport's scratch.
    /// Supply one backing per region in order. VRAM registration covers
    /// whole 64 KiB units, but PROMOTE_CTX takes the exact engine size.
    /// All buffers must be zeroed and mapped before promotion.
    pub(crate) fn promote(
        &self,
        client: u32,
        channel: u32,
        backing: &[Backing],
        initialize_map: bool,
        p: &mut [u8],
    ) -> Option<()> {
        self.encode(client, channel, backing, initialize_map, None, p)
    }

    pub(crate) fn promote_icd(
        &self,
        client: u32,
        channel: u32,
        backing: &[Backing],
        va: &[u64],
        p: &mut [u8],
    ) -> Option<()> {
        self.encode(client, channel, backing, false, Some((va, true)), p)
    }

    /// Siblings in a TSG share the initialized physical context. R615
    /// still needs each channel's header and VA bindings before scheduling.
    pub(crate) fn bind_icd(
        &self,
        client: u32,
        channel: u32,
        backing: &[Backing],
        va: &[u64],
        p: &mut [u8],
    ) -> Option<()> {
        self.encode(client, channel, backing, false, Some((va, false)), p)
    }

    fn encode(
        &self,
        client: u32,
        channel: u32,
        backing: &[Backing],
        initialize_map: bool,
        icd: Option<(&[u64], bool)>,
        p: &mut [u8],
    ) -> Option<()> {
        if client == 0
            || channel == 0
            || client == channel
            || p.len() != PROMOTE_BYTES
            || backing.len() != self.count
            || icd.is_some() != (self.regions().get(1)?.id == PM)
            || icd.is_some_and(|(va, _)| va.len() != self.count)
        {
            return None;
        }
        for (i, (r, b)) in self.regions().iter().zip(backing).enumerate() {
            let limit = if b.vram { 1 << 37 } else { LIMIT };
            if (b.vram && (!ICD_LOCAL_IDS.contains(&r.id) || (b.address | b.bytes) & 65535 != 0))
                || b.address == 0
                || b.address & (r.alignment - 1) != 0
                || b.bytes < r.bytes
                || b.bytes & (PAGE - 1) != 0
                || b.address.checked_add(b.bytes)? > limit
                || backing[..i].iter().any(|a| {
                    a.vram == b.vram
                        && a.address < b.address + b.bytes
                        && b.address < a.address + a.bytes
                })
            {
                return None;
            }
        }
        p.fill(0);
        put(p, 0, GR0);
        if icd.is_none() {
            put(p, 4, client);
        }
        put(p, 12, client);
        put(p, 16, channel);
        put(p, 40, self.count as u32);
        for (i, ((r, b), e)) in self
            .regions()
            .iter()
            .zip(backing)
            .zip(p[48..].chunks_exact_mut(32))
            .enumerate()
        {
            let init = icd.is_none_or(|(_, first)| first)
                && (matches!(r.id, 0 | PM | 2) || (r.id == PRIV_MAP && initialize_map));
            // R615 kgrctxPreparePromoteCtxBuffer fills only VA and buffer
            // ID for VA-only entries. Preserve the native probe's wire.
            if init || icd.is_none() {
                e[..8].copy_from_slice(&b.address.to_le_bytes());
                e[16..24].copy_from_slice(&r.size.to_le_bytes());
                put(e, 24, if b.vram { 4 } else { 5 }); // GPU uncached, VIDMEM or COH_SYS
            }
            let va = icd.map_or(r.va, |(vas, _)| vas[i]);
            e[8..16].copy_from_slice(&va.to_le_bytes());
            e[28..30].copy_from_slice(&r.id.to_le_bytes());
            e[30] = u8::from(init);
        }
        Some(())
    }
}

#[cfg(test)]
#[rustfmt::skip]
#[path = "../../kernel/src/nvidia/nvidia_gr.rs"]
mod native;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gr_report_bytes_match_aluminos_combined_channel() {
        // AluminOS nvctrl_tail writes compute at addr+4, then 3D at addr.
        let addr = 0xab_12345678;
        let value = 0xa200_0001;
        let compute = compute_release(0x0003_c7c0, addr + 4, value).unwrap();
        let graphics = graphics_release(0x0002_c797, addr, value).unwrap();
        let bytes: Vec<_> = compute
            .into_iter()
            .chain(graphics)
            .flat_map(u32::to_le_bytes)
            .collect();
        assert_eq!(
            bytes,
            [
                0, 0x20, 1, 0x20, 0xc0, 0xc7, 3, 0, 0x56, 0x20, 5, 0x20, 1, 0, 0, 0xa2, 0, 0, 0, 0,
                0x7c, 0x56, 0x34, 0x12, 0xab, 0, 0, 0, 8, 0, 0, 0, 0, 0, 1, 0x20, 0x97, 0xc7, 2, 0,
                0xc0, 6, 4, 0x20, 0xab, 0, 0, 0, 0x78, 0x56, 0x34, 0x12, 1, 0, 0, 0xa2, 0x10, 0xf0,
                0, 0x10,
            ]
        );
        let reference = native::release(native::Class::Graphics, 0x0002_c797, addr, value).unwrap();
        assert_eq!(graphics, reference.words());
        let reference =
            native::release(native::Class::Compute, 0x0003_c7c0, addr + 4, value).unwrap();
        assert_eq!(compute, reference.words());
    }

    #[test]
    fn gr_reports_reject_wrong_engine_class_stale_value_and_truncated_va() {
        assert!(graphics_release(COMPUTE_CLASS, 4, 1).is_none());
        assert!(compute_release(GRAPHICS_CLASS, 4, 1).is_none());
        for id in [31, 32, 0xffff] {
            assert!(graphics_release(id << 16 | GRAPHICS_CLASS, 4, 1).is_none());
            assert!(compute_release(id << 16 | COMPUTE_CLASS, 4, 1).is_none());
        }
        for (addr, value) in [(0, 1), (2, 1), (4, 0), (LIMIT, 1), (u64::MAX - 3, 1)] {
            assert!(graphics_release(GRAPHICS_CLASS, addr, value).is_none());
            assert!(compute_release(COMPUTE_CLASS, addr, value).is_none());
        }
        assert!(graphics_release(GRAPHICS_CLASS, LIMIT - 4, 1).is_some());
        assert!(compute_release(COMPUTE_CLASS, LIMIT - 4, 1).is_some());
    }

    #[test]
    fn gr_channel_restricts_privilege_and_checks_engine() {
        assert!(group(0).is_none());
        let p = group(0xacce90f1).unwrap();
        assert_eq!(get(&p, 8), 0xacce90f1);
        assert_eq!(get(&p, 12), 1);
        let p = channel(0xacce9067, 16, 4096, 4096, 8192, 4096, 0x4020).unwrap();
        assert_eq!(get(&p, 20), 0x602080);
        assert_eq!(get(&p, 24), 0xacce9067);
        assert_eq!(get(&p, 136), 1);
        assert_eq!(get(&p, 252), 0x14);
        assert!(channel(1, 16, 4096, 4096, 4096, 4096, 0x4020).is_none());
        assert_eq!(object(), [2, 0, 0, 0, 0, 0, 0, 0, 16, 0, 0, 0, 0, 0, 0, 0]);
        for class in [native::Class::Graphics, native::Class::Compute] {
            let id = class.id();
            let handle = id | 0xacce0000;
            let mut p = rm::class_query(handle).unwrap();
            put(&mut p, 4, id);
            put(&mut p, 8, id);
            put(&mut p, 12, 1);
            let operand = class_engine(handle, id, &p).unwrap();
            assert!(native::release(class, operand, 4096, 1).is_ok());
            for i in [0, 4, 8, 12] {
                let mut bad = p;
                bad[i] ^= 1;
                assert_eq!(class_engine(handle, id, &bad), None);
            }
            assert_eq!(class_engine(handle, id, &p[..15]), None);
            put(&mut p, 4, id | (31 << 16));
            assert_eq!(class_engine(handle, id, &p), None);
        }
    }

    #[test]
    fn c7fa_is_only_valid_on_the_queried_ofa0_runlist() {
        assert_eq!((OFA_CLASS, OFA0), (0xc7fa, 51));
        for policy in [0, 1] {
            let p = ofa_object(OFA0, OFA0, policy).unwrap();
            assert_eq!([0, 4, 8].map(|i| get(&p, i)), [12, policy, 0]);
        }
        assert_eq!(ofa_object(OFA0, OFA0, 2), None);
        let mut p = [0xff; rm::LIST_BYTES];
        assert_eq!(query_engine(&mut p, 0x3e), None);
        query_engine(&mut p, OFA0).unwrap();
        assert_eq!(get(&p, 0), 51);
        assert!(p[4..].iter().all(|&b| b == 0));
        assert_eq!(engine_token(&p, 65, OFA0), None);
        put(&mut p, 336, 0xc01c00);
        put(&mut p, 672, 7);
        assert_eq!(engine_token(&p, 65, OFA0), Some(0x70041));
        for engine in [GR0, 11, 12, 0x3e] {
            assert_eq!(ofa_object(engine, OFA0, 0), None);
            assert_eq!(ofa_object(OFA0, engine, 0), None);
            assert_eq!(engine_token(&p, 65, engine), None);
        }
    }

    #[test]
    fn copy_channels_require_their_own_runlist() {
        let mut p = [0xff; rm::LIST_BYTES];
        for (engine, runlist, chid) in [(11, 1, 78), (12, 2, 85)] {
            query_engine(&mut p, engine).unwrap();
            assert!(p[4..].iter().all(|&b| b == 0));
            put(&mut p, 336, 0xc00000);
            put(&mut p, 672, runlist);
            assert_eq!(engine_token(&p, chid, engine), Some((runlist << 16) | chid));
            assert_eq!(engine_token(&p, chid, 23 - engine), None);
            assert_eq!(doorbell(&p, chid), None);
        }
        assert_eq!(query_engine(&mut p, 13), None);
    }

    #[test]
    fn valid_gr_runlist_zero_and_bad_echoes() {
        let mut p = [0xff; 1008];
        query_gr(&mut p).unwrap();
        assert_eq!(p[0], 1);
        assert!(p[1..].iter().all(|&b| b == 0));
        assert_eq!(doorbell(&p, 16), None);
        put(&mut p, 336, 0xc00000);
        assert_eq!(doorbell(&p, 16), Some(16));
        put(&mut p, 672, 7);
        assert_eq!(doorbell(&p, 16), Some(0x70010));
        assert_eq!(doorbell(&p, 4096), None);
        assert_eq!(doorbell(&p[..1007], 16), None);
        put(&mut p, 672, 128);
        assert_eq!(doorbell(&p, 16), None);
        put(&mut p, 672, 0);
        put(&mut p, 0, 11);
        assert_eq!(doorbell(&p, 16), None);
    }

    #[test]
    fn physical_gr_control_sizes_and_routes() {
        assert_eq!(
            (GR_INFO, PDB_PROPERTIES, BUFFER_INFO, PROMOTE_CTX),
            (0x20801228, 0x20800a47, 0x20800a33, 0x2080012b)
        );
        let mut p = [0xff; 528];
        query_subcontexts(&mut p).unwrap();
        assert_eq!(&p[..8], &[1, 0, 0, 0, 44, 0, 0, 0]);
        assert!(p[8..].iter().all(|&b| b == 0));
        put(&mut p, 8, 64);
        assert_eq!(subcontexts(&p), Some(64));
        assert_eq!(query_subcontexts(&mut [0; 488]), None);
        assert_eq!(subcontexts(&p[..527]), None);
        for i in [0, 4, 512, 527] {
            let mut bad = p;
            bad[i] ^= 1;
            assert_eq!(subcontexts(&bad), None);
        }
        assert_eq!(per_veid(&[0; 8]), Some(false));
        assert_eq!(per_veid(&[1; 8]), Some(true));
        assert_eq!(per_veid(&[2; 8]), None);
        assert_eq!(per_veid(&[]), None);
    }

    const BASE: u64 = 0x1_00001000;
    const END: u64 = 0x2_00000000;

    fn info() -> [u8; 1664] {
        let mut p = [0; 1664];
        for i in 0..26 {
            put(&mut p, 8 * i, 4097 + i as u32);
            put(&mut p, 8 * i + 4, if i % 2 == 0 { 65536 } else { 256 });
        }
        p
    }

    #[test]
    fn pm_context_is_required_only_for_external_icd_spaces() {
        let mut p = info();
        let native = layout(&p, true, 64, BASE, END).unwrap();
        let icd = native.for_icd().unwrap();
        assert!(icd.for_icd().is_none());
        assert_eq!(native.regions()[1].id, 2);
        assert_eq!(icd.regions()[1].id, PM);
        assert_eq!(icd.regions()[1].size, 4106);
        assert_eq!(icd.regions()[1].alignment, PAGE);
        assert_eq!(icd.regions().len(), native.regions().len() + 1);
        assert!(icd.zcull().is_none() && native.zcull().is_some());
        for (size, align) in [(0, 4096), (0x8000001, 4096), (4096, 4097)] {
            put(&mut p, 9 * 8, size);
            put(&mut p, 9 * 8 + 4, align);
            let plan = layout(&p, true, 64, BASE, END).unwrap();
            assert!(plan.for_icd().is_none());
            assert_eq!(plan.regions().len(), native.regions().len());
        }
    }

    // AluminOS reference placement. Its MAIN and PATCH stay in coherent RAM.
    fn storage(plan: &Layout) -> Vec<Backing> {
        plan.regions()
            .iter()
            .enumerate()
            .map(|(i, r)| Backing {
                address: ((i + 1) as u64) << 20,
                bytes: r.bytes.next_multiple_of(65536),
                vram: (3..=6).contains(&r.id),
            })
            .collect()
    }

    #[test]
    fn private_vram_keeps_exact_main_and_patch_sizes_and_firmware_init() {
        let plan = layout(&info(), true, 64, BASE, END).unwrap();
        let mut backing = storage(&plan);
        assert_eq!(LOCAL_IDS, [0, 2, 3, 4, 5, 6]);
        let mut expected = [0; PROMOTE_BYTES];
        for initialize_map in [true, false] {
            plan.promote(1, 2, &storage(&plan), initialize_map, &mut expected)
                .unwrap();
            for (i, r) in plan.regions().iter().enumerate() {
                backing[i].vram = LOCAL_IDS.contains(&r.id);
                if matches!(r.id, 0 | 2) {
                    let at = 48 + i * 32;
                    assert_eq!(expected[at + 30], 1);
                    assert!(backing[i].bytes > r.size);
                    assert_eq!(r.size, if r.id == 0 { 66 * PAGE } else { 4113 });
                    assert_eq!(&expected[at + 16..at + 24], &r.size.to_le_bytes());
                    assert_eq!(get(&expected, at + 24), 5);
                    put(&mut expected, at + 24, 4);
                }
            }
            let mut actual = [0; PROMOTE_BYTES];
            plan.promote(1, 2, &backing, initialize_map, &mut actual)
                .unwrap();
            assert_eq!(actual, expected);
        }
        for (index, address, bytes) in [
            (0, (1 << 37) - 65536, backing[0].bytes),
            (0, backing[0].address, 66 * PAGE),
            (1, backing[0].address + 65536, 65536),
            (1, backing[1].address + PAGE, 65536),
            (6, backing[6].address, 65536),
            (7, backing[7].address, 65536),
        ] {
            let mut bad = backing.clone();
            bad[index] = Backing {
                address,
                bytes,
                vram: true,
            };
            let mut untouched = [0xaa; PROMOTE_BYTES];
            assert!(plan.promote(1, 2, &bad, true, &mut untouched).is_none());
            assert_eq!(untouched, [0xaa; PROMOTE_BYTES]);
        }
    }

    #[test]
    fn zcull_uses_a_disjoint_va_and_never_changes_promotion() {
        let p = info();
        let old = plan_layout(&p, true, 64, BASE, END, false).unwrap();
        assert!(old.zcull().is_none());
        let plan = plan_layout(&p, true, 64, BASE, END, true).unwrap();
        let z = plan.zcull().unwrap();
        let last = old.regions().last().unwrap();
        assert_eq!(z.va, (last.va + last.bytes).next_multiple_of(65536));
        assert_eq!((z.bytes(), z.alignment()), (8192, 65536));
        let exact = z.va + z.bytes();
        assert!(plan_layout(&p, true, 64, BASE, exact, true).is_some());
        assert!(plan_layout(&p, true, 64, BASE, exact - PAGE, true).is_none());
        assert!(plan_layout(&p, true, 64, BASE, exact - PAGE, false).is_some());

        let backing = storage(&old);
        let mut initial = [0; PROMOTE_BYTES];
        let mut current = [0; PROMOTE_BYTES];
        old.promote(1, 2, &backing, true, &mut initial).unwrap();
        plan.promote(1, 2, &backing, true, &mut current).unwrap();
        assert_eq!(initial, current);
    }

    #[test]
    fn zcull_bind_uses_gpfifo_handle_and_unshifted_64_bit_va() {
        assert_eq!(
            (FIFO_CONTEXT_PROPERTIES, ZCULL_BIND),
            (0x801707, 0x20801208)
        );
        let z = plan_layout(&info(), false, 0, BASE, END, true)
            .unwrap()
            .zcull()
            .unwrap();
        assert!(z.va > u64::from(u32::MAX));
        assert_eq!(z.query(), [8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let mut reply = z.query();
        put(&mut reply, 4, 65536);
        put(&mut reply, 8, 4105);
        let bind = z.bind(0xc1000001, 0xc100c56f, &reply).unwrap();
        assert_eq!(&bind[..8], &[1, 0, 0, 0xc1, 0x6f, 0xc5, 0, 0xc1]);
        assert_eq!(&bind[8..16], &z.va.to_le_bytes());
        assert_eq!(&bind[16..], &[2, 0, 0, 0, 0, 0, 0, 0]);
        for (client, channel) in [(0, 2), (1, 0), (1, 1)] {
            assert!(z.bind(client, channel, &reply).is_none());
        }
        assert!(z.bind(1, 2, &reply[..11]).is_none());
        for (offset, value) in [(0, 7), (4, 0), (4, 4096), (4, 65537), (8, 0), (8, 4106)] {
            let mut bad = reply;
            put(&mut bad, offset, value);
            assert!(z.bind(1, 2, &bad).is_none());
        }
    }

    #[test]
    fn invalid_zcull_properties_only_block_opted_in_channels() {
        for (offset, value) in [
            (64, 0),
            (64, 1 + MAX_REGION as u32),
            (68, 0),
            (68, 3),
            (68, 1 << 31),
        ] {
            let mut bad = info();
            put(&mut bad, offset, value);
            assert!(plan_layout(&bad, false, 0, BASE, END, true).is_none());
            assert!(plan_layout(&bad, false, 0, BASE, END, false).is_some());
        }
    }

    #[test]
    fn second_context_reuses_the_initialized_restricted_map() {
        let plan = layout(&info(), true, 64, BASE, END).unwrap();
        let backing = storage(&plan);
        let mut first = [0; PROMOTE_BYTES];
        let mut second = first;
        plan.promote(1, 2, &backing, true, &mut first).unwrap();
        plan.promote(1, 2, &backing, false, &mut second).unwrap();
        let entry = plan
            .regions()
            .iter()
            .position(|r| r.id == PRIV_MAP)
            .unwrap();
        let init = 48 + entry * 32 + 30;
        assert_eq!((first[init], second[init]), (1, 0));
        first[init] = 0;
        assert_eq!(first, second);
    }

    #[test]
    fn compare_all_wfi_buffers_with_aluminos() {
        for headers in [false, true] {
            let mut p = info();
            let plan = layout(&p, headers, 64, BASE, END).unwrap();
            native::include_subcontext_headers(&mut p, &[headers as u8; 8], 64, 0).unwrap();
            let expected = native::context_layout(&p, 0, BASE, END).unwrap();
            let backing = storage(&plan);
            let mut request = [0xff; 560];
            plan.promote(0xcafe, 0xc56f, &backing, true, &mut request)
                .unwrap();
            let mut header = [0u8; 48];
            for (offset, value) in [(0, 1), (4, 0xcafe), (12, 0xcafe), (16, 0xc56f), (40, 8)] {
                put(&mut header, offset, value);
            }
            assert_eq!(&request[..48], &header);
            for (i, expected) in expected.iter().flatten().enumerate() {
                let r = plan.regions()[i];
                let b = backing[i];
                let req = expected.requirement;
                assert_eq!(
                    (r.id, r.va, r.size, r.bytes, r.alignment),
                    (
                        expected.id,
                        expected.va,
                        req.size,
                        req.allocation,
                        req.alignment
                    )
                );
                let entry = if b.vram {
                    native::scratch_vram_entry(expected.id, b.address, expected.va, req)
                } else {
                    native::promote_entry(
                        expected.id,
                        b.address,
                        expected.va,
                        req,
                        expected.initialize,
                    )
                }
                .unwrap();
                assert_eq!(&request[48 + 32 * i..80 + 32 * i], &entry);
            }
            assert!(request[304..].iter().all(|&b| b == 0));
        }
    }

    #[test]
    fn truncated_missing_and_out_of_range_buffers() {
        let mut p = info();
        assert!(layout(&p[..1663], false, 0, BASE, END).is_none());
        assert!(layout(&p, true, 0, BASE, END).is_none());
        assert!(layout(&p, true, u32::MAX, BASE, END).is_none());
        assert!(layout(&p, false, 0, BASE, BASE + PAGE).is_none());
        assert!(layout(&p, false, 0, BASE, LIMIT + PAGE).is_none());
        for (i, value) in [
            (0, 0),
            (128, 0),
            (4, 0),
            (132, 3),
            (136, 128 * 1024 * 1024 + 1),
        ] {
            let mut bad = p;
            put(&mut bad, i, value);
            assert!(layout(&bad, false, 0, BASE, END).is_none());
        }
        p[17 * 8..].fill(0);
        let plan = layout(&p, false, 0, BASE, END).unwrap();
        assert_eq!(plan.regions().len(), 2);
        let b = storage(&plan);
        let mut request = [0xff; 560];
        assert!(plan.promote(1, 2, &b[..1], true, &mut request).is_none());
        for (addr, bytes, vram) in [
            (0, 8192, false),
            (4097, 8192, false),
            (4096, 4096, false),
            (4096, 8192, true),
            (LIMIT - PAGE, 8192, false),
            (u64::MAX - 4095, 8192, false),
            (b[0].address, 8192, false),
        ] {
            let bad = [
                b[0],
                Backing {
                    address: addr,
                    bytes,
                    vram,
                },
            ];
            assert!(plan.promote(1, 2, &bad, true, &mut request).is_none());
        }
        assert_eq!(request, [0xff; 560]);
        plan.promote(1, 2, &b, true, &mut request).unwrap();
        assert_eq!(get(&request, 40), 2);
        assert!(request[112..].iter().all(|&b| b == 0));
    }
}

pub(crate) const PARTNERS: u32 = 0x20800147;
pub(crate) const PARTNER_BYTES: usize = 144;

pub(crate) fn query_partner(p: &mut [u8]) -> Option<()> {
    query_partner_on(p, 0)
}

pub(crate) fn query_partner_on(p: &mut [u8], runqueue: u32) -> Option<()> {
    if p.len() != PARTNER_BYTES || runqueue > 1 {
        return None;
    }
    p.fill(0);
    put(p, 0, GR0);
    put(p, 4, rm::CHANNEL_CLASS);
    put(p, 8, runqueue);
    Some(())
}

pub(crate) fn copy_partner(p: &[u8]) -> Option<u32> {
    copy_partner_on(p, 0)
}

pub(crate) fn copy_partner_on(p: &[u8], runqueue: u32) -> Option<u32> {
    if p.len() != PARTNER_BYTES
        || get(p, 0) != GR0
        || get(p, 4) != rm::CHANNEL_CLASS
        || runqueue > 1
        || get(p, 8) != runqueue
    {
        return None;
    }
    let n = get(p, 12) as usize;
    if n > 32 {
        return None;
    }
    (0..n)
        .map(|i| get(p, 16 + 4 * i))
        .filter(|&e| matches!(e,9..=18|52..=61))
        .min()
}

#[test]
fn partner_list_checks_request_and_bounds() {
    assert_eq!(PARTNERS, 0x20800147);
    let mut p = [0; PARTNER_BYTES];
    query_partner(&mut p).unwrap();
    assert_eq!(copy_partner(&p), None);
    put(&mut p, 12, 3);
    put(&mut p, 16, 11);
    put(&mut p, 20, 1);
    put(&mut p, 24, 9);
    assert_eq!(copy_partner(&p), Some(9));
    for (i, v) in [(0, 2), (4, 0), (8, 1), (12, 33)] {
        let mut bad = p;
        put(&mut bad, i, v);
        assert_eq!(copy_partner(&bad), None);
    }
    assert_eq!(copy_partner_on(&p, 1), None);
    query_partner_on(&mut p, 1).unwrap();
    assert_eq!(get(&p, 8), 1);
    put(&mut p, 12, 1);
    put(&mut p, 16, 10);
    assert_eq!(copy_partner_on(&p, 1), Some(10));
    assert_eq!(copy_partner(&p), None);
    assert_eq!(query_partner_on(&mut p, 2), None);
}
