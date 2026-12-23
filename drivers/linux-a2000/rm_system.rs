// SPDX-License-Identifier: GPL-2.0
//! Linux R615 NVOS54 discovery for one registered PCI GA106.
//! Wire formats: nvos.h and the ctrl0000, ctrl0080 and ctrl2080 headers.
//! The caller owns uaccess, command routing, handles and the live device ref.
#![forbid(unsafe_code)]

#[cfg(not(test))]
use super::abi::{Card, VERSION};
#[cfg(test)]
use super::rm_abi::{Card, VERSION};

const OK: u32 = 0;
const HOST_GET_CAPS_V2: u32 = 0x801402;
const SYNC_GPU_BOOST_GROUP_INFO: u32 = 0xa04;
const SYSTEM_GET_P2P_CAPS_MATRIX: u32 = 0x13a;
const SYSTEM_GET_FEATURES: u32 = 0x1f0;
const INVALID_ARGUMENT: u32 = 0x1f;
const INVALID_DATA: u32 = 0x25;
const INVALID_FLAGS: u32 = 0x29;
const INVALID_PARAM_STRUCT: u32 = 0x3a;
const INVALID_PARAMETER: u32 = 0x3b;
const INVALID_POINTER: u32 = 0x3d;
const NOT_SUPPORTED: u32 = 0x56;
const OBJECT_NOT_FOUND: u32 = 0x57;

const GET_ATTACHED_IDS: u32 = 0x201;
const GET_ID_INFO: u32 = 0x202;
const GET_DEVICE_IDS: u32 = 0x204;
const GET_ID_INFO_V2: u32 = 0x205;
const GET_PROBED_IDS: u32 = 0x214;
const ATTACH_IDS: u32 = 0x215;
const DETACH_IDS: u32 = 0x216;
const GET_PCI_INFO: u32 = 0x21b;
const GET_UUID_FROM_GPU_ID: u32 = 0x275;
const QUERY_DRAIN_STATE: u32 = 0x279;
const GET_ACTIVE_DEVICE_IDS: u32 = 0x288;
const ASYNC_ATTACH_ID: u32 = 0x289;
const WAIT_ATTACH_ID: u32 = 0x290;
const GSYNC_GET_ATTACHED_IDS: u32 = 0x301;
const GET_ADDR_SPACE_TYPE: u32 = 0xd01;
const EXPORT_OBJECT_TO_FD: u32 = 0x3d05;
pub(crate) const IMPORT_OBJECT_FROM_FD: u32 = 0x3d06;
pub(crate) const GET_EXPORT_OBJECT_INFO: u32 = 0x3d08;
pub(crate) const CREATE_EXPORT_OBJECT_FD: u32 = 0x3d0a;
pub(crate) const EXPORT_OBJECTS_TO_FD: u32 = 0x3d0b;
pub(crate) const IMPORT_OBJECTS_FROM_FD: u32 = 0x3d0c;
pub(crate) const EXPORT_OBJECTS_MAX: usize = 512;
pub(crate) const IMPORT_OBJECTS_MAX: usize = 128;
pub(crate) const EXPORT_META_BYTES: usize = 64;
const GET_NUM_SUBDEVICES: u32 = 0x800280;
const GET_VIRTUALIZATION_MODE: u32 = 0x800289;
const GET_CLASSLIST_V2: u32 = 0x800292;
const GET_VA_CAPS: u32 = 0x801806;
const DMA_GET_CAPS: u32 = 0x80180d;
const GET_INFO_V2: u32 = 0x20800102;
const GET_SIMULATION_INFO: u32 = 0x20800119;
const GET_ID: u32 = 0x20800142;

const CLASS_CAPACITY: usize = 200;
const INFO_CAPACITY: usize = 72;
const FORWARD_TO_PHYSICAL: u32 = 1 << 31;

pub(crate) const SYSMEM: u32 = 1;
pub(crate) const VIDMEM: u32 = 2;
pub(crate) const REGMEM: u32 = 3;

const ID_TABLE: usize = 32 * 4;
const INVALID_ID: u32 = u32::MAX;
const ALL_IDS: u32 = 0xffff;

// ctrl0000system.h: two counts, two ID arrays, five square NvU32 matrices.
const P2P_GROUP: usize = 8;
const P2P_OUTPUT: usize = 8 + 2 * P2P_GROUP * 4;
const P2P_BYTES: usize = P2P_OUTPUT + 5 * P2P_GROUP * P2P_GROUP * 4;

/// Input to the file registry. The RM object and device are handles in
/// Request::client. The destination fd was opened by the userspace RMAPI.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Export {
    pub(crate) fd: u32,
    pub(crate) device: u32,
    pub(crate) object: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Request {
    pub(crate) client: u32,
    pub(crate) object: u32,
    pub(crate) cmd: u32,
    pub(crate) ptr: u64,
    pub(crate) size: usize,
}

// Offsets are relative to the already size-checked x86-64 ABI structure.
fn word(data: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]])
}

fn put(data: &mut [u8], i: usize, value: u32) {
    data[i..i + 4].copy_from_slice(&value.to_le_bytes());
}

// subdevice_ctrl_gpu_kernel.c:getGpuInfos. Report software services only
// when this adapter implements them. No synthetic ECID, PDI or fuse values.
fn host_info(index: u32, sm: u32) -> Option<u32> {
    match index {
        0x12 | 0x13 => Some(0), // legacy netlist revisions
        0x1f => Some(1),        // system memory access
        0x22 | 0x28 => Some(0), // single GPU board, no NVSwitch
        0x2a => Some(0),        // GA106 has no MIG
        0x2b => Some(0),        // no split VA management in Nova
        0x2c if (50..=255).contains(&sm) => Some(((sm / 10) << 8) | (sm % 10)),
        0x2d | 0x30 => Some(0), // neither FLA nor ATS
        0x2f => Some(1),        // GA106 per-runlist CHRAM, g_kernel_fifo_nvoc.c
        0x31 => Some(2),        // NVENC stats reporting not supported
        0x34 => Some(1),        // the adapter requires a live KMS session
        0x35 => Some(0),        // desktop A2000
        0x36 | 0x37 => Some(0), // RM profiling and debugging unavailable
        0x3a..=0x3c => Some(0), // no local EGM, self-hosting or CMP SKU
        0x3d => Some(0),        // no RM export to DMA-BUF
        0x3f => Some(0),        // no resetless MIG
        0x41..=0x43 => Some(0), // no localization, non-PASID ATS or system FLA
        0x44 | 0x46 => Some(0), // no coherent CPU caching of GA106 VRAM
        0x45 => Some(0),        // physical compression backing, g_mem_mgr_nvoc.c
        _ => None,
    }
}

/// NV0041_CTRL_CMD_GET_SURFACE_INFO on cacheable shmem without compression.
/// Flags describe PTE granularity and storage format, independent of pitch.
pub(crate) fn surface_info(pairs: &mut [u8], bytes: u64, block: bool) -> Result<(), u32> {
    if pairs.is_empty() || pairs.len() % 8 != 0 || bytes & 4095 != 0 || bytes >> 44 != 0 {
        return Err(INVALID_PARAMETER);
    }
    for pair in pairs.chunks_exact_mut(8) {
        let data = match word(pair, 0) {
            1 | 5 => 0,
            2 => bytes as u32,
            3 => (bytes >> 32) as u32,
            7 => (bytes >> 12) as u32,
            8 => (1 << 29) | (1 << 23) | (u32::from(block) << 17),
            9 => SYSMEM,
            _ => return Err(INVALID_PARAMETER),
        };
        put(pair, 4, data);
    }
    Ok(())
}

// The compatibility level and official branch are pinned to the Linux
// GSP package (nvBldVer.h). Nova is an independent build without a CL.
pub(crate) const BUILD_STRINGS: [&[u8]; 3] = [
    VERSION,
    b"rel/gpu_drv/r615/r617_07-228\0",
    b"Rust Nova R615 ABI for Linux\0",
];

impl Request {
    pub(crate) fn build_version(&self, params: &mut [u8]) -> Result<Option<[u64; 3]>, u32> {
        self.check(0x101, params, 40)?;
        let required = BUILD_STRINGS.iter().map(|s| s.len()).max().unwrap_or(0) as u32;
        let addresses = [8, 16, 24]
            .map(|off| u64::from(word(params, off)) | (u64::from(word(params, off + 4)) << 32));
        if addresses.contains(&0) {
            put(params, 0, required);
            return Ok(None);
        }
        if word(params, 0) < required {
            return Err(INVALID_PARAM_STRUCT);
        }
        put(params, 32, 0);
        put(params, 36, 39_079_891);
        Ok(Some(addresses))
    }

    /// Decode NVOS54_PARAMETERS. The last word is output-only NV_STATUS.
    /// Non-root controls may have no parameters. No IRQL, lock bypass or
    /// FINN serialization is available on this userspace entry point.
    pub(crate) fn parse(data: &[u8]) -> Result<Self, u32> {
        if data.len() != 32 {
            return Err(INVALID_PARAM_STRUCT);
        }
        if word(data, 12) != 0 {
            return Err(INVALID_FLAGS);
        }
        let ptr = u64::from(word(data, 16)) | (u64::from(word(data, 20)) << 32);
        let size = word(data, 24) as usize;
        if size > 16384 {
            return Err(INVALID_PARAM_STRUCT);
        }
        if size != 0 && (ptr == 0 || ptr.checked_add(size as u64).is_none()) {
            return Err(INVALID_POINTER);
        }
        Ok(Self {
            client: word(data, 0),
            object: word(data, 4),
            cmd: word(data, 8),
            ptr,
            size,
        })
    }

    fn check(&self, cmd: u32, params: &[u8], size: usize) -> Result<(), u32> {
        if self.cmd != cmd {
            return Err(NOT_SUPPORTED);
        }
        if self.size != size || params.len() != size {
            return Err(INVALID_PARAM_STRUCT);
        }
        Ok(())
    }

    /// Only for a verified device. The DMA table describes the GA106 HAL
    /// (g_virt_mem_allocator_nvoc.c), independently of any one VA allocation.
    pub(crate) fn device(&self, params: &mut [u8]) -> u32 {
        let size = match self.cmd {
            GET_NUM_SUBDEVICES => 4,
            HOST_GET_CAPS_V2 => 3,
            DMA_GET_CAPS => 12,
            _ => return NOT_SUPPORTED,
        };
        if self.size != size || params.len() != size {
            return INVALID_PARAM_STRUCT;
        }
        if self.cmd == HOST_GET_CAPS_V2 {
            // x86 Q35: coherent DMA and no NVIDIA host bridge affected by
            // the CPU write workaround in ctrl0080host.h.
            params.fill(0);
        } else if self.cmd == GET_NUM_SUBDEVICES {
            put(params, 0, 1);
        } else {
            if word(params, 0) != 8 {
                return INVALID_ARGUMENT;
            }
            // 32-bit pointer enforcement, sparse virtual, multiple VA spaces.
            // No independent shader access flags.
            params[4..].fill(0);
            params[4] = 0x01 | 0x08 | 0x10;
        }
        OK
    }

    /// device_ctrl.c distinguishes physical PCI passthrough (NMOS) from
    /// virtual GPUs (VGX). This adapter only registers the real GA106 PF.
    pub(crate) fn virtualization(&self, params: &mut [u8], passthrough: bool) -> u32 {
        if let Err(status) = self.check(GET_VIRTUALIZATION_MODE, params, 8) {
            return status;
        }
        put(params, 0, u32::from(passthrough));
        params[4] = 0; // isGridBuild, followed by three untouched padding bytes
        OK
    }

    /// R615 DMA_ADV_SCHED_GET_VA_CAPS. Resolve hVASpace (including 0)
    /// under the client's registry lock. The callback returns the actual
    /// usable start and big page size of the resolved VA space in bytes.
    pub(crate) fn va_caps(
        &self,
        params: &mut [u8],
        lookup: impl FnOnce(u32) -> Result<(u64, u32), u32>,
    ) -> u32 {
        if let Err(status) = self.check(GET_VA_CAPS, params, 192) {
            return status;
        }
        let (start, big) = match lookup(word(params, 164)) {
            Ok(space) => space,
            Err(OK) => return INVALID_DATA,
            Err(status) => return status,
        };
        // GMMU v2 has a 49-bit root and two terminal page tables under
        // each PDE0. Both span 2 MiB and use 8-byte entries.
        const VA_BITS: u32 = 49;
        const PDE_BITS: u32 = 21;
        const COVERAGE: u32 = 1 << PDE_BITS;
        const SMALL: u32 = 4096;
        const COMPRESSION: u32 = 65536;
        if !matches!(big, 65536 | 131072)
            || start >= 1u64 << VA_BITS
            || start & u64::from(big - 1) != 0
        {
            return INVALID_DATA;
        }
        put(params, 0, VA_BITS);
        put(params, 4, PDE_BITS);
        put(params, 8, 1); // num4KPageTableFormats
        put(params, 12, big);
        put(params, 16, COMPRESSION);
        put(params, 20, 1); // dualPageTableSupported
        put(params, 24, big); // idealVRAMPageSize
        put(params, 28, (COVERAGE / big) * 8);
        put(params, 32, COVERAGE);
        put(params, 36, (COVERAGE / SMALL) * 8);
        put(params, 40, COVERAGE);
        // Leave the other 15 format slots, hVASpace and padding intact.
        params[168..176].copy_from_slice(&start.to_le_bytes());
        put(params, 176, 0); // allocation index on silicon, not a handle or internal ID
                             // g_kern_gmmu_nvoc.c enables both 2 MiB and 512 MiB on GA106,
                             // without the 256 GiB capability of newer GMMUs.
        let mask = u64::from(SMALL | big | COVERAGE | (1 << 29));
        params[184..192].copy_from_slice(&mask.to_le_bytes());
        OK
    }

    pub(crate) fn subdevice(&self, params: &mut [u8], card: &Card) -> u32 {
        let value = match self.cmd {
            GET_ID => card.gpu_id,
            GET_SIMULATION_INFO => 0, // actual silicon, including via VFIO
            _ => return NOT_SUPPORTED,
        };
        if self.size != 4 || params.len() != 4 {
            return INVALID_PARAM_STRUCT;
        }
        put(params, 0, value);
        OK
    }

    /// Output-only list from the device already held by Core. Check the
    /// GA106 graphics and FIFO classes also required by render_info::query.
    #[inline(never)]
    pub(crate) fn classlist(
        &self,
        params: &mut [u8],
        query: impl FnOnce(&mut [u8]) -> bool,
    ) -> u32 {
        let mut reply = [0; 4 + 4 * CLASS_CAPACITY];
        if let Err(status) = self.check(GET_CLASSLIST_V2, params, reply.len()) {
            return status;
        }
        if !query(&mut reply) {
            return NOT_SUPPORTED;
        }
        let count = word(&reply, 0) as usize;
        if !(1..=CLASS_CAPACITY).contains(&count) {
            return INVALID_DATA;
        }
        let mut graphics = false;
        let mut fifo = false;
        for i in 0..count {
            match word(&reply, 4 + 4 * i) {
                0xc797 => graphics = true,
                0xc36f | 0xc46f | 0xc56f => fifo = true,
                // NV01_ROOT is class zero in R615 cl0000.h.
                u32::MAX => return INVALID_DATA,
                _ => (),
            }
        }
        if !graphics || !fifo {
            return INVALID_DATA;
        }
        // Do not release uncounted bytes from firmware to userspace.
        let used = 4 + count * 4;
        params[..used].copy_from_slice(&reply[..used]);
        params[used..].fill(0);
        OK
    }

    /// Rebuild a compact list of hardware-only queries. No unused slot,
    /// caller-supplied data or routing bits may enter the GSP packet.
    #[inline(never)]
    pub(crate) fn gpu_info(
        &self,
        params: &mut [u8],
        sm: u32,
        query: impl FnOnce(&mut [u8]) -> bool,
    ) -> u32 {
        let mut reply = [0; 4 + INFO_CAPACITY * 8];
        if let Err(status) = self.check(GET_INFO_V2, params, reply.len()) {
            return status;
        }
        let count = word(params, 0) as usize;
        if !(1..=INFO_CAPACITY).contains(&count) {
            return INVALID_ARGUMENT;
        }
        let mut forwarded = 0;
        for i in 0..count {
            let index = word(params, 4 + i * 8);
            // Only default-type GA106 queries. Exclude the caller's own
            // forwarding marker even when set on a valid index.
            if index >= INFO_CAPACITY as u32 {
                return INVALID_ARGUMENT;
            }
            if super::rm_query::physical_index(index) {
                put(&mut reply, 4 + forwarded * 8, index | FORWARD_TO_PHYSICAL);
                forwarded += 1;
            } else if host_info(index, sm).is_none() {
                return NOT_SUPPORTED;
            }
        }
        if forwarded != 0 {
            put(&mut reply, 0, forwarded as u32);
            if !super::rm_query::gpu_info_indices(&reply) || !query(&mut reply) {
                return NOT_SUPPORTED;
            }
            if word(&reply, 0) != forwarded as u32 {
                return INVALID_DATA;
            }
            let mut slot = 4;
            for i in 0..count {
                let index = word(params, 4 + i * 8);
                if super::rm_query::physical_index(index) {
                    if word(&reply, slot) & !FORWARD_TO_PHYSICAL != index {
                        return INVALID_DATA;
                    }
                    slot += 8;
                }
            }
        }
        // Commit only after the complete reply has passed validation.
        let mut slot = 8;
        for i in 0..count {
            let index = word(params, 4 + i * 8);
            let data = host_info(index, sm).unwrap_or_else(|| {
                let value = word(&reply, slot);
                slot += 8;
                value
            });
            put(params, 8 + i * 8, data);
        }
        OK
    }

    /// Decode only. The caller must pin the exported object on the target
    /// control file before reporting success. R615 os.c ignores hParent and
    /// leaves the input buffer untouched. EMPTY_FD is userspace-only.
    pub(crate) fn export(&self, params: &[u8]) -> Result<Export, u32> {
        self.check(EXPORT_OBJECT_TO_FD, params, 24)?;
        let fd = word(params, 16);
        if word(params, 0) != 1 || fd > i32::MAX as u32 || word(params, 20) & 1 != 0 {
            return Err(INVALID_PARAMETER);
        }
        Ok(Export {
            device: word(params, 4),
            object: word(params, 12),
            fd,
        })
    }

    /// ctrl0000unix.h places the source descriptor before the RM object.
    /// The destination is hParent, not hDevice (R615 os.c, RmImportObject).
    pub(crate) fn import(&self, params: &[u8]) -> Result<Export, u32> {
        self.check(IMPORT_OBJECT_FROM_FD, params, 20)?;
        let fd = word(params, 0);
        let parent = word(params, 12);
        if word(params, 4) != 1 || fd > i32::MAX as u32 || parent == 0 {
            return Err(INVALID_PARAMETER);
        }
        Ok(Export {
            fd,
            device: parent,
            object: word(params, 16),
        })
    }

    /// NV0000_CTRL_CMD_OS_UNIX_GET_EXPORT_OBJECT_INFO (0x3d08), 80 bytes.
    pub(crate) fn export_info_fd(&self, params: &[u8]) -> Result<u32, u32> {
        self.check(GET_EXPORT_OBJECT_INFO, params, 80)?;
        let fd = word(params, 0);
        if fd > i32::MAX as u32 {
            return Err(INVALID_PARAMETER);
        }
        Ok(fd)
    }

    pub(crate) fn write_export_info(
        params: &mut [u8],
        device_instance: u32,
        gpu_instance_id: u32,
        max_objects: u16,
        metadata: &[u8; EXPORT_META_BYTES],
    ) {
        put(params, 4, device_instance);
        put(params, 8, gpu_instance_id);
        params[12..14].copy_from_slice(&max_objects.to_le_bytes());
        params[14..14 + EXPORT_META_BYTES].copy_from_slice(metadata);
    }

    /// NV0000_CTRL_CMD_OS_UNIX_CREATE_EXPORT_OBJECT_FD (0x3d0a), 76 bytes.
    pub(crate) fn create_export_fd(&self, params: &[u8]) -> Result<(u32, u32, u16, [u8; EXPORT_META_BYTES]), u32> {
        self.check(CREATE_EXPORT_OBJECT_FD, params, 76)?;
        let device = word(params, 0);
        let max_objects = u16::from_le_bytes([params[4], params[5]]);
        let fd = word(params, 72);
        if fd > i32::MAX as u32 || max_objects == 0 || usize::from(max_objects) > EXPORT_OBJECTS_MAX {
            return Err(INVALID_PARAMETER);
        }
        let mut meta = [0u8; EXPORT_META_BYTES];
        meta.copy_from_slice(&params[6..6 + EXPORT_META_BYTES]);
        Ok((fd, device, max_objects, meta))
    }

    /// NV0000_CTRL_CMD_OS_UNIX_EXPORT_OBJECTS_TO_FD (0x3d0b), 2128 bytes.
    pub(crate) fn export_objects<'a>(
        &self,
        params: &'a [u8],
    ) -> Result<(u32, u32, u16, [u8; EXPORT_META_BYTES], u16, u16, &'a [u8]), u32> {
        self.check(EXPORT_OBJECTS_TO_FD, params, 2128)?;
        let fd = word(params, 0);
        let device = word(params, 4);
        let max_objects = u16::from_le_bytes([params[8], params[9]]);
        let num_objects = u16::from_le_bytes([params[2124], params[2125]]);
        let index = u16::from_le_bytes([params[2126], params[2127]]);
        if fd > i32::MAX as u32
            || usize::from(max_objects) > EXPORT_OBJECTS_MAX
            || usize::from(num_objects) > EXPORT_OBJECTS_MAX
        {
            return Err(INVALID_PARAMETER);
        }
        let mut meta = [0u8; EXPORT_META_BYTES];
        meta.copy_from_slice(&params[10..10 + EXPORT_META_BYTES]);
        Ok((fd, device, max_objects, meta, num_objects, index, &params[76..2124]))
    }

    /// NV0000_CTRL_CMD_OS_UNIX_IMPORT_OBJECTS_FROM_FD (0x3d0c), 652 bytes.
    pub(crate) fn import_objects(&self, params: &[u8]) -> Result<(u32, u32, u16, u16), u32> {
        self.check(IMPORT_OBJECTS_FROM_FD, params, 652)?;
        let fd = word(params, 0);
        let parent = word(params, 4);
        let num_objects = u16::from_le_bytes([params[648], params[649]]);
        let index = u16::from_le_bytes([params[650], params[651]]);
        if fd > i32::MAX as u32 || parent == 0 || usize::from(num_objects) > IMPORT_OBJECTS_MAX {
            return Err(INVALID_PARAMETER);
        }
        Ok((fd, parent, num_objects, index))
    }

    /// Only the client's live resource can identify its mapping type.
    /// In particular, a VA space handle alone says nothing about placement.
    pub(crate) fn address_space(
        &self,
        params: &mut [u8],
        lookup: impl FnOnce(u32, u32) -> Result<u32, u32>,
    ) -> u32 {
        if let Err(status) = self.check(GET_ADDR_SPACE_TYPE, params, 12) {
            return status;
        }
        match lookup(word(params, 0), word(params, 4)) {
            Ok(space @ (SYSMEM | VIDMEM | REGMEM)) => {
                put(params, 8, space);
                OK
            }
            Ok(_) | Err(OK) => NOT_SUPPORTED,
            Err(status) => status,
        }
    }

    /// GSP's 16-byte GID_SHA1 is the board identity, independent of BDF.
    pub(crate) fn gpu_uuid(&self, params: &mut [u8], card: &Card, gid: &[u8; 16]) -> u32 {
        let subdevice = self.cmd == 0x2080014a;
        let cmd = if subdevice { 0x2080014a } else { GET_UUID_FROM_GPU_ID };
        if let Err(status) = self.check(cmd, params, 268) {
            return status;
        }
        if !subdevice && word(params, 0) != card.gpu_id {
            return OBJECT_NOT_FOUND;
        }
        let flags = word(params, 4);
        if flags & 4 != 0 || (subdevice && !matches!(flags, 0 | 2)) {
            return INVALID_FLAGS; // gpuGetGidInfo only supports SHA1
        }
        if *gid == [0; 16] {
            return INVALID_DATA;
        }
        // gpumgrGetGpuUuidInfo selects raw bytes for FORMAT_BINARY, and
        // nvGetUuidString otherwise. R615 copies only uuidStrLen bytes.
        let (base, length) = if subdevice { (12, 8) } else { (8, 264) };
        if flags & 3 == 2 {
            params[base..base+16].copy_from_slice(gid);
            put(params, length, 16);
        } else {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            let out = &mut params[base..base+41];
            out[..4].copy_from_slice(b"GPU-");
            let mut cursor = 4;
            for (i, &byte) in gid.iter().enumerate() {
                if matches!(i, 4 | 6 | 8 | 10) {
                    out[cursor] = b'-';
                    cursor += 1;
                }
                out[cursor] = HEX[usize::from(byte >> 4)];
                out[cursor + 1] = HEX[usize::from(byte & 15)];
                cursor += 2;
            }
            out[cursor] = 0;
            put(params, length, 41);
        }
        OK
    }

    /// Only for a verified ROOT handle. `in_use` reflects live references
    /// to the GPU from all RM clients, not just the querying client.
    pub(crate) fn run(&self, params: &mut [u8], card: &Card, in_use: bool) -> u32 {
        let expected = match self.cmd {
            GET_ATTACHED_IDS | DETACH_IDS => ID_TABLE,
            GET_ID_INFO => 40,
            GET_DEVICE_IDS | SYSTEM_GET_FEATURES | 0x27b | 0x136 | ASYNC_ATTACH_ID
            | WAIT_ATTACH_ID => 4,
            SYSTEM_GET_P2P_CAPS_MATRIX => P2P_BYTES,
            SYNC_GPU_BOOST_GROUP_INFO => 2244,
            GET_ID_INFO_V2 => 32,
            GET_PROBED_IDS => 3 * ID_TABLE,
            ATTACH_IDS => ID_TABLE + 4,
            GET_PCI_INFO | QUERY_DRAIN_STATE => 12,
            GET_ACTIVE_DEVICE_IDS => 4 + 256 * 12,
            GSYNC_GET_ATTACHED_IDS => 16,
            _ => return NOT_SUPPORTED,
        };
        let size_ok = if self.cmd == ATTACH_IDS {
            (self.size == ID_TABLE || self.size == ID_TABLE + 4) && params.len() == self.size
        } else {
            self.size == expected && params.len() == expected
        };
        if !size_ok {
            return INVALID_PARAM_STRUCT;
        }
        let gpu = card.gpu_id;
        match self.cmd {
            // No SLI, IMEX channels or RM test-only code in Nova.
            // No synchronized boost groups on the single adapter. Only
            // groupCount is defined for the empty enumeration.
            // CUDA stream memory operations aren't enabled in this RM.
            SYNC_GPU_BOOST_GROUP_INFO | SYSTEM_GET_FEATURES | 0x27b => put(params, 0, 0),
            0x136 => put(params, 0, 1), // FABRIC_STATUS_SKIP for a PCIe-only PF
            SYSTEM_GET_P2P_CAPS_MATRIX => {
                // An empty B means compare A with itself. ID slots outside
                // the supplied counts are ignored, including all of B then.
                let a = word(params, 0) as usize;
                let b = word(params, 4) as usize;
                if !(1..=P2P_GROUP).contains(&a) || b > P2P_GROUP {
                    return INVALID_ARGUMENT;
                }
                for (base, count) in [(8, a), (8 + 4 * P2P_GROUP, b)] {
                    if (0..count).any(|i| word(params, base + i * 4) != gpu) {
                        return INVALID_ARGUMENT;
                    }
                }
                // Every valid pair names the same registered board. Nova
                // has no peer or loopback mappings, hence no P2P capability
                // bits and no optimal peer-copy engines in either direction.
                params[P2P_OUTPUT..].fill(0);
            }
            GET_ATTACHED_IDS | GET_PROBED_IDS => {
                // 0x214 also has an empty excluded list and per-GPU flags.
                // The A2000 is a discrete PCI board without SoC display.
                params.fill(0xff);
                put(params, 0, gpu);
                if self.cmd == GET_PROBED_IDS {
                    params[2 * ID_TABLE..].fill(0);
                }
            }
            GET_ACTIVE_DEVICE_IDS => {
                params.fill(0);
                put(params, 0, 1);
                put(params, 4, gpu);
                put(params, 8, INVALID_ID); // no MIG GPU instance
                put(params, 12, INVALID_ID); // no MIG compute instance
            }
            ATTACH_IDS | DETACH_IDS => {
                // R615 client_resource.c validates IDs here. On Linux the
                // actual attachment is held by the GPU file/driver, not
                // toggled by this control. failedId is not a list element.
                if word(params, 0) == ALL_IDS {
                    return OK;
                }
                for i in (0..ID_TABLE).step_by(4) {
                    match word(params, i) {
                        INVALID_ID if i != 0 => break,
                        id if id == gpu => (),
                        _ => return INVALID_ARGUMENT,
                    }
                }
            }
            GET_ID_INFO | GET_ID_INFO_V2 => {
                if word(params, 0) != gpu {
                    return INVALID_ARGUMENT;
                }
                // One desktop GA106 on VFIO, no ATS, SLI or boot console.
                // R615 gpumgrGetGpuIdInfo ignores the legacy szName pointer.
                let tail = if self.cmd == GET_ID_INFO { 24 } else { 16 };
                put(params, 4, u32::from(in_use));
                put(params, 8, 0); // device instance
                put(params, 12, 0); // subdevice instance
                                    // RmRunSLISupportCheck: GSP client, single GPU.
                put(params, tail, 0x40 | 0x01);
                put(params, tail + 4, gpu); // no multi-GPU board switch
                put(params, tail + 8, 0); // first GPU in probe order
                put(params, tail + 12, (-1i32) as u32); // no NUMA node
            }
            GET_DEVICE_IDS => put(params, 0, 1), // bit for device instance 0
            ASYNC_ATTACH_ID | WAIT_ATTACH_ID => {
                if word(params, 0) != gpu {
                    return INVALID_ARGUMENT;
                }
            }
            QUERY_DRAIN_STATE => {
                if word(params, 0) != gpu {
                    return INVALID_ARGUMENT;
                }
                put(params, 4, 0); // NV0000_CTRL_GPU_DRAIN_STATE_DISABLED
                put(params, 8, 0);
            }
            GET_PCI_INFO => {
                if word(params, 0) != gpu {
                    return INVALID_ARGUMENT;
                }
                put(params, 4, card.domain);
                params[8..10].copy_from_slice(&u16::from(card.bus).to_le_bytes());
                params[10..12].copy_from_slice(&u16::from(card.slot).to_le_bytes());
            }
            GSYNC_GET_ATTACHED_IDS => params.fill(0xff), // no frame lock board
            _ => return NOT_SUPPORTED,
        }
        OK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card() -> Card {
        Card {
            domain: 0x1234,
            bus: 0x15,
            slot: 2,
            function: 0,
            vendor_id: 0x10de,
            device_id: 0x2531,
            gpu_id: 0x1234_1502,
            interrupt_line: 32,
            reg_address: 0x8000_0000,
            reg_size: 0x1000000,
            fb_address: 0x2_0000_0000,
            fb_size: 0x10000000,
            minor_number: 0,
        }
    }

    fn request(cmd: u32, size: usize) -> Request {
        let mut data = [0; 32];
        put(&mut data, 0, 0xc1d0_0010);
        put(&mut data, 4, 0xc1d0_0010);
        put(&mut data, 8, cmd);
        put(&mut data, 16, 0x251c_e270);
        put(&mut data, 20, 0x7fff);
        put(&mut data, 24, size as u32);
        Request::parse(&data).unwrap()
    }

    #[test]
    fn subdevice_gid_uses_length_before_data() {
        let mut p = [0; 268];
        p[4] = 2;
        let r = request(0x2080014a, 268);
        assert_eq!(r.gpu_uuid(&mut p, &card(), &[5; 16]), OK);
        assert_eq!(word(&p, 8), 16);
        assert_eq!(&p[12..28], &[5; 16]);
        p[4] = 10;
        assert_eq!(r.gpu_uuid(&mut p, &card(), &[5; 16]), INVALID_FLAGS);
    }

    #[test]
    fn host_caps_on_coherent_q35() {
        let mut p = [0xff; 3];
        assert_eq!(request(0x801402, 3).device(&mut p), OK);
        assert_eq!(p, [0; 3]);
        assert_eq!(request(0x801402, 2).device(&mut p[..2]), INVALID_PARAM_STRUCT);
    }

    #[test]
    fn no_synchronized_boost_groups() {
        let mut p = [0xaa; 2244];
        assert_eq!(request(0xa04, 2244).run(&mut p, &card(), true), OK);
        assert_eq!(p[..4], [0; 4]);
        assert_eq!(p[4..], [0xaa; 2240]);
        assert_eq!(request(0xa04, 4).run(&mut p[..4], &card(), true), INVALID_PARAM_STRUCT);
    }

    #[test]
    fn system_features_match_single_gpu_guest() {
        let mut p = [0xff; 4];
        assert_eq!(request(0x1f0, 4).run(&mut p, &card(), true), OK);
        assert_eq!(p, [0; 4]);
        assert_eq!(request(0x1f0, 3).run(&mut p[..3], &card(), true), INVALID_PARAM_STRUCT);
    }

    #[test]
    fn physical_device_scalars_and_dma_caps() {
        let c = card();
        let mut p = [0xff; 4];
        assert_eq!(request(0x800280, 4).device(&mut p), OK);
        assert_eq!(word(&p, 0), 1);
        for (cmd, value) in [(0x20800142, c.gpu_id), (0x20800119, 0)] {
            let r = request(cmd, 4);
            assert_eq!(r.device(&mut p), NOT_SUPPORTED);
            assert_eq!(r.subdevice(&mut p, &c), OK);
            assert_eq!(word(&p, 0), value);
        }
        let r = request(0x80180d, 12);
        let mut caps = [0xff; 12];
        assert_eq!(r.subdevice(&mut caps, &c), NOT_SUPPORTED);
        for size in [0, 7, 9, u32::MAX] {
            put(&mut caps, 0, size);
            assert_eq!(r.device(&mut caps), INVALID_ARGUMENT);
            assert_eq!(caps[4..], [0xff; 8]);
        }
        put(&mut caps, 0, 8);
        assert_eq!(r.device(&mut caps), OK);
        assert_eq!(caps, [8, 0, 0, 0, 0x19, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn physical_gpu_distinguishes_passthrough_without_claiming_grid_or_vgpu() {
        for (passthrough, mode) in [(true, 1), (false, 0)] {
            let mut params = [0xcc; 8];
            assert_eq!(
                request(0x800289, 8).virtualization(&mut params, passthrough),
                OK
            );
            assert_eq!(params, [mode, 0, 0, 0, 0, 0xcc, 0xcc, 0xcc]);
        }
    }

    #[test]
    fn ga106_va_caps_use_selected_geometry_and_leave_unused_formats_intact() {
        for (handle, start, big, table, mask) in [
            (0, 1 << 20, 65536, 256, 0x2021_1000u64),
            (0xcafe, 1u64 << 48, 131072, 128, 0x2022_1000),
            (0x1234, 0, 65536, 256, 0x2021_1000),
        ] {
            let mut params = [0xcc; 192];
            put(&mut params, 164, handle);
            let status = request(0x801806, 192).va_caps(&mut params, |input| {
                assert_eq!(input, handle);
                Ok((start, big))
            });
            assert_eq!(status, OK);
            let expected = [49, 21, 1, big, 65536, 1, big, table, 2097152, 4096, 2097152];
            for (index, value) in expected.into_iter().enumerate() {
                assert_eq!(word(&params, index * 4), value);
            }
            assert_eq!(params[44..164], [0xcc; 120]);
            assert_eq!(word(&params, 164), handle);
            assert_eq!(params[168..176], start.to_le_bytes());
            assert_eq!(word(&params, 176), 0);
            assert_eq!(params[180..184], [0xcc; 4]);
            assert_eq!(params[184..192], mask.to_le_bytes());
        }
    }

    #[test]
    fn va_caps_fail_atomically_on_unknown_handles_or_invalid_geometry() {
        for (lookup, status) in [
            (Err(0x33), 0x33),
            (Err(OK), INVALID_DATA),
            (Ok((0, 0)), INVALID_DATA),
            (Ok((0, 4096)), INVALID_DATA),
            (Ok((1 << 49, 65536)), INVALID_DATA),
            (Ok((65536, 131072)), INVALID_DATA),
        ] {
            let mut params = [0x55; 192];
            assert_eq!(
                request(GET_VA_CAPS, 192).va_caps(&mut params, |_| lookup),
                status
            );
            assert_eq!(params, [0x55; 192]);
        }
        let mut params = [0x55; 192];
        assert_eq!(
            request(GET_CLASSLIST_V2, 192).va_caps(&mut params, |_| unreachable!()),
            NOT_SUPPORTED
        );
        assert_eq!(params, [0x55; 192]);
    }

    #[test]
    fn discovery_checks_both_sizes_before_calling_core() {
        for (cmd, size) in [
            (0x800280, 4),
            (0x800289, 8),
            (0x801806, 192),
            (0x80180d, 12),
            (0x20800119, 4),
            (0x20800142, 4),
            (0x20800102, 580),
            (0x800292, 804),
        ] {
            for (declared, copied) in [(size, size - 1), (size + 1, size), (size + 1, size + 1)] {
                let mut p = vec![0x54; copied];
                let r = request(cmd, declared);
                let status = match cmd {
                    0x800280 | 0x80180d => r.device(&mut p),
                    0x800289 => r.virtualization(&mut p, true),
                    0x801806 => r.va_caps(&mut p, |_| unreachable!()),
                    0x800292 => r.classlist(&mut p, |_| unreachable!()),
                    0x20800102 => r.gpu_info(&mut p, 86, |_| unreachable!()),
                    _ => r.subdevice(&mut p, &card()),
                };
                assert_eq!(status, INVALID_PARAM_STRUCT);
                assert!(p.iter().all(|&b| b == 0x54));
            }
        }
    }

    #[test]
    fn classlist_is_output_only_and_does_not_expose_unused_firmware_slots() {
        let r = request(0x800292, 804);
        let mut p = [0xaa; 804];
        assert_eq!(r.classlist(&mut p, |_| false), NOT_SUPPORTED);
        for count in [0, 1, 3, 201, u32::MAX] {
            assert_eq!(
                r.classlist(&mut p, |out| {
                    put(out, 0, count);
                    put(out, 4, 0xc797);
                    put(out, 8, 0xc56f);
                    put(out, 12, u32::MAX);
                    true
                }),
                INVALID_DATA
            );
            assert_eq!(p, [0xaa; 804]);
        }
        assert_eq!(
            r.classlist(&mut p, |out| {
                assert_eq!(out, &[0; 804]);
                out.fill(0xbb);
                put(out, 0, 3);
                put(out, 4, 0xc797);
                put(out, 8, 0xc56f);
                put(out, 12, 0); // NV01_ROOT
                true
            }),
            OK
        );
        assert_eq!(word(&p, 0), 3);
        assert_eq!(word(&p, 4), 0xc797);
        assert_eq!(word(&p, 8), 0xc56f);
        assert_eq!(word(&p, 12), 0);
        assert_eq!(p[16..], [0; 788]);
    }

    fn info(indices: &[u32]) -> [u8; 580] {
        let mut bytes = [0xab; 580];
        put(&mut bytes, 0, indices.len() as u32);
        for (i, &id) in indices.iter().enumerate() {
            put(&mut bytes, 4 + 8 * i, id);
        }
        bytes
    }

    #[test]
    fn host_info_does_not_touch_the_gpu_or_invent_unknown_properties() {
        let r = request(0x20800102, 580);
        let mut p = info(&[0x1f, 0x2c, 0x2f, 0x30, 0x34, 0x3d, 0x45]);
        assert_eq!(r.gpu_info(&mut p, 86, |_| unreachable!()), OK);
        for (i, value) in [1, 0x806, 1, 0, 1, 0, 0].into_iter().enumerate() {
            assert_eq!(word(&p, 8 + 8 * i), value);
        }
        for index in [1, 2, 0x1b, 0x2c, 0x47] {
            let mut p = info(&[0x29, index]);
            let input = p;
            assert_eq!(r.gpu_info(&mut p, 0, |_| unreachable!()), NOT_SUPPORTED);
            assert_eq!(p, input);
        }
    }

    #[test]
    fn physical_lookup_rebuilds_only_active_pairs_and_preserves_order() {
        let r = request(0x20800102, 580);
        let mut p = info(&[0x2c, 0x23, 0x1f, 0x24, 0x23]);
        let mut expected = p;
        for (i, value) in [0x806, 55, 1, 12, 55].into_iter().enumerate() {
            put(&mut expected, 8 + i * 8, value);
        }
        assert_eq!(
            r.gpu_info(&mut p, 86, |out| {
                let mut sanitized = [0; 580];
                put(&mut sanitized, 0, 3);
                for (i, index) in [0x23, 0x24, 0x23].into_iter().enumerate() {
                    put(&mut sanitized, 4 + i * 8, 0x80000000 | index);
                }
                assert_eq!(out, &sanitized);
                put(out, 8, 55);
                put(out, 12, 0x24);
                put(out, 16, 12);
                put(out, 24, 55);
                out[28..].fill(0xcc);
                true
            }),
            OK
        );
        assert_eq!(p, expected);
    }

    #[test]
    fn gpu_info_rejects_bad_routing_counts_and_unmatched_replies_atomically() {
        let r = request(0x20800102, 580);
        for (offset, value) in [(0, 0), (0, 73), (4, 0x48), (4, 0x80000029), (4, 0x01000023)] {
            let mut p = info(&[0x29]);
            put(&mut p, offset, value);
            assert_eq!(r.gpu_info(&mut p, 86, |_| unreachable!()), INVALID_ARGUMENT);
        }
        let mut p = info(&[0x1f, 0x23, 0x24]);
        let before = p;
        assert_eq!(r.gpu_info(&mut p, 86, |_| false), NOT_SUPPORTED);
        for (offset, value) in [(0, 1), (0, 73), (4, 0x24), (12, 0x01000024)] {
            assert_eq!(
                r.gpu_info(&mut p, 86, |out| {
                    put(out, offset, value);
                    true
                }),
                INVALID_DATA
            );
            assert_eq!(p, before);
        }
        let mut full = info(&[0x29; 72]);
        assert_eq!(
            r.gpu_info(&mut full, 86, |out| {
                assert_eq!(word(out, 0), 72);
                put(out, 576, 1);
                true
            }),
            OK
        );
        assert_eq!(word(&full, 576), 1);
    }

    #[test]
    fn build_version_only_writes_after_size_negotiation() {
        let req = request(0x101, 40);
        let mut p = [0; 40];
        assert_eq!(req.build_version(&mut p), Ok(None));
        let size = word(&p, 0);
        assert!(BUILD_STRINGS
            .iter()
            .all(|s| s.len() <= size as usize && s.ends_with(&[0])));
        for off in [8, 16, 24] {
            put(&mut p, off + 4, off as u32);
        }
        put(&mut p, 0, size - 1);
        assert_eq!(req.build_version(&mut p), Err(INVALID_PARAM_STRUCT));
        put(&mut p, 0, size);
        assert_eq!(
            req.build_version(&mut p),
            Ok(Some([8u64 << 32, 16u64 << 32, 24u64 << 32]))
        );
        assert_eq!(word(&p, 36), 39_079_891);
    }

    #[test]
    fn shmem_surface_reports_pages_and_layout() {
        let mut pairs = [0; 56];
        for (i, index) in [1, 2, 3, 5, 7, 8, 9].into_iter().enumerate() {
            put(&mut pairs, i * 8, index);
        }
        surface_info(&mut pairs, 9830400, true).unwrap();
        for (i, value) in [0, 9830400, 0, 0, 2400, 0x20820000, 1]
            .into_iter()
            .enumerate()
        {
            assert_eq!(word(&pairs, i * 8 + 4), value);
        }
        surface_info(&mut pairs, 1 << 32, false).unwrap();
        assert_eq!(word(&pairs, 20), 1);
        assert_eq!(word(&pairs, 44), 0x20800000);
        put(&mut pairs, 0, 4);
        assert!(surface_info(&mut pairs, 4096, true).is_err());
        assert!(surface_info(&mut pairs[..7], 4096, true).is_err());
    }

    #[test]
    fn import_uses_the_parent_and_checks_fd_and_type() {
        let req = request(0x3d06, 20);
        let mut p = [0; 20];
        for (i, w) in [7, 1, 0, 0x100, 0x1234].into_iter().enumerate() {
            put(&mut p, 4 * i, w);
        }
        assert_eq!(
            req.import(&p),
            Ok(Export {
                fd: 7,
                device: 0x100,
                object: 0x1234
            })
        );
        assert_eq!(req.import(&p[..19]), Err(INVALID_PARAM_STRUCT));
        for (off, bad) in [(0, u32::MAX), (4, 0), (4, 2), (12, 0)] {
            let mut invalid = p;
            put(&mut invalid, off, bad);
            assert_eq!(req.import(&invalid), Err(INVALID_PARAMETER));
        }
    }

    #[test]
    fn export_targets_an_existing_fd_and_preserves_input() {
        let req = request(0x3d05, 24);
        let mut p = [0; 24];
        for (i, w) in [1, 0xfade0001, 0xaaa, 0xcaf00000, 7, 0]
            .into_iter()
            .enumerate()
        {
            put(&mut p, 4 * i, w);
        }
        assert_eq!(
            req.export(&p),
            Ok(Export {
                fd: 7,
                device: 0xfade0001,
                object: 0xcaf00000
            })
        );
        for (off, bad) in [(0, 0), (0, 2), (16, u32::MAX), (16, 1 << 31), (20, 1)] {
            let mut invalid = p;
            put(&mut invalid, off, bad);
            assert_eq!(req.export(&invalid), Err(INVALID_PARAMETER));
        }
        put(&mut p, 4, 0);
        put(&mut p, 16, 0);
        assert_eq!(req.export(&p).unwrap().fd, 0);
        assert_eq!(req.run(&mut p, &card(), true), NOT_SUPPORTED);
    }

    #[test]
    fn uuid_is_the_firmware_id_in_both_wire_formats() {
        let req = request(0x275, 268);
        let gid = [0, 1, 2, 3, 0xa4, 0xb5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 255];
        let mut p = [0xa5; 268];
        let c = card();
        put(&mut p, 4, 0);
        assert_eq!(req.gpu_uuid(&mut p, &c, &gid), OBJECT_NOT_FOUND);
        put(&mut p, 0, c.gpu_id);
        assert_eq!(req.gpu_uuid(&mut p, &c, &[0; 16]), INVALID_DATA);
        put(&mut p, 4, 6);
        assert_eq!(req.gpu_uuid(&mut p, &c, &gid), INVALID_FLAGS);
        assert_eq!(&p[8..], &[0xa5; 260]);
        put(&mut p, 4, 2);
        assert_eq!(req.gpu_uuid(&mut p, &c, &gid), OK);
        assert_eq!(word(&p, 264), 16);
        assert_eq!(p[8..24], gid);
        assert_eq!(p[24..264], [0xa5; 240]);
        put(&mut p, 4, 0);
        assert_eq!(req.gpu_uuid(&mut p, &c, &gid), OK);
        assert_eq!(&p[8..49], b"GPU-00010203-a4b5-0607-0809-0a0b0c0d0eff\0");
        assert_eq!(word(&p, 264), 41);
        assert_eq!(p[49..264], [0xa5; 215]);
    }

    #[test]
    fn address_space_requires_the_backing_for_this_client_and_map_flags() {
        let req = request(0xd01, 12);
        let mut p = [0xa5; 12];
        put(&mut p, 0, 0xcaf00000);
        put(&mut p, 4, 0x20);
        for (lookup, status) in [(Err(0x33), 0x33), (Err(0x31), 0x31), (Ok(0), NOT_SUPPORTED)] {
            assert_eq!(req.address_space(&mut p, |_, _| lookup), status);
            assert_eq!(&p[8..], &[0xa5; 4]);
        }
        for space in [SYSMEM, VIDMEM, REGMEM] {
            assert_eq!(
                req.address_space(&mut p, |obj, flags| {
                    assert_eq!((obj, flags), (0xcaf00000, 0x20));
                    Ok(space)
                }),
                OK
            );
            assert_eq!(word(&p, 8), space);
        }
    }

    #[test]
    fn reject_bad_sizes_before_lookup_or_output() {
        for (cmd, size) in [(0x3d05, 24), (0x275, 268), (0xd01, 12)] {
            for (declared, copied) in [(size, size - 1), (size + 1, size), (size - 1, size - 1)] {
                let mut p = vec![0x55; copied];
                let req = request(cmd, declared);
                let status = match cmd {
                    0x3d05 => req.export(&p).unwrap_err(),
                    0x275 => req.gpu_uuid(&mut p, &card(), &[1; 16]),
                    _ => req.address_space(&mut p, |_, _| unreachable!()),
                };
                assert_eq!(status, INVALID_PARAM_STRUCT);
                assert!(p.iter().all(|&b| b == 0x55));
            }
        }
    }

    #[test]
    fn nvos54_envelope_and_parameter_bounds() {
        // First 0x2a in the R615 ICD trace, with a stale output status.
        let mut data = [
            0x10, 0, 0xd0, 0xc1, 0x10, 0, 0xd0, 0xc1, 0x14, 2, 0, 0, 0, 0, 0, 0, 0x70, 0xe2, 0x1c,
            0x25, 0xff, 0x7f, 0, 0, 0x80, 1, 0, 0, 1, 2, 3, 4,
        ];
        let req = Request::parse(&data).unwrap();
        assert_eq!(req.client, 0xc1d0_0010);
        assert_eq!(req.object, req.client);
        assert_eq!(req.cmd, 0x214);
        assert_eq!(req.ptr, 0x7fff_251c_e270);
        assert_eq!(req.size, 384);
        assert_eq!(Request::parse(&data[..31]), Err(INVALID_PARAM_STRUCT));
        for flag in [1, 2, 4, 0xffff_ffff] {
            put(&mut data, 12, flag);
            assert_eq!(Request::parse(&data), Err(INVALID_FLAGS));
        }
        put(&mut data, 12, 0);
        put(&mut data, 24, 16385);
        assert_eq!(Request::parse(&data), Err(INVALID_PARAM_STRUCT));
        put(&mut data, 24, 4);
        for byte in [0xff, 0] {
            data[16..24].fill(byte);
            assert_eq!(Request::parse(&data), Err(INVALID_POINTER));
        }
        put(&mut data, 4, 0xfade_0002);
        put(&mut data, 8, 0x2080_220b);
        put(&mut data, 24, 0);
        let req = Request::parse(&data).unwrap();
        assert_eq!(req.object, 0xfade_0002);
        assert_eq!(req.run(&mut [], &card(), false), NOT_SUPPORTED);
    }

    #[test]
    fn root_controls_require_the_exact_wire_size_before_any_write() {
        for (cmd, size) in [
            (0x13a, 1352),
            (0x214, 384),
            (0x201, 128),
            (0x205, 32),
            (0x288, 3076),
            (0x215, 132),
            (0x202, 40),
            (0x204, 4),
            (0x21b, 12),
            (0x301, 16),
            (0x216, 128),
        ] {
            for wrong in [size - 1, size + 1] {
                for (declared, copied) in [(wrong, size), (size, wrong), (wrong, wrong)] {
                    let mut data = vec![0x55; copied];
                    let req = request(cmd, declared);
                    assert_eq!(req.run(&mut data, &card(), false), INVALID_PARAM_STRUCT);
                    assert!(data.iter().all(|&b| b == 0x55));
                }
            }
        }
    }

    #[test]
    fn p2p_matrix_reports_no_peer_paths_for_the_registered_gpu() {
        let c = card();
        let req = request(0x13a, 1352);
        for (a, b) in [(1, 0), (1, 1), (8, 0), (8, 8)] {
            let mut data = [0xff; 1352];
            put(&mut data, 0, a);
            put(&mut data, 4, b);
            for (base, count) in [(8, a), (40, b)] {
                for i in 0..count as usize {
                    put(&mut data, base + i * 4, c.gpu_id);
                }
            }
            let input = data;
            assert_eq!(req.run(&mut data, &c, true), OK);
            assert_eq!(data[..72], input[..72]);
            assert!(data[72..].iter().all(|&b| b == 0));
        }
    }

    #[test]
    fn p2p_matrix_validates_both_groups_before_writing_any_output() {
        let c = card();
        let req = request(0x13a, 1352);
        let mut valid = [0xa5; 1352];
        put(&mut valid, 0, 8);
        put(&mut valid, 4, 8);
        for offset in (8..72).step_by(4) {
            put(&mut valid, offset, c.gpu_id);
        }
        for (offset, bad) in [
            (0, 0), (0, 9), (4, 9), (4, u32::MAX),
            (8, 0x100), (36, INVALID_ID), (40, ALL_IDS), (68, c.gpu_id ^ 1),
        ] {
            let mut data = valid;
            put(&mut data, offset, bad);
            let before = data;
            assert_eq!(req.run(&mut data, &c, true), INVALID_ARGUMENT);
            assert_eq!(data, before);
        }
    }

    #[test]
    fn one_registered_device_without_mig_or_gsync() {
        let c = card();
        for (cmd, size) in [(0x214, 384), (0x201, 128)] {
            let mut ids = vec![0xaa; size];
            assert_eq!(request(cmd, size).run(&mut ids, &c, false), OK);
            assert_eq!(&ids[..4], &c.gpu_id.to_le_bytes());
            assert!(ids[4..size.min(256)].iter().all(|&b| b == 0xff));
            if cmd == 0x214 {
                assert_eq!(ids[256..], [0; 128]);
            }
        }
        let mut active = [0xaa; 3076];
        assert_eq!(request(0x288, 3076).run(&mut active, &c, false), OK);
        assert_eq!(word(&active, 0), 1);
        assert_eq!(word(&active, 4), c.gpu_id);
        assert_eq!(active[8..16], [0xff; 8]);
        assert!(active[16..].iter().all(|&b| b == 0));
        let mut mask = [0xff; 4];
        assert_eq!(request(0x204, 4).run(&mut mask, &c, false), OK);
        assert_eq!(mask, 1u32.to_le_bytes());
        let mut gsync = [0; 16];
        assert_eq!(request(0x301, 16).run(&mut gsync, &c, false), OK);
        assert_eq!(gsync, [0xff; 16]);
    }

    #[test]
    fn v1_preserves_name_pointer_and_matches_v2_for_each_usage_state() {
        let c = card();
        for in_use in [false, true] {
            for (cmd, size, offset) in [(0x205, 32, 16), (0x202, 40, 24)] {
                let mut data = vec![0xaa; size];
                let req = request(cmd, size);
                assert_eq!(req.run(&mut data, &c, in_use), INVALID_ARGUMENT);
                assert!(data.iter().all(|&b| b == 0xaa));
                put(&mut data, 0, c.gpu_id);
                assert_eq!(req.run(&mut data, &c, in_use), OK);
                assert_eq!(word(&data, 0), c.gpu_id);
                assert_eq!(word(&data, 4), u32::from(in_use));
                assert_eq!(data[8..16], [0; 8]);
                if cmd == 0x202 {
                    assert_eq!(data[16..24], [0xaa; 8]);
                }
                assert_eq!(word(&data, offset), 0x41);
                assert_eq!(word(&data, offset + 4), c.gpu_id);
                assert_eq!(word(&data, offset + 8), 0);
                assert_eq!(word(&data, offset + 12), u32::MAX);
            }
        }
        let mut pci = [0; 12];
        let req = request(0x21b, 12);
        assert_eq!(req.run(&mut pci, &c, false), INVALID_ARGUMENT);
        put(&mut pci, 0, c.gpu_id);
        assert_eq!(req.run(&mut pci, &c, false), OK);
        assert_eq!(pci[4..], [0x34, 0x12, 0, 0, 0x15, 0, 2, 0]);
    }

    #[test]
    fn attachment_checks_all_ids_until_terminator_but_never_failed_id() {
        let c = card();
        for (cmd, size) in [(0x215, 132), (0x216, 128)] {
            let req = request(cmd, size);
            let mut ids = vec![0xff; size];
            assert_eq!(req.run(&mut ids, &c, false), INVALID_ARGUMENT);
            ids.fill(0x55);
            put(&mut ids, 0, 0xffff);
            assert_eq!(req.run(&mut ids, &c, false), OK);
            put(&mut ids, 0, c.gpu_id);
            assert_eq!(req.run(&mut ids, &c, false), INVALID_ARGUMENT);
            put(&mut ids, 4, u32::MAX);
            assert_eq!(req.run(&mut ids, &c, false), OK);
            for i in 0..32 {
                put(&mut ids, i * 4, c.gpu_id);
            }
            let input = ids.clone();
            assert_eq!(req.run(&mut ids, &c, false), OK);
            assert_eq!(ids, input);
        }
    }

    #[test]
    fn unix_ipc_export_info_and_batch_layouts_match_r615() {
        let mut info = [0u8; 80];
        put(&mut info, 0, 7);
        let req = request(GET_EXPORT_OBJECT_INFO, 80);
        assert_eq!(req.export_info_fd(&info), Ok(7));
        let meta = [0x5au8; EXPORT_META_BYTES];
        Request::write_export_info(&mut info, 0, u32::MAX, 4, &meta);
        assert_eq!(word(&info, 4), 0);
        assert_eq!(word(&info, 8), u32::MAX);
        assert_eq!(u16::from_le_bytes([info[12], info[13]]), 4);
        assert_eq!(&info[14..78], &meta);

        let mut create = [0u8; 76];
        put(&mut create, 0, 0x5c000001);
        create[4..6].copy_from_slice(&3u16.to_le_bytes());
        create[6..70].copy_from_slice(&meta);
        put(&mut create, 72, 11);
        let req_c = request(CREATE_EXPORT_OBJECT_FD, 76);
        assert_eq!(req_c.create_export_fd(&create), Ok((11, 0x5c000001, 3, meta)));
        create[4..6].copy_from_slice(&0u16.to_le_bytes());
        assert_eq!(req_c.create_export_fd(&create), Err(INVALID_PARAMETER));

        let mut exp = vec![0u8; 2128];
        put(&mut exp, 0, 12);
        put(&mut exp, 4, 0x5c000001);
        exp[8..10].copy_from_slice(&2u16.to_le_bytes());
        exp[10..74].copy_from_slice(&meta);
        put(&mut exp, 76, 0xdead0001);
        exp[2124..2126].copy_from_slice(&1u16.to_le_bytes());
        exp[2126..2128].copy_from_slice(&0u16.to_le_bytes());
        let req_e = request(EXPORT_OBJECTS_TO_FD, 2128);
        let (fd, dev, max_o, m, num, idx, hbytes) = req_e.export_objects(&exp).unwrap();
        assert_eq!((fd, dev, max_o, m, num, idx), (12, 0x5c000001, 2, meta, 1, 0));
        assert_eq!(word(hbytes, 0), 0xdead0001);

        let mut imp = vec![0u8; 652];
        put(&mut imp, 0, 13);
        put(&mut imp, 4, 0x5c000001);
        imp[648..650].copy_from_slice(&2u16.to_le_bytes());
        imp[650..652].copy_from_slice(&0u16.to_le_bytes());
        let req_i = request(IMPORT_OBJECTS_FROM_FD, 652);
        assert_eq!(req_i.import_objects(&imp), Ok((13, 0x5c000001, 2, 0)));
        imp[648..650].copy_from_slice(&129u16.to_le_bytes());
        assert_eq!(req_i.import_objects(&imp), Err(INVALID_PARAMETER));
    }
}
