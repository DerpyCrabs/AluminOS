// SPDX-License-Identifier: GPL-2.0
//! R615 UVM discovery. Each open file has its own VA-space identity. Nova
//! currently maps only explicitly pinned memory and has no HMM fault service.

pub(crate) const INITIALIZE: u32 = 0x3000_0001;
pub(crate) const DEINITIALIZE: u32 = 0x3000_0002;
pub(crate) const MM_INITIALIZE: u32 = 0x4b;
pub(crate) const PAGEABLE_MEM_ACCESS: u32 = 0x27;

#[derive(Clone)]
pub(crate) struct Space<T> {
    gpu: bool,
    va: Option<T>,
    flags: Option<u64>,
}

impl<T> Space<T> {
    pub(crate) fn initialize(&mut self, flags: u64) -> u32 {
        // DISABLE_HMM, MULTI_PROCESS_SHARING_MODE, DISABLE_PAGEABLE_ACCESS.
        if flags & !7 != 0 || self.flags.is_some_and(|f| f != flags) {
            return 0x1f;
        }
        self.flags = Some(flags);
        0
    }

    pub(crate) fn initialized(&self) -> bool {
        self.flags.is_some()
    }

    pub(crate) fn va(&self) -> Option<&T> {
        self.va.as_ref()
    }

    pub(crate) fn mm_status(&self) -> u32 {
        // HMM pageable memory and managed demand-fault migration are active.
        if self.initialized() {
            0
        } else {
            0x1f
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flags_belong_to_one_file_and_failed_init_does_not_latch() {
        let mut a = Space::<u64>::default();
        let mut b = Space::<u64>::default();
        assert_eq!(a.initialize(1 << 32), 0x1f);
        assert_eq!(a.mm_status(), 0x1f);
        assert_eq!(a.initialize(5), 0);
        assert_eq!(a.initialize(5), 0);
        assert_eq!(a.initialize(0), 0x1f);
        assert_eq!(a.mm_status(), 0);
        assert!(!b.initialized());
        assert_eq!(b.initialize(0), 0);
    }

    const GID: [u8; 16] = [0x73; 16];

    #[test]
    fn channel_abi_uses_real_gpu_and_handles_not_padding_or_status() {
        assert_eq!(layout(0x1b), Some((56, 48)));
        assert_eq!(layout(0x1c), Some((12, 8)));
        let key = ChannelKey { client: 0xc1d00011, channel: 0x5c00001a };
        let mut p = [0xcc; 56];
        p[..16].copy_from_slice(&GID);
        p[16..20].copy_from_slice(&8u32.to_le_bytes());
        p[20..24].copy_from_slice(&key.client.to_le_bytes());
        p[24..28].copy_from_slice(&key.channel.to_le_bytes());
        assert_eq!(channel(REGISTER_CHANNEL, &p, &GID), Ok((key, Some(8))));
        p[32..48].fill(0);
        assert_eq!(channel(REGISTER_CHANNEL, &p, &GID), Ok((key, Some(8))));
        let mut free = [0xff; 12];
        free[..8].copy_from_slice(&p[20..28]);
        assert_eq!(channel(UNREGISTER_CHANNEL, &free, &GID), Ok((key, None)));
        assert_eq!(channel(UNREGISTER_CHANNEL, &free[..11], &GID), Err(0x3a));
        let mut state = Space::<usize>::default();
        assert_eq!(state.initialize(0), 0);
        assert_eq!(state.dispatch(UNREGISTER_CHANNEL, &mut free, &GID, None), 0x1f);
        free[4..8].fill(0);
        assert_eq!(channel(UNREGISTER_CHANNEL, &free, &GID), Err(0x21));
        assert_eq!(channel(REGISTER_CHANNEL, &p[..55], &GID), Err(0x3a));
        assert_eq!(channel(REGISTER_CHANNEL, &p, &[0; 16]), Err(0x26));
        for (off, value, status) in [(12, 0u32, 0x26), (16, u32::MAX, 0x1f),
            (20, 0, 0x21), (24, 0, 0x21)] {
            let mut bad = p;
            bad[off..off+4].copy_from_slice(&value.to_le_bytes());
            assert_eq!(channel(REGISTER_CHANNEL, &bad, &GID), Err(status));
        }
    }

    fn packet(cmd: u32) -> Vec<u8> {
        let mut p = vec![0xaa; layout(cmd).unwrap().0];
        p[..8].copy_from_slice(&0x1_0000_0000u64.to_le_bytes());
        if cmd != FREE {
            p[8..16].copy_from_slice(&0x2000u64.to_le_bytes());
        }
        if cmd == MAP_EXTERNAL {
            p[16..24].copy_from_slice(&0x2_0000_1000u64.to_le_bytes());
            p[24..40].copy_from_slice(&GID);
            p[40..60].fill(0);
            p[9240..9248].copy_from_slice(&1u64.to_le_bytes());
            p[9248..9252].copy_from_slice(&179u32.to_le_bytes());
            p[9252..9256].copy_from_slice(&0xc1d00033u32.to_le_bytes());
            p[9256..9260].copy_from_slice(&0xbeef0300u32.to_le_bytes());
        } else if cmd == UNMAP_EXTERNAL {
            p[16..32].copy_from_slice(&GID);
        }
        p
    }

    #[test]
    fn external_r615_layout_ignores_padding_status_and_inactive_gpus() {
        for (cmd, size, status) in [
            (0x49, 24, 16),
            (0x21, 9264, 9260),
            (0x42, 40, 32),
            (0x22, 16, 8),
        ] {
            assert_eq!(layout(cmd), Some((size, status)));
            let mut p = packet(cmd);
            let req = external(cmd, &p, &GID).unwrap();
            assert_eq!(req.base, 1 << 32);
            assert_eq!(req.len, if cmd == FREE { 0 } else { 8192 });
            if cmd == MAP_EXTERNAL {
                assert_eq!(req.offset, 0x2_0000_1000);
                assert_eq!(
                    (req.fd, req.client, req.memory),
                    (179, 0xc1d00033, 0xbeef0300)
                );
                p[40] = 1;
                assert_eq!(external(cmd, &p, &GID), Ok(req));
            } else {
                assert_eq!((req.fd, req.client, req.memory, req.offset), (0, 0, 0, 0));
            }
            assert_eq!(external(cmd, &p[..size - 1], &GID), Err(0x3a));
            p.push(0);
            assert_eq!(external(cmd, &p, &GID), Err(0x3a));
        }
        assert_eq!(external(REGISTER_GPU, &[0; 40], &GID), Err(0x56));
    }

    #[test]
    fn dynamic_parallelism_requires_one_aligned_gpu_page_and_exact_uuid() {
        let cmd = MAP_DYNAMIC_PARALLELISM_REGION;
        assert_eq!(layout(0x41), Some((40, 32)));
        let mut p = packet(cmd);
        p[16..32].copy_from_slice(&GID);
        for size in [4096u64, 65536] {
            p[8..16].copy_from_slice(&size.to_le_bytes());
            let req = external(cmd, &p, &GID).unwrap();
            assert_eq!((req.base, req.len, req.memory), (1 << 32, size, 0));
            assert_eq!(external(cmd, &p, &[2; 16]), Err(0x26));
            assert_eq!(external(cmd, &p[..39], &GID), Err(0x3a));
        }
        p[..8].copy_from_slice(&4096u64.to_le_bytes());
        assert_eq!(external(cmd, &p, &GID), Err(0x1e));
        p[..8].copy_from_slice(&(1u64 << 32).to_le_bytes());
        for (size, code) in [(0u64, 0x1e), (4097, 0x1e), (8192, 0x1e),
            (2 << 20, 0x56), (512 << 20, 0x56)] {
            p[8..16].copy_from_slice(&size.to_le_bytes());
            assert_eq!(external(cmd, &p, &GID), Err(code));
        }
    }

    #[test]
    fn semaphore_pool_uses_r615_defaults_or_one_uncached_atomic_gpu() {
        let cmd = ALLOC_SEMAPHORE_POOL;
        assert_eq!(layout(0x44), Some((9248, 9240)));
        let mut p = packet(cmd);
        p[9232..9240].fill(0);
        let req = external(cmd, &p, &GID).unwrap();
        assert_eq!((req.base, req.len), (1 << 32, 8192));
        assert_eq!(external(cmd, &p[..9247], &GID), Err(0x3a));
        p[9232] = 1;
        p[32..40].fill(0);
        assert_eq!(external(cmd, &p, &GID), Err(0x26));
        p[16..32].copy_from_slice(&GID);
        assert_eq!(external(cmd, &p, &GID), Ok(req));
        p[32] = 1;
        p[36] = 1;
        assert_eq!(external(cmd, &p, &GID), Ok(req));
        for (off, value, status) in [
            (32, 3, 0x56), (32, 4, 0x1f),
            (36, 3, 0x1f),
            (9232, 2, 0x1f), (9236, 1, 0x1f),
        ] {
            let mut bad = p.clone();
            bad[off] = value;
            assert_eq!(external(cmd, &bad, &GID), Err(status));
        }
        assert_eq!(layout(0x48), Some((24, 16)));
        assert_eq!(external(VALIDATE_VA_RANGE, &packet(0x48), &GID), Ok(req));
    }

    #[test]
    fn external_ranges_require_nonzero_aligned_nonwrapping_gpu_addresses() {
        for cmd in [CREATE_RANGE, MAP_EXTERNAL, UNMAP_EXTERNAL, FREE,
            ALLOC_SEMAPHORE_POOL, VALIDATE_VA_RANGE] {
            let mut p = packet(cmd);
            if cmd == ALLOC_SEMAPHORE_POOL {
                p[9232..9240].fill(0);
            }
            for (base, code) in [(0u64, 0x1e), (4097, 0x1e), (1 << 49, 0x5b)] {
                p[..8].copy_from_slice(&base.to_le_bytes());
                assert_eq!(external(cmd, &p, &GID), Err(code));
            }
            if cmd != FREE {
                p[..8].copy_from_slice(&((1u64 << 49) - 8192).to_le_bytes());
                assert!(external(cmd, &p, &GID).is_ok());
                for (length, code) in [
                    (0u64, 0x1e),
                    (8193, 0x1e),
                    (12288, 0x5b),
                    (u64::MAX - 4095, 0x1e),
                ] {
                    p[8..16].copy_from_slice(&length.to_le_bytes());
                    assert_eq!(external(cmd, &p, &GID), Err(code));
                }
            }
        }
    }

    #[test]
    fn external_maps_check_identity_offset_and_unsupported_pte_attributes() {
        for (cmd, at) in [(MAP_EXTERNAL, 24), (UNMAP_EXTERNAL, 16)] {
            let mut p = packet(cmd);
            p[at + 15] ^= 1;
            assert_eq!(external(cmd, &p, &GID), Err(0x26));
            p[at..at + 16].fill(0);
            assert_eq!(external(cmd, &p, &[0; 16]), Err(0x26));
        }
        for (at, value, code) in [
            (9240, 0u32, 0x1f),
            (9240, 2, 0x1f),
            (9244, 1, 0x1f),
            (9248, u32::MAX, 0x1f),
            (9252, 0, 0x33),
            (9256, 0, 0x33),
            (16, 1, 0x37),
            (40, 3, 0x56),
            (40, 4, 0x1f),
            (44, 3, 0x1f),
            (48, 1, 0x1f),
            (52, 4, 0x1f),
            (56, 1, 0x56),
            (56, 2, 0x1f),
        ] {
            let mut p = packet(MAP_EXTERNAL);
            p[at..at + 4].copy_from_slice(&value.to_le_bytes());
            assert_eq!(external(MAP_EXTERNAL, &p, &GID), Err(code));
        }
        let mut p = packet(MAP_EXTERNAL);
        p[48] = 1;
        p[52] = 3; // No 24-bit elements in the R615 enum.
        assert_eq!(external(MAP_EXTERNAL, &p, &GID), Err(0x1f));
        p[52] = 4;
        assert_eq!(external(MAP_EXTERNAL, &p, &GID), Err(0x56));
        p[16..24].copy_from_slice(&(u64::MAX - 4095).to_le_bytes());
        assert_eq!(external(MAP_EXTERNAL, &p, &GID), Err(0x37));
    }
}

pub(crate) const REGISTER_GPU: u32 = 0x25;
pub(crate) const UNREGISTER_GPU: u32 = 0x26;
pub(crate) const REGISTER_VA: u32 = 0x19;
pub(crate) const UNREGISTER_VA: u32 = 0x1a;
pub(crate) const REGISTER_CHANNEL: u32 = 0x1b;
pub(crate) const UNREGISTER_CHANNEL: u32 = 0x1c;
pub(crate) const PAGEABLE_GPU: u32 = 0x46;
pub(crate) const CREATE_RANGE: u32 = 0x49;
pub(crate) const MAP_EXTERNAL: u32 = 0x21;
pub(crate) const UNMAP_EXTERNAL: u32 = 0x42;
pub(crate) const MAP_DYNAMIC_PARALLELISM_REGION: u32 = 0x41;
pub(crate) const FREE: u32 = 0x22;
pub(crate) const ALLOC_SEMAPHORE_POOL: u32 = 0x44;
pub(crate) const VALIDATE_VA_RANGE: u32 = 0x48;
pub(crate) const SET_PREFERRED_LOCATION: u32 = 0x2a;
pub(crate) const UNSET_PREFERRED_LOCATION: u32 = 0x2b;
pub(crate) const ENABLE_READ_DUPLICATION: u32 = 0x2c;
pub(crate) const DISABLE_READ_DUPLICATION: u32 = 0x2d;
pub(crate) const SET_ACCESSED_BY: u32 = 0x2e;
pub(crate) const UNSET_ACCESSED_BY: u32 = 0x2f;
pub(crate) const MIGRATE: u32 = 0x33;
pub(crate) const CLEAN_UP_ZOMBIE_RESOURCES: u32 = 0x45;
pub(crate) const POPULATE_PAGEABLE: u32 = 0x47;

// R615 uvm_ioctl.h, uvm_types.h, nvlimits.h. Even a single GA106 uses
// the complete array of 32 GPUs x 8 sub-processors. Each entry consists
// of a 16-byte NvProcessorUuid followed by five NvU32 attributes.
const MAP_COUNT: usize = 24 + 32 * 8 * (16 + 5 * 4);
const MAP_FD: usize = MAP_COUNT + 8;
const POOL_COUNT: usize = MAP_COUNT - 8; // No memory offset before the GPU array.

pub(crate) fn layout(cmd: u32) -> Option<(usize, usize)> {
    Some(match cmd {
        INITIALIZE => (16, 8),
        MM_INITIALIZE | PAGEABLE_MEM_ACCESS => (8, 4),
        REGISTER_GPU => (40, 36),
        UNREGISTER_GPU | UNREGISTER_VA => (20, 16),
        REGISTER_VA => (32, 28),
        REGISTER_CHANNEL => (56, 48),
        UNREGISTER_CHANNEL => (12, 8),
        PAGEABLE_GPU => (24, 20),
        CREATE_RANGE | VALIDATE_VA_RANGE => (24, 16),
        ALLOC_SEMAPHORE_POOL => (POOL_COUNT + 16, POOL_COUNT + 8),
        MAP_EXTERNAL => (MAP_FD + 16, MAP_FD + 12),
        UNMAP_EXTERNAL | MAP_DYNAMIC_PARALLELISM_REGION => (40, 32),
        FREE => (16, 8),
        SET_PREFERRED_LOCATION => (40, 36),
        UNSET_PREFERRED_LOCATION | ENABLE_READ_DUPLICATION | DISABLE_READ_DUPLICATION => (24, 16),
        SET_ACCESSED_BY | UNSET_ACCESSED_BY => (40, 32),
        MIGRATE => (80, 72),
        CLEAN_UP_ZOMBIE_RESOURCES => (4, 0),
        POPULATE_PAGEABLE => (24, 20),
        _ => return None,
    })
}

pub(crate) fn word(data: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(data[i..i + 4].try_into().unwrap())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ChannelKey {
    pub(crate) client: u32,
    pub(crate) channel: u32,
}

// R615 uvm_user_channel.c, uvm_user_channel_create: base and length
// delimit the allocator's search window only when RM requests UVM-owned
// context mappings. Nova already promotes GR under the pinned TSG in
// RM_GR_WINDOW. CE needs no such mappings. Never install PTEs at a
// user-selected address for these privileged resources.
pub(crate) fn channel(cmd: u32, p: &[u8], gid: &[u8; 16]) -> Result<(ChannelKey, Option<u32>), u32> {
    if !matches!(cmd, REGISTER_CHANNEL | UNREGISTER_CHANNEL) {
        return Err(0x56);
    }
    if layout(cmd).map(|l| l.0) != Some(p.len()) {
        return Err(0x3a);
    }
    let (off, fd) = if cmd == REGISTER_CHANNEL {
        if *gid == [0; 16] || p[..16] != *gid {
            return Err(0x26);
        }
        let fd = word(p, 16);
        if fd > i32::MAX as u32 {
            return Err(0x1f);
        }
        (20, Some(fd))
    } else {
        (0, None)
    };
    let key = ChannelKey { client: word(p, off), channel: word(p, off + 4) };
    if key.client == 0 || key.channel == 0 {
        return Err(0x21);
    }
    Ok((key, fd))
}

/// No generated handles or user pointers. The file registry must resolve
/// the control fd and memory under the registered VA and retain the backing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct External {
    pub(crate) base: u64,
    pub(crate) len: u64,
    pub(crate) offset: u64,
    pub(crate) fd: u32,
    pub(crate) client: u32,
    pub(crate) memory: u32,
}

pub(crate) fn external(cmd: u32, p: &[u8], gid: &[u8; 16]) -> Result<External, u32> {
    if !matches!(cmd, CREATE_RANGE | MAP_EXTERNAL | UNMAP_EXTERNAL | FREE
        | ALLOC_SEMAPHORE_POOL | VALIDATE_VA_RANGE | MAP_DYNAMIC_PARALLELISM_REGION) {
        return Err(0x56);
    }
    if layout(cmd).map(|l| l.0) != Some(p.len()) {
        return Err(0x3a);
    }
    let wide = |i: usize| u64::from_le_bytes(p[i..i + 8].try_into().unwrap());
    let base = wide(0);
    // FREE identifies the existing range by its start, without a length.
    let len = if cmd == FREE { 0 } else { wide(8) };
    if base == 0 || (base | len) & 4095 != 0 || (cmd != FREE && len == 0) {
        return Err(0x1e);
    }
    let end = base.checked_add(len).ok_or(0x1eu32)?;
    if base >= 1 << 49 || end > 1 << 49 {
        return Err(0x5b);
    }
    let mut req = External {
        base,
        len,
        ..External::default()
    };
    if cmd == ALLOC_SEMAPHORE_POOL {
        // R615 uvm_va_range_create_semaphore_pool defaults to atomic RW,
        // uncached on every registered GPU. uvm_mem_translate_gpu_attributes
        // reads just mapping type and cache policy, not external image fields.
        match wide(POOL_COUNT) {
            0 => return Ok(req),
            1 => {}
            _ => return Err(0x1f),
        }
        let (access, cache) = (word(p, 32), word(p, 36));
        if access > 3 || cache > 2 {
            return Err(0x1f);
        }
        // Nova's coherent RAM leaf is SYS_COH | VOLATILE | VALID.
        // Default (0), ReadWriteAtomic (1), and ReadWrite (2) are safe;
        // ReadOnly (3) requires RO PTE enforcement and stays rejected.
        if access > 2 || cache > 2 {
            return Err(0x56);
        }
    } else if cmd == MAP_EXTERNAL {
        if wide(MAP_COUNT) != 1 {
            return Err(0x1f);
        }
        req.offset = wide(16);
        if req.offset & 4095 != 0 || req.offset.checked_add(len).is_none() {
            return Err(0x37);
        }
        req.fd = word(p, MAP_FD);
        req.client = word(p, MAP_FD + 4);
        req.memory = word(p, MAP_FD + 8);
        if req.fd > i32::MAX as u32 {
            return Err(0x1f);
        }
        if req.client == 0 || req.memory == 0 {
            return Err(0x33);
        }
        // nv_uvm_user_types.h. Never weaken a requested protection or
        // silently drop a cache, kind, or compression override.
        let [access, cache, format, bits, compression] = [40, 44, 48, 52, 56].map(|i| word(p, i));
        if access > 3
            || cache > 2
            || format > 1
            || compression > 1
            || !matches!(bits, 0..=2 | 4..=6)
            || (format == 0) != (bits == 0)
        {
            return Err(0x1f);
        }
        // Default (0), ReadWriteAtomic (1), and ReadWrite (2) map to the
        // ordinary local/sysmem PTE; ReadOnly (3) stays rejected until RO PTEs exist.
        if access > 2 || cache > 2 || format != 0 || compression != 0 {
            return Err(0x56);
        }
    }
    let uuid = match cmd {
        ALLOC_SEMAPHORE_POOL => &p[16..32],
        MAP_EXTERNAL => &p[24..40],
        UNMAP_EXTERNAL | MAP_DYNAMIC_PARALLELISM_REGION => &p[16..32],
        _ => return Ok(req),
    };
    if *gid == [0; 16] || uuid != gid {
        return Err(0x26);
    }
    if cmd == MAP_DYNAMIC_PARALLELISM_REGION {
        // R615 uvm_map_sked_reflected_range: exactly one hardware page.
        // GA106 also supports directory leaves, which Nova cannot emit.
        if base % len != 0 {
            return Err(0x1e);
        }
        match len {
            4096 | 65536 => {}
            2_097_152 | 536_870_912 => return Err(0x56),
            _ => return Err(0x1e),
        }
    }
    Ok(req)
}

impl<T> Space<T> {
    pub(crate) fn dispatch(
        &mut self,
        cmd: u32,
        p: &mut [u8],
        gid: &[u8; 16],
        va: Option<T>,
    ) -> u32 {
        if layout(cmd).map(|p| p.0) != Some(p.len()) {
            return 0x1f;
        }
        if cmd == INITIALIZE {
            return self.initialize(u64::from_le_bytes(p[..8].try_into().unwrap()));
        }
        if !self.initialized() {
            return 0x16;
        }
        if cmd == PAGEABLE_MEM_ACCESS {
            p[0] = 1;
            return 0;
        }
        if matches!(cmd, MM_INITIALIZE | REGISTER_CHANNEL | UNREGISTER_CHANNEL) {
            return 0x1f;
        }
        if gid == &[0; 16] || p[..16] != *gid {
            return 0x12;
        }
        if cmd == REGISTER_GPU {
            if self.gpu {
                return 0x26;
            }
            if word(p, 32) != 0 {
                return 0x56;
            } // no MIG partitions
            self.gpu = true;
            p[16] = 0;
            p[20..24].copy_from_slice(&(-1i32).to_le_bytes());
            return 0;
        }
        if !self.gpu {
            return 0x26;
        }
        match cmd {
            PAGEABLE_GPU => p[16] = 1,
            UNREGISTER_GPU => {
                self.va = None;
                self.gpu = false;
            }
            REGISTER_VA if self.va.is_none() => {
                let Some(space) = va else { return 0x33 };
                self.va = Some(space);
            }
            UNREGISTER_VA if self.va.is_some() => self.va = None,
            _ => return 0x26,
        }
        0
    }
}

impl<T> Default for Space<T> {
    fn default() -> Self {
        Self {
            flags: None,
            gpu: false,
            va: None,
        }
    }
}

#[test]
fn discovery_rebinds_only_a_validated_rm_space() {
    use std::sync::Arc;
    let gid = [3; 16];
    let mut s = Space::default();
    let mut gpu = [0; 40];
    let mut req = [0; 32];
    let v = Arc::new(1);
    req[..16].copy_from_slice(&gid);
    assert_eq!(s.dispatch(REGISTER_GPU, &mut gpu, &gid, None), 0x16);
    assert_eq!(s.initialize(0), 0);
    assert_eq!(s.dispatch(REGISTER_GPU, &mut gpu, &gid, None), 0x12);
    gpu[..16].copy_from_slice(&gid);
    assert_eq!(s.dispatch(REGISTER_GPU, &mut gpu, &gid, None), 0);
    assert_eq!(s.dispatch(REGISTER_GPU, &mut gpu, &gid, None), 0x26);
    assert_eq!(s.dispatch(REGISTER_VA, &mut req, &gid, None), 0x33);
    assert_eq!(s.dispatch(REGISTER_VA, &mut req, &gid, Some(v.clone())), 0);
    assert!(Arc::ptr_eq(s.va().unwrap(), &v));
    assert_eq!(
        s.dispatch(REGISTER_VA, &mut req, &gid, Some(v.clone())),
        0x26
    );
    assert_eq!(Arc::strong_count(&v), 2);
    assert_eq!(s.dispatch(UNREGISTER_VA, &mut req[..20], &gid, None), 0);
    assert!(s.va().is_none());
    assert_eq!(Arc::strong_count(&v), 1);
    assert_eq!(s.dispatch(REGISTER_VA, &mut req, &gid, Some(v.clone())), 0);
    assert_eq!(s.dispatch(UNREGISTER_GPU, &mut req[..20], &gid, None), 0);
    assert_eq!(Arc::strong_count(&v), 1);
    assert_eq!(s.dispatch(PAGEABLE_GPU, &mut req[..24], &gid, None), 0x26);
    assert_eq!(s.dispatch(REGISTER_GPU, &mut [], &gid, None), 0x1f);
}
