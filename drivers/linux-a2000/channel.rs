// SPDX-License-Identifier: GPL-2.0
//! C67D setup records for a 4 KiB coherent system-memory pushbuffer on GA106.
//! Layouts follow NVIDIA 615.78.08 and the AluminOS rpc.derp and instance.derp encoders.
//! memory() and vram() supply complete RPC payloads. The remaining records are
//! parameters within GSP_RM_ALLOC or GSP_RM_CONTROL. The caller retains the
//! DMA mappings until RM has released the channel and all references.
#![forbid(unsafe_code)]

const PAGE: u64 = 4096;
const INSTANCE: u64 = 65536;
const SYSMEM: u32 = 1;
const CORE: u32 = 0xc67d;

// The A2000 display path uses a 40-bit address. Each record describes one
// aligned, contiguous extent. The supplied address is the device DMA address.
fn valid(dma: u64, size: u64) -> bool {
    dma != 0 && dma & (size - 1) == 0 && dma <= (1 << 40) - size
}

/// ALLOC_MEMORY (function 4), rpc_alloc_memory_v13_01 with one inline PTE.
/// In particular the descriptor length is bits 31:16, and the PTE is a
/// 64-bit page number as written by vgpu/rpc.c::_issuePteDescRpc.
pub(crate) fn memory(client: u32, device: u32, handle: u32, dma: u64) -> Option<[u8; 64]> {
    if !valid(dma, PAGE)
        || client == 0
        || device == 0
        || handle == 0
        || client == device
        || client == handle
        || device == handle
    {
        return None;
    }
    let mut p = [0; 64];
    p[..4].copy_from_slice(&client.to_le_bytes());
    p[4..8].copy_from_slice(&device.to_le_bytes());
    p[8..12].copy_from_slice(&handle.to_le_bytes());
    // NV01_MEMORY_LIST_SYSTEM with NISO display and cached coherency.
    p[12..16].copy_from_slice(&0x81u32.to_le_bytes());
    p[16..20].copy_from_slice(&((1u32 << 20) | (1 << 12)).to_le_bytes());
    p[32..40].copy_from_slice(&PAGE.to_le_bytes());
    p[40..44].copy_from_slice(&1u32.to_le_bytes());
    p[48..52].copy_from_slice(&(1u32 << 16).to_le_bytes());
    p[56..64].copy_from_slice(&(dma >> 12).to_le_bytes());
    Some(p)
}

/// NV2080_CTRL_CMD_INTERNAL_DISPLAY_WRITE_INST_MEM (0x20800a49).
/// Match AluminOS's display table descriptor, including instMemCpuCacheAttr.
/// This is separate from the NVOS02 coherency in ALLOC_MEMORY.
pub(crate) fn instance(dma: u64) -> Option<[u8; 24]> {
    if !valid(dma, INSTANCE) {
        return None;
    }
    let mut p = [0; 24];
    p[..8].copy_from_slice(&dma.to_le_bytes());
    p[8..16].copy_from_slice(&INSTANCE.to_le_bytes());
    p[16..20].copy_from_slice(&SYSMEM.to_le_bytes());
    p[20..24].copy_from_slice(&1u32.to_le_bytes());
    Some(p)
}

/// NV_CONTEXT_DMA_ALLOCATION_PARAMS for NV01_CONTEXT_DMA (class 2).
/// Zero offset, inclusive byte limit, cache snooping, no automatic binding.
pub(crate) fn context(memory: u32) -> Option<[u8; 32]> {
    if memory == 0 {
        return None;
    }
    let mut p = [0; 32];
    p[4..8].copy_from_slice(&(1u32 << 29).to_le_bytes()); // NVOS03_FLAGS_HASH_TABLE_DISABLE
    p[8..12].copy_from_slice(&memory.to_le_bytes());
    p[24..32].copy_from_slice(&(PAGE - 1).to_le_bytes());
    Some(p)
}

/// NV2080_CTRL_CMD_INTERNAL_DISPLAY_CHANNEL_PUSHBUFFER (0x20800a58).
/// Core instance zero, PB_SIZE_4KB. Unlike the PTE, physicalAddr is in bytes.
pub(crate) fn pushbuffer(dma: u64) -> Option<[u8; 56]> {
    if !valid(dma, PAGE) {
        return None;
    }
    let mut p = [0; 56];
    p[..4].copy_from_slice(&SYSMEM.to_le_bytes());
    p[8..16].copy_from_slice(&dma.to_le_bytes());
    p[16..24].copy_from_slice(&(PAGE - 1).to_le_bytes());
    p[24..28].copy_from_slice(&1u32.to_le_bytes()); // cacheSnoop
    p[28..32].copy_from_slice(&CORE.to_le_bytes());
    p[36] = 1; // valid
    p[40..44].copy_from_slice(&3u32.to_le_bytes()); // PHYS_PCI_COHERENT
    Some(p)
}

/// NV50VAIO_CHANNELDMA_ALLOCATION_PARAMETERS for NVC67D_CORE_CHANNEL_DMA.
/// The zeroed flags request connection of the buffer at channel acquisition.
pub(crate) fn core(context: u32) -> Option<[u8; 40]> {
    if context == 0 {
        return None;
    }
    let mut p = [0; 40];
    p[4..8].copy_from_slice(&context.to_le_bytes());
    Some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words<const N: usize>(bytes: &[u8]) -> [u32; N] {
        assert_eq!(bytes.len(), N * 4);
        core::array::from_fn(|i| u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()))
    }

    #[test]
    fn one_contiguous_page_and_coherent_aperture() {
        let dma = 0x9a_1234_5000;
        assert_eq!(
            words(&memory(11, 12, 13, dma).unwrap()),
            [11, 12, 13, 0x81, 0x101000, 0, 0, 0, 4096, 0, 1, 0, 0x10000, 0, 0x9a12345, 0]
        );
        assert_eq!(
            words(&pushbuffer(dma).unwrap()),
            [1, 0, 0x12345000, 0x9a, 4095, 0, 1, 0xc67d, 0, 1, 3, 0, 0, 0]
        );
        assert_eq!(
            words(&instance(0x9a_1234_0000).unwrap()),
            [0x12340000, 0x9a, 65536, 0, 1, 1]
        );
        assert_eq!(
            words(&context(13).unwrap()),
            [0, 0x20000000, 13, 0, 0, 0, 4095, 0]
        );
        assert_eq!(words(&core(14).unwrap()), [0, 14, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn addresses_and_handles_are_checked_before_encoding() {
        for dma in [0, 1, PAGE - 1, PAGE + 1, 1 << 40, u64::MAX - PAGE + 1] {
            assert!(memory(1, 2, 3, dma).is_none());
            assert!(pushbuffer(dma).is_none());
            assert!(instance(dma).is_none());
        }
        let last = (1 << 40) - PAGE;
        assert!(memory(1, 2, 3, last).is_some());
        assert!(pushbuffer(last).is_some());
        assert!(instance(last).is_none());
        assert!(instance((1 << 40) - INSTANCE).is_some());
        for (c, d, h) in [
            (0, 2, 3),
            (1, 0, 3),
            (1, 2, 0),
            (1, 1, 2),
            (1, 2, 1),
            (1, 2, 2),
        ] {
            assert!(memory(c, d, h, PAGE).is_none());
        }
        assert!(context(0).is_none());
        assert!(core(0).is_none());
    }
}

/// Host-owned contiguous pitch allocation registered with RM.
pub(crate) fn vram(
    client: u32,
    device: u32,
    handle: u32,
    base: u64,
    bytes: u64,
) -> Option<[u8; 64]> {
    if bytes == 0
        || bytes % INSTANCE != 0
        || base % INSTANCE != 0
        || base.checked_add(bytes)? > 1 << 40
    {
        return None;
    }
    let mut p = memory(client, device, handle, base)?;
    p[12..16].copy_from_slice(&0x82u32.to_le_bytes());
    p[16..20].copy_from_slice(&0x10200u32.to_le_bytes());
    p[32..40].copy_from_slice(&bytes.to_le_bytes());
    Some(p)
}

/// Use the first C67E window, instance zero in both records.
pub(crate) fn window(dma: u64, context: u32) -> Option<([u8; 56], [u8; 40])> {
    window_instance(dma, context, 0)
}

/// Allocate C67E window `instance` (0..32) with its pushbuffer descriptor.
pub(crate) fn window_instance(
    dma: u64,
    context: u32,
    instance: u32,
) -> Option<([u8; 56], [u8; 40])> {
    if instance >= 32 {
        return None;
    }
    let mut p = pushbuffer(dma)?;
    p[28..32].copy_from_slice(&0xc67eu32.to_le_bytes());
    p[32..36].copy_from_slice(&instance.to_le_bytes());
    let mut c = core(context)?;
    c[..4].copy_from_slice(&instance.to_le_bytes());
    Some((p, c))
}

/// NV2080_CTRL_CMD_INTERNAL_DISPLAY_CHANNEL_PUSHBUFFER (0x20800a58) for C67A PIO (`valid = 0`).
pub(crate) fn cursor_pushbuffer(head: u32) -> Option<[u8; 56]> {
    if head >= 8 {
        return None;
    }
    let mut p = [0u8; 56];
    p[28..32].copy_from_slice(&0xc67au32.to_le_bytes());
    p[32..36].copy_from_slice(&head.to_le_bytes());
    Some(p)
}

/// NV50VAIO_CHANNELPIO_ALLOCATION_PARAMETERS for NVC67A_CURSOR_IMM_CHANNEL_PIO.
pub(crate) fn cursor_pio(head: u32) -> Option<[u8; 16]> {
    if head >= 8 {
        return None;
    }
    let mut p = [0u8; 16];
    p[..4].copy_from_slice(&head.to_le_bytes());
    Some(p)
}
