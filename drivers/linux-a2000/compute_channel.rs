// SPDX-License-Identifier: GPL-2.0
//! GA106 COPY2 channel parameters for GSP_RM_ALLOC and GSP_RM_CONTROL.
//! The transport supplies the RM headers and checks status and object identity.
//! Sizes follow 615.78.08 alloc_channel.h and the AluminOS RM encoders.
//! In particular, the vGPU ALLOC_CHANNEL record has a different descriptor order.
#![forbid(unsafe_code)]

pub(crate) const GROUP_CLASS: u32 = 0xa06c;
pub(crate) const CONTEXT_CLASS: u32 = 0x9067;
pub(crate) const CHANNEL_CLASS: u32 = 0xc56f;
pub(crate) const COPY_CLASS: u32 = 0xc7b5;

pub(crate) const GET_METHOD_SIZE: u32 = 0x20802a08; // subdevice
pub(crate) const RUNLISTS: u32 = 0x20800179; // subdevice
pub(crate) const GET_CLASS_ENGINE: u32 = 0x906f0101; // channel
pub(crate) const SCHEDULE: u32 = 0xa06c0101; // group

// Offsets in the channel's own Nvc56fControl, in bytes. GPGet and GPPut
// hold entry indices. The similarly named Get and Put refer to the pushbuffer.
pub(crate) const GP_GET: usize = 0x88;
pub(crate) const GP_PUT: usize = 0x8c;
pub(crate) const FIFO_ENTRIES: u32 = 512;

const COPY2: u32 = 11; // NV2080_ENGINE_TYPE_COPY2
const ARRAY_BYTES: usize = 84 * 4; // NV2080_GPU_MAX_ENGINES_LIST_SIZE
pub(crate) const LIST_BYTES: usize = 3 * ARRAY_BYTES;
const PAGE: u64 = 4096;
const MAX_METHOD_BYTES: u32 = 1 << 20;

fn word(data: &[u8]) -> Option<u32> {
    let &[a, b, c, d] = data else { return None };
    Some(u32::from_le_bytes([a, b, c, d]))
}

/// NV2080_CTRL_CE_GET_FAULT_METHOD_BUFFER_SIZE_PARAMS. Send four zero
/// bytes, retain the exact queried size in the descriptor and round only the
/// backing allocation up to a page. Cap this one-channel probe at 1 MiB.
pub(crate) fn method_bytes(reply: &[u8]) -> Option<u32> {
    word(reply).filter(|n| (1..=MAX_METHOD_BYTES).contains(n))
}

/// NV_CHANNEL_GROUP_ALLOCATION_PARAMETERS under the device. Error notifiers
/// and bIsCallingContextVgpuPlugin are zero, including the final padding.
pub(crate) fn group(vaspace: u32) -> Option<[u8; 28]> {
    if vaspace == 0 {
        return None;
    }
    let mut p = [0; 28];
    p[8..12].copy_from_slice(&vaspace.to_le_bytes());
    p[12..16].copy_from_slice(&COPY2.to_le_bytes());
    Some(p)
}

/// NV_CTXSHARE_ALLOCATION_PARAMETERS under the group, synchronous subcontext.
pub(crate) fn context(vaspace: u32) -> Option<[u8; 12]> {
    if vaspace == 0 {
        return None;
    }
    let mut p = [0; 12];
    p[..4].copy_from_slice(&vaspace.to_le_bytes());
    Some(p)
}

fn page_extent(base: u64, bytes: u64, limit: u64) -> bool {
    base != 0 && base & (PAGE - 1) == 0 && base <= limit - bytes
}

// NV_MEMORY_DESC_PARAMS uses byte addresses and NV_MEMORY_* cache attributes.
fn descriptor(base: u64, bytes: u64, space: u32, cache: u32) -> [u8; 24] {
    let mut p = [0; 24];
    p[..8].copy_from_slice(&base.to_le_bytes());
    p[8..16].copy_from_slice(&bytes.to_le_bytes());
    p[16..20].copy_from_slice(&space.to_le_bytes());
    p[20..].copy_from_slice(&cache.to_le_bytes());
    p
}

/// NV_CHANNEL_ALLOC_PARAMS under the group, for a kernel-owned virtual copy.
/// Reserve a unique ChID on this runlist. Pin and clear the separate VRAM
/// pages and coherent method buffer before allocation. Map the FIFO at the
/// supplied GPU VA in the context's address space. Hold them all until free.
pub(crate) fn channel(
    context: u32,
    chid: u32,
    fifo_va: u64,
    instance_vram: u64,
    userd_vram: u64,
    methods_dma: u64,
    method_bytes: u32,
) -> Option<[u8; 376]> {
    if context == 0 {
        return None;
    }
    channel_packet(context, chid, fifo_va, instance_vram, userd_vram, methods_dma, method_bytes)
}

/// A legacy TSG creates its own SYNC share. Never expose a privileged
/// channel with an implicit context, even to another Nova caller.
pub(crate) fn inherited_copy_channel(
    chid: u32,
    fifo_va: u64,
    instance_vram: u64,
    userd_vram: u64,
    methods_dma: u64,
    method_bytes: u32,
) -> Option<[u8; 376]> {
    let mut p = channel_packet(0, chid, fifo_va, instance_vram, userd_vram, methods_dma, method_bytes)?;
    restrict(&mut p);
    // R615 forwards engineType=0 unchanged. Resolve it from the parent.
    p[136..140].fill(0);
    Some(p)
}

fn channel_packet(
    context: u32,
    chid: u32,
    fifo_va: u64,
    instance_vram: u64,
    userd_vram: u64,
    methods_dma: u64,
    method_bytes: u32,
) -> Option<[u8; 376]> {
    // Restrict this probe to the same low VA, VRAM and DMA windows as its
    // backing allocator. RAMFC intentionally aliases the instance block.
    if chid >= 4096
        || !(1..=MAX_METHOD_BYTES).contains(&method_bytes)
        || !page_extent(fifo_va, PAGE, 1 << 40)
        || !page_extent(instance_vram, PAGE, 1 << 37)
        || !page_extent(userd_vram, PAGE, 1 << 37)
        || instance_vram == userd_vram
        || !page_extent(methods_dma, u64::from(method_bytes), 1 << 40)
    {
        return None;
    }

    // kernel_channel.c::_kchannelSendChannelAllocRpc selects a fixed ChID
    // with an eight-way USERD index and a nine-bit page. Bit 11 stays clear.
    // The host is a kernel client. Always deny physical-address CE methods.
    let flags = (1 << 21) | ((chid / 8) << 12) | ((chid % 8) << 8) | (1 << 7) | (1 << 5);
    // g_kernel_channel_nvoc.h: kernel privilege, both notifier types NONE.
    const INTERNAL: u32 = 2 | (1 << 2) | (1 << 4);
    let mut p = [0; 376];
    p[8..16].copy_from_slice(&fifo_va.to_le_bytes());
    p[16..20].copy_from_slice(&FIFO_ENTRIES.to_le_bytes());
    p[20..24].copy_from_slice(&flags.to_le_bytes());
    p[24..28].copy_from_slice(&context.to_le_bytes());
    // hVASpace and the new hHandleVASpace stay zero for a context share.
    // The aligned USERD offsets now start at byte 72. cid is RM's session ID,
    // distinct from the ChID encoded in flags. subDeviceId is a one-hot mask.
    p[136..140].copy_from_slice(&COPY2.to_le_bytes());
    p[144..148].copy_from_slice(&1u32.to_le_bytes());
    p[152..176].copy_from_slice(&descriptor(instance_vram, PAGE, 2, 1));
    p[176..200].copy_from_slice(&descriptor(userd_vram, 512, 2, 1));
    p[200..224].copy_from_slice(&descriptor(instance_vram, 512, 2, 1));
    p[224..248].copy_from_slice(&descriptor(methods_dma, u64::from(method_bytes), 1, 0));
    p[252..256].copy_from_slice(&INTERNAL.to_le_bytes());
    Some(p)
}

/// Transfer channels have no kernel privilege and deny privileged
/// authentication as well as physical CE methods (R615 alloc_channel.h).
pub(crate) fn restrict(params: &mut [u8; 376]) {
    params[20] &= !(1 << 5);
    params[20] |= 1 << 7;
    params[22] |= 1 << 6;
    params[252..256].copy_from_slice(&0x14u32.to_le_bytes());
}

#[test]
fn separate_userd_page_and_privilege() {
    let mut p = channel(0xc7009067, 8, 4096, 4096, 8192, 4096, 4096).unwrap();
    restrict(&mut p);
    assert_eq!(word(&p[20..24]), Some(0x601080));
    assert_eq!(word(&p[252..256]), Some(0x14));
    assert_eq!(word(&p[24..28]), Some(0xc7009067));
}

/// NVB0B5_ALLOCATION_PARAMETERS under the channel. Version 1 accepts an
/// NV2080 engine ordinal, whereas version 0 expects a CE instance number.
pub(crate) fn copy() -> [u8; 8] {
    let mut p = [0; 8];
    p[..4].copy_from_slice(&1u32.to_le_bytes());
    p[4..].copy_from_slice(&COPY2.to_le_bytes());
    p
}

/// NV2080_CTRL_GPU_GET_ENGINE_RUNLIST_PRI_BASE_PARAMS has three parallel
/// arrays. Query just slot zero and leave the other engine IDs at TYPE_NULL.
pub(crate) fn query_copy2(p: &mut [u8]) -> Option<()> {
    if p.len() != LIST_BYTES {
        return None;
    }
    p.fill(0);
    p[..4].copy_from_slice(&COPY2.to_le_bytes());
    Some(())
}

/// PF BAR0 needs the host token from kfifoGenerateWorkSubmitTokenHal_GA100.
/// The channel control issued inside GSP can return its internal token instead.
/// In GA100 dev_ctrl.h RUNLIST_ID is 22:16 and VECTOR is the ChID at 11:0.
pub(crate) fn doorbell(reply: &[u8], chid: u32) -> Option<u32> {
    if reply.len() != LIST_BYTES || chid >= 1 << 12 || word(&reply[..4])? != COPY2 {
        return None;
    }
    let pri = word(&reply[ARRAY_BYTES..ARRAY_BYTES + 4])?;
    let runlist = word(&reply[2 * ARRAY_BYTES..2 * ARRAY_BYTES + 4])?;
    // Each runlist register block spans 0x400 bytes. A missing base, both
    // RM sentinels (0xffffffff, 0xfffffffb) and truncated IDs are invalid.
    if pri == 0 || pri & 0x3ff != 0 || runlist >= 1 << 7 {
        return None;
    }
    Some((runlist << 16) | chid)
}

/// NV906F_CTRL_GET_CLASS_ENGINEID_PARAMS needs the CE object's RM handle.
pub(crate) fn class_query(copy_handle: u32) -> Option<[u8; 16]> {
    if copy_handle == 0 {
        return None;
    }
    let mut p = [0; 16];
    p[..4].copy_from_slice(&copy_handle.to_le_bytes());
    Some(p)
}

/// The returned classEngineID is the SET_OBJECT operand. Its five-bit
/// engine selector is distinct from the NV2080 engine ordinal in engineID.
pub(crate) fn class_engine(copy_handle: u32, reply: &[u8]) -> Option<u32> {
    copy_operand(copy_handle, reply, COPY2)
}

pub(crate) fn copy_operand(copy_handle: u32, reply: &[u8], engine: u32) -> Option<u32> {
    if copy_handle == 0 || reply.len() != 16 {
        return None;
    }
    let operand = word(&reply[4..8])?;
    if word(&reply[..4])? != copy_handle
        || word(&reply[8..12])? != COPY_CLASS
        || word(&reply[12..])? != engine
        || operand & 0xffff != COPY_CLASS
        || operand >> 16 >= 31
    {
        return None;
    }
    Some(operand)
}

/// R615 NVA06C_CTRL_GPFIFO_SCHEDULE_PARAMS contains three NvBool fields.
/// Submit the new runlist immediately on enable and disable.
pub(crate) fn schedule(enabled: bool) -> [u8; 3] {
    [u8::from(enabled), 0, 0]
}

#[cfg(test)]
mod tests {
    use super::*;

    const VA: u32 = 0xc10090f1;
    const CTX: u32 = 0xc1009067;
    const CE: u32 = 0xc100c7b5;

    #[test]
    fn r615_objects_and_controls() {
        assert_eq!(
            [GROUP_CLASS, CONTEXT_CLASS, CHANNEL_CLASS, COPY_CLASS],
            [0xa06c, 0x9067, 0xc56f, 0xc7b5]
        );
        assert_eq!(
            [GET_METHOD_SIZE, RUNLISTS, GET_CLASS_ENGINE, SCHEDULE],
            [0x20802a08, 0x20800179, 0x906f0101, 0xa06c0101]
        );
        assert_eq!(
            group(VA).unwrap(),
            [
                0, 0, 0, 0, 0, 0, 0, 0, 0xf1, 0x90, 0, 0xc1, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0
            ]
        );
        assert_eq!(
            context(VA).unwrap(),
            [0xf1, 0x90, 0, 0xc1, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(copy(), [1, 0, 0, 0, 11, 0, 0, 0]);
        assert_eq!(
            class_query(CE).unwrap(),
            [0xb5, 0xc7, 0, 0xc1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(schedule(true), [1, 0, 0]);
        assert_eq!(schedule(false), [0, 0, 0]);
        assert!(group(0).is_none() && context(0).is_none() && class_query(0).is_none());
    }

    #[test]
    fn channel_matches_gsp_abi_including_reserved_words() {
        let p = channel(
            CTX,
            1,
            0x34_00220000,
            0x1_12340000,
            0x1_12341000,
            0x81_abcd0000,
            0x4020,
        )
        .unwrap();
        let mut words = [0u32; 94];
        words[2..7].copy_from_slice(&[0x220000, 0x34, 512, 0x2001a0, CTX]);
        words[34] = 11;
        words[36] = 1;
        words[38..44].copy_from_slice(&[0x12340000, 1, 4096, 0, 2, 1]);
        words[44..50].copy_from_slice(&[0x12341000, 1, 512, 0, 2, 1]);
        words[50..56].copy_from_slice(&[0x12340000, 1, 512, 0, 2, 1]);
        words[56..62].copy_from_slice(&[0xabcd0000, 0x81, 0x4020, 0, 1, 0]);
        words[63] = 0x16;
        assert_eq!(p.len(), 376);
        for (i, chunk) in p.chunks_exact(4).enumerate() {
            assert_eq!(word(chunk), Some(words[i]), "word {}", i);
        }
        assert_eq!((GP_GET, GP_PUT), (34 * 4, 35 * 4));
    }

    #[test]
    fn userd_slot_and_page_are_separate_bitfields() {
        for (chid, flags) in [
            (0, 0x2000a0),
            (7, 0x2007a0),
            (8, 0x2010a0),
            (4095, 0x3ff7a0),
        ] {
            let p = channel(CTX, chid, 4096, 4096, 8192, 4096, 4096).unwrap();
            assert_eq!(word(&p[20..24]), Some(flags));
        }
        assert!(channel(CTX, 4096, 4096, 4096, 8192, 4096, 4096).is_none());
    }

    #[test]
    fn backing_ranges_do_not_wrap_or_alias() {
        let build = |fifo, inst, userd, dma, bytes| channel(CTX, 1, fifo, inst, userd, dma, bytes);
        for bad in [0, 1, 4095, 4097, 1 << 40, u64::MAX - 4095] {
            assert!(build(bad, 4096, 8192, 4096, 4096).is_none());
            assert!(build(4096, bad, 8192, 4096, 4096).is_none());
            assert!(build(4096, 4096, bad, 4096, 4096).is_none());
            assert!(build(4096, 4096, 8192, bad, 4096).is_none());
        }
        assert!(channel(0, 1, 4096, 4096, 8192, 4096, 4096).is_none());
        assert!(build(4096, 4096, 4096, 4096, 4096).is_none());
        assert!(build(4096, 1 << 37, 8192, 4096, 4096).is_none());
        assert!(build(4096, 4096, 1 << 37, 4096, 4096).is_none());
        let last = (1 << 40) - PAGE;
        assert!(build(last, (1 << 37) - PAGE, 8192, last, 4096).is_some());
        assert!(build(last, 4096, 8192, last, 4097).is_none());
        for bad in [0, MAX_METHOD_BYTES + 1, u32::MAX] {
            assert!(build(4096, 4096, 8192, 4096, bad).is_none());
            assert!(method_bytes(&bad.to_le_bytes()).is_none());
        }
    }

    #[test]
    fn ga106_pf_token_includes_the_copy_runlist() {
        let mut p = [0xaa; 1008];
        assert_eq!(query_copy2(&mut p), Some(()));
        assert_eq!(p[0], 11);
        assert!(p[1..].iter().all(|&b| b == 0));
        assert_eq!(doorbell(&p, 1), None);
        p[336..340].copy_from_slice(&0xc00400u32.to_le_bytes());
        p[672..676].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(doorbell(&p, 1), Some(0x10001));
        p[672..676].copy_from_slice(&7u32.to_le_bytes());
        assert_eq!(doorbell(&p, 4095), Some(0x70fff));
        assert_eq!(doorbell(&p, 4096), None);
        p[0] = 10;
        assert_eq!(doorbell(&p, 1), None);
    }

    #[test]
    fn malformed_runlist_metadata_cannot_ring_a_different_channel() {
        let mut p = [0; LIST_BYTES + 1];
        assert!(query_copy2(&mut p).is_none());
        assert!(query_copy2(&mut p[..LIST_BYTES - 1]).is_none());
        query_copy2(&mut p[..LIST_BYTES]).unwrap();
        p[336..340].copy_from_slice(&0xc00400u32.to_le_bytes());
        assert!(doorbell(&p, 1).is_none());
        assert!(doorbell(&p[..LIST_BYTES - 1], 1).is_none());
        let p = &mut p[..LIST_BYTES];
        for id in [128u32, 0xffffffff, 0xfffffffb] {
            p[672..676].copy_from_slice(&id.to_le_bytes());
            assert!(doorbell(p, 1).is_none());
        }
        p[672..676].copy_from_slice(&1u32.to_le_bytes());
        for pri in [0u32, 0xc00404, 0xffffffff, 0xfffffffb] {
            p[336..340].copy_from_slice(&pri.to_le_bytes());
            assert!(doorbell(p, 1).is_none());
        }
    }

    #[test]
    fn control_replies_check_size_and_engine_identity() {
        assert_eq!(method_bytes(&[0x20, 0x40, 0, 0]), Some(0x4020));
        assert_eq!(method_bytes(&[0, 0, 16, 0]), Some(1 << 20));
        for bad in [&[0; 3][..], &[0; 5][..]] {
            assert!(method_bytes(bad).is_none());
        }
        let reply = [
            0xb5, 0xc7, 0, 0xc1, 0xb5, 0xc7, 3, 0, 0xb5, 0xc7, 0, 0, 11, 0, 0, 0,
        ];
        assert_eq!(class_engine(CE, &reply), Some(0x3c7b5));
        for (index, value) in [(0, 0), (4, 0), (6, 31), (6, 32), (8, 0), (12, 10)] {
            let mut bad = reply;
            bad[index] = value;
            assert_eq!(class_engine(CE, &bad), None);
        }
        assert_eq!(class_engine(CE, &reply[..15]), None);
        assert_eq!(class_engine(CE, &[0; 17]), None);
    }
}
