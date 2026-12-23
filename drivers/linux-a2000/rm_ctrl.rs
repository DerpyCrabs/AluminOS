// SPDX-License-Identifier: GPL-2.0
//! R615.78.08 discovery after the USERMODE_A mapping. Wire definitions in
//! ctrl0000system.h, ctrl2080{unix,gpu,ce,perf,internal}.h, ctrl9096.h and
//! cl2080_notification.h, plus the video controls in
//! ctrl0080{nvdec,nvenc}.h. The DRM caller checks object ownership and class.
//! Only fixed-size pointer-free requests may cross the Nova Core boundary.
#![forbid(unsafe_code)]

const BUFFER_TOO_SMALL: u32 = 0x02;
const INVALID_ARGUMENT: u32 = 0x1f;
const INVALID_DATA: u32 = 0x25;
const INVALID_PARAM_STRUCT: u32 = 0x3a;
const INVALID_POINTER: u32 = 0x3d;
const NOT_SUPPORTED: u32 = 0x56;

const PERSISTENCE: u32 = 0x20803d07;
const PARTNERS: u32 = 0x20800147;
const ENGINES: u32 = 0x20800123;
const ENGINES_V2: u32 = 0x20800170;
const CE_CAPS: u32 = 0x20802a03;
const CE_PHYSICAL_CAPS: u32 = 0x20802a07;
pub(crate) const CE_ALL_CAPS: u32 = 0x20802a0a;
const CE_ALL_PHYSICAL_CAPS: u32 = 0x20802a0b;
const CE_PRESENT: usize = 64 * 2; // NV2080_CTRL_MAX_CES * CE_CAPS_TBL_SIZE
const CE_ALL_BYTES: usize = CE_PRESENT + 8;
const CE_SHIM: u32 = 0x20802a0c;
const CE_PCE_MASK: u32 = 0x20802a02;
const NVDEC_V2: u32 = 0x801c02;
const NVENC: u32 = 0x801b01;
const NVENC_V2: u32 = 0x801b02;
const ZBC: u32 = 0x9096;
const ZBC_SET_COLOR: u32 = 0x90960101;
const ZBC_SIZE: u32 = 0x90960106;
const ZBC_ENTRY: u32 = 0x90960107;
const SET_EXCEPTION_MASK: u32 = 0x83de0309;

const ENGINE_COUNT: usize = 0x54;
pub(crate) const ENGINE_BYTES: usize = 4 + 4 * ENGINE_COUNT;
const NVENC_BYTES: usize = 6;
const USER_END: u64 = (1 << 56) - 4096;

fn word(p: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(p[offset..offset + 4].try_into().unwrap())
}

fn put(p: &mut [u8], offset: usize, value: u32) {
    p[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

/// Host-provided fields of NV0000_CTRL_SYSTEM_GET_CPU_INFO_PARAMS. The
/// capabilities use the NVIDIA mask, not a Linux or CPUID feature word.
pub(crate) struct Cpu<'a> {
    pub(crate) kind: u32,
    pub(crate) capabilities: u32,
    pub(crate) clock_mhz: u32,
    pub(crate) l1_kb: u32,
    pub(crate) l2_kb: u32,
    pub(crate) line_size: u32,
    pub(crate) logical: u32,
    pub(crate) physical: u32,
    pub(crate) name: &'a [u8],
    pub(crate) family: u32,
    pub(crate) model: u32,
    pub(crate) stepping: u8,
    pub(crate) cores_on_die: u32,
    pub(crate) cc_enabled: bool,
}

pub(crate) fn cpu_info(p: &mut [u8], cpu: &Cpu<'_>) -> u32 {
    if p.len() != 108 {
        return INVALID_PARAM_STRUCT;
    }
    let name = cpu.name.split(|&v| v == 0).next().unwrap_or_default();
    if name.is_empty()
        || !name.is_ascii()
        || cpu.logical == 0
        || cpu.physical == 0
        || cpu.physical > cpu.logical
        || cpu.cores_on_die == 0
        || !cpu.line_size.is_power_of_two()
    {
        return INVALID_DATA;
    }
    p.fill(0);
    for (i, v) in [
        cpu.kind,
        cpu.capabilities,
        cpu.clock_mhz,
        cpu.l1_kb,
        cpu.l2_kb,
        cpu.line_size,
        cpu.logical,
        cpu.physical,
    ]
    .iter()
    .enumerate()
    {
        put(p, i * 4, *v);
    }
    let n = name.len().min(51);
    p[32..32 + n].copy_from_slice(&name[..n]);
    put(p, 84, cpu.family);
    put(p, 88, cpu.model);
    p[92] = cpu.stepping;
    put(p, 96, cpu.cores_on_die);
    p[100] = u8::from(cpu.cc_enabled);
    // selfHostedSocType is NA on this discrete PCI adapter.
    0
}

/// The render inventory is read once from GSP at probe. Only the default
/// route is valid on this unpartitioned GPU.
pub(crate) fn topology(cmd: u32, p: &mut [u8], gpc: u32, tpcs: &[u32; 32]) -> u32 {
    if p.len() != 24 {
        return INVALID_PARAM_STRUCT;
    }
    if p[..16] != [0; 16] {
        return NOT_SUPPORTED;
    }
    match cmd {
        0x2080122a => put(p, 16, gpc),
        0x2080122b => {
            let i = word(p, 16) as usize;
            if i >= 32 || gpc & (1 << i) == 0 {
                return INVALID_ARGUMENT;
            }
            put(p, 20, tpcs[i]);
        }
        _ => return NOT_SUPPORTED,
    }
    0
}

fn copy_instance(id: u32) -> Option<u32> {
    match id {
        9..=18 => Some(id - 9),
        52..=61 => Some(id - 52 + 10),
        _ => None,
    }
}

fn copy_engine(id: u32) -> bool {
    copy_instance(id).is_some()
}

// The caller resolves the guest handle to the exact GSP-owned child.
pub(crate) fn child_request(class: u32, cmd: u32, p: &[u8]) -> bool {
    if class == 0x83de {
        return cmd == SET_EXCEPTION_MASK
            && p.len() == 4
            && matches!(word(p, 0), 0..=0x3f | 0xffff);
    }
    if class == 0x2081 {
        return cmd == 0x20810108 && p.len() == 992 && p.iter().all(|&b| b == 0);
    }
    if class != ZBC {
        return false;
    }
    match (cmd, p.len()) {
        (ZBC_SET_COLOR, 40) => {
            word(p, 32) <= 0x40 && p[36..40] == [0; 4]
        }
        (ZBC_SIZE, 12) => p[..8] == [0; 8] && matches!(word(p, 8), 1..=3),
        (ZBC_ENTRY, 56) => {
            p[..44] == [0; 44]
                && p[48..52] == [0; 4]
                && matches!(word(p, 52), 1..=3)
                && word(p, 44) <= u8::MAX as u32
        }
        _ => false,
    }
}

pub(crate) fn child(
    class: u32,
    cmd: u32,
    p: &mut [u8],
    mut physical: impl FnMut(u32, &mut [u8]) -> bool,
) -> u32 {
    if class == 0x83de && cmd == SET_EXCEPTION_MASK {
        // Only the notification mask. No debug mode or SM access.
        if p.len() != 4 {
            return INVALID_PARAM_STRUCT;
        }
        if !child_request(class, cmd, p) {
            return INVALID_ARGUMENT;
        }
        let mut wire = word(p, 0).to_le_bytes();
        return if physical(cmd, &mut wire) {
            0
        } else {
            NOT_SUPPORTED
        };
    }
    if class == 0x2081 && cmd == 0x20810108 {
        // Output-only BINAPI query. Only the allocated firmware child
        // supplies a response, never forward bytes from userspace.
        if p.len() != 992 {
            return INVALID_PARAM_STRUCT;
        }
        p.fill(0);
        return if physical(cmd, p) { 0 } else { NOT_SUPPORTED };
    }
    if class == ZBC && cmd == ZBC_SET_COLOR {
        if p.len() != 40 {
            return INVALID_PARAM_STRUCT;
        }
        // GA10x ignores colorDS/format per ctrl9096.h; allow 0..=0x40.
        if word(p, 32) > 0x40 || p[36] != 0 {
            return INVALID_ARGUMENT;
        }
        let mut wire = [0u8; 40];
        wire[..36].copy_from_slice(&p[..36]);
        return if physical(ZBC_SET_COLOR, &mut wire) {
            0
        } else {
            NOT_SUPPORTED
        };
    }
    if class != ZBC || !matches!(cmd, ZBC_SIZE | ZBC_ENTRY) {
        return NOT_SUPPORTED;
    }
    let table = match (cmd, p.len()) {
        (ZBC_SIZE, 12) => word(p, 8),
        (ZBC_ENTRY, 56) if word(p, 44) > u8::MAX as u32 => return INVALID_ARGUMENT,
        (ZBC_ENTRY, 56) => word(p, 52),
        _ => return INVALID_PARAM_STRUCT,
    };
    let mut range = [0; 12];
    put(&mut range, 8, table);
    if !child_request(class, ZBC_SIZE, &range) {
        return INVALID_ARGUMENT;
    }
    if !physical(ZBC_SIZE, &mut range) {
        return NOT_SUPPORTED;
    }
    let first = word(&range, 0);
    let last = word(&range, 4);
    // Inclusive bounds. This bridge only accepts small GA106 tables.
    if word(&range, 8) != table || first > last || last > u8::MAX as u32 {
        return INVALID_DATA;
    }
    if cmd == ZBC_SIZE {
        p.copy_from_slice(&range);
        return 0;
    }
    let index = word(p, 44);
    let mut entry = [0; 56];
    put(&mut entry, 44, index);
    put(&mut entry, 52, table);
    if !(first..=last).contains(&index) || !child_request(class, ZBC_ENTRY, &entry) {
        return INVALID_ARGUMENT;
    }
    if !physical(ZBC_ENTRY, &mut entry) {
        return NOT_SUPPORTED;
    }
    if word(&entry, 44) != index || word(&entry, 52) != table || entry[48] > 1 {
        return INVALID_DATA;
    }
    // The value fields do not form a union. Only return the component
    // belonging to this table, and always clear padding and unused slots.
    p.fill(0);
    if entry[48] != 0 {
        match table {
            1 => p[..16].copy_from_slice(&entry[..16]), // GA10x colorDS is deprecated.
            2 => p[32..36].copy_from_slice(&entry[32..36]),
            _ => p[36..40].copy_from_slice(&entry[36..40]), // Validated stencil.
        }
        p[40..44].copy_from_slice(&entry[40..44]);
    }
    put(p, 44, index);
    p[48] = entry[48];
    put(p, 52, table);
    0
}

// kperfBoostSet_IMPL maps the public flags/duration pair to the physical
// subdevice's internal SET_2X. This is a stateful request. Keep it separate
// from identity and require a physical subdevice dedicated to this client.
const BOOST_SET_2X: u32 = 0x20800a9a;

pub(crate) fn boost_request(cmd: u32, p: &[u8]) -> bool {
    if cmd != BOOST_SET_2X || p.len() != 8 {
        return false;
    }
    let flags = word(p, 0);
    let duration = word(p, 4);
    (flags == 2 && matches!(duration, 1..=2))
        || (flags == 0x12 && (duration == u32::MAX || matches!(duration, 1..=3600)))
        || (flags == 0x10 && duration == 0)
}

pub(crate) fn cuda_boost_mode(p: &[u8]) -> Option<bool> {
    if p.len() != 8 {
        return None;
    }
    match (word(p, 0), word(p, 4)) {
        (0x12, d) if d == u32::MAX || (1..=3600).contains(&d) => Some(true),
        (0x10, 0) => Some(false),
        _ => None,
    }
}

pub(crate) fn boost(p: &[u8], apply_to_owner: impl FnOnce(u32, &[u8]) -> bool) -> u32 {
    if p.len() != 8 {
        return INVALID_PARAM_STRUCT;
    }
    let flags = word(p, 0);
    let duration = word(p, 4);
    if flags & 3 == 3 || (duration > 3600 && duration != u32::MAX) {
        return INVALID_ARGUMENT;
    }
    if !(flags == 2 && matches!(duration, 1..=2)) {
        return NOT_SUPPORTED;
    }
    // NvBool flags (one byte), three bytes of padding and NvU32 duration.
    let mut wire = [0; 8];
    wire[0] = 2;
    put(&mut wire, 4, duration);
    if apply_to_owner(BOOST_SET_2X, &wire) {
        0
    } else {
        NOT_SUPPORTED
    }
}

fn wire_size(cmd: u32) -> Option<usize> {
    match cmd {
        ENGINES_V2 => Some(ENGINE_BYTES),
        PARTNERS => Some(144),
        CE_PHYSICAL_CAPS | CE_PCE_MASK => Some(8),
        NVDEC_V2 | NVENC_V2 | CE_SHIM => Some(12),
        _ => None,
    }
}

/// Check this again inside display::identity before copying into the RPC.
/// No nested pointers, handles, ignored padding, or user output fields.
pub(crate) fn physical_request(cmd: u32, p: &[u8]) -> bool {
    if wire_size(cmd) != Some(p.len()) {
        return false;
    }
    let empty = |start| p[start..].iter().all(|&b| b == 0);
    match cmd {
        // GA106 exposes one decoder. The encoder instance is ignored by RM.
        ENGINES_V2 | NVDEC_V2 | NVENC_V2 => empty(0),
        PARTNERS => {
            let engine = word(p, 0);
            // GR0, COPY, NVDEC0, NVENC0, NVJPEG0 and OFA0. The FIFO
            // partnership class is a class ID, never a channel handle.
            (matches!(engine, 1 | 19 | 27 | 43 | 51) || copy_engine(engine))
                && matches!(word(p, 4), 0xc36f | 0xc46f | 0xc56f | 0xa06c)
                && word(p, 8) <= 1
                && empty(12)
        }
        CE_PHYSICAL_CAPS | CE_PCE_MASK | CE_SHIM => copy_engine(word(p, 0)) && empty(4),
        _ => false,
    }
}

/// GPU_GET_ENGINES_V2 and GPU_GET_ENGINE_PARTNERLIST return inline arrays.
/// Partner lists may be empty, but never include the requested engine.
fn list_end(p: &[u8], count_pos: usize, excluded: u32) -> Option<usize> {
    let count = word(p, count_pos) as usize;
    let start = count_pos + 4;
    if count > (p.len() - start) / 4 || (count_pos == 0 && count == 0) {
        return None;
    }
    let mut seen = 0u128;
    for index in 0..count {
        let engine = word(p, start + index * 4);
        if engine == 0
            || engine >= ENGINE_COUNT as u32
            || engine == excluded
            || seen & (1u128 << engine) != 0
        {
            return None;
        }
        seen |= 1u128 << engine;
    }
    Some(start + count * 4)
}

/// R615 kernel_ce_shared.c, subdeviceCtrlCmdCeGetAllCaps_IMPL. GSP
/// provides the physical capability bytes. The engine list includes
/// LCEs with no assigned PCEs (bStubbed in kceUpdateClassDB_KERNEL).
/// Check the actual mapping without modifying the firmware class DB.
/// A shared GRCE is selected by its parent GR runqueue, not by opening
/// a standalone DMA channel. The other LCEs need a working channel path.
pub(crate) fn ce_all_caps(
    out: &mut [u8],
    channel_supported: impl Fn(u32) -> bool,
    mut physical: impl FnMut(u32, &mut [u8]) -> bool,
) -> Result<(), u32> {
    if out.len() != CE_ALL_BYTES {
        return Err(INVALID_PARAM_STRUCT);
    }
    let mut caps = [0; CE_ALL_BYTES];
    let mut engines = [0; ENGINE_BYTES];
    if !physical(CE_ALL_PHYSICAL_CAPS, &mut caps) || !physical(ENGINES_V2, &mut engines) {
        return Err(NOT_SUPPORTED);
    }
    let end = list_end(&engines, 0, 0).ok_or(INVALID_DATA)?;
    let mut present = u64::from_le_bytes(caps[CE_PRESENT..].try_into().unwrap());
    for engine in engines[4..end].chunks_exact(4) {
        if let Some(instance) = copy_instance(word(engine, 0)) {
            present |= 1u64 << instance;
        }
    }
    let mut usable = 0u64;
    for engine in 1..ENGINE_COUNT as u32 {
        let Some(instance) = copy_instance(engine) else {
            continue;
        };
        let bit = 1u64 << instance;
        if present & bit == 0 {
            continue;
        }
        if caps[2 * instance as usize] & 1 != 0 {
            // NV2080_CTRL_CE_CAPS_CE_GRCE
            usable |= bit;
            continue;
        }
        let mut pce = [0; 8];
        put(&mut pce, 0, engine);
        if !physical(CE_PCE_MASK, &mut pce) {
            return Err(NOT_SUPPORTED);
        }
        if word(&pce, 0) != engine {
            return Err(INVALID_DATA);
        }
        if word(&pce, 4) != 0 && channel_supported(engine) {
            usable |= bit;
        }
    }
    caps[CE_PRESENT..].copy_from_slice(&usable.to_le_bytes());
    out.copy_from_slice(&caps);
    Ok(())
}

/// Query into private storage and commit only validated output. The callback
/// must return true only for a complete successful response to this command.
fn query(cmd: u32, p: &mut [u8], physical: impl FnOnce(u32, &mut [u8]) -> bool) -> Result<(), u32> {
    let size = wire_size(cmd).ok_or(NOT_SUPPORTED)?;
    if p.len() != size {
        return Err(INVALID_PARAM_STRUCT);
    }
    let mut scratch = [0; ENGINE_BYTES];
    let wire = &mut scratch[..size];
    match cmd {
        PARTNERS => wire[..12].copy_from_slice(&p[..12]),
        CE_PHYSICAL_CAPS | CE_PCE_MASK | CE_SHIM => wire[..4].copy_from_slice(&p[..4]),
        NVDEC_V2 => wire[8..].copy_from_slice(&p[8..]),
        _ => {}
    }
    if !physical_request(cmd, wire) {
        return Err(INVALID_ARGUMENT);
    }
    if !physical(cmd, wire) {
        return Err(NOT_SUPPORTED);
    }
    let end = match cmd {
        ENGINES_V2 => list_end(wire, 0, 0),
        PARTNERS if wire[..12] == p[..12] => list_end(wire, 12, word(p, 0)),
        CE_PHYSICAL_CAPS if wire[..4] == p[..4] => Some(6),
        CE_SHIM if wire[..4] == p[..4] => Some(12),
        CE_PCE_MASK if wire[..4] == p[..4] => Some(8),
        NVDEC_V2 if wire[8..] == p[8..] => Some(12),
        NVENC_V2 if word(wire, 8) == 0 => Some(NVENC_BYTES),
        _ => None,
    }
    .ok_or(INVALID_DATA)?;
    p[..end].copy_from_slice(&wire[..end]);
    p[end..].fill(0);
    Ok(())
}

pub(crate) fn inline(cmd: u32, p: &mut [u8], physical: impl FnOnce(u32, &mut [u8]) -> bool) -> u32 {
    match cmd {
        PERSISTENCE => {
            if p.len() != 1 {
                return INVALID_PARAM_STRUCT;
            }
            // Nova has no VRAM save/restore across system suspend.
            p[0] = 0;
            0
        }
        // kceGetDeviceCaps_IMPL queries the physical LCE on the internal
        // subdevice. GA106 PF has neither MIG remapping nor NVLink hints.
        CE_CAPS => query(CE_PHYSICAL_CAPS, p, physical).err().unwrap_or(0),
        ENGINES_V2 | PARTNERS | CE_PCE_MASK | CE_SHIM | NVDEC_V2 => {
            query(cmd, p, physical).err().unwrap_or(0)
        }
        _ => NOT_SUPPORTED,
    }
}

pub(crate) struct Nested {
    pub(crate) ptr: u64,
    data: [u8; ENGINE_COUNT * 4],
    len: usize,
}

impl Nested {
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.data[..self.len]
    }
}

/// V1 controls with an embedded user pointer. Copy bytes() outside the RM
/// registry lock. A null GET_ENGINES pointer requests only the count.
pub(crate) fn nested(
    cmd: u32,
    p: &mut [u8],
    physical: impl FnOnce(u32, &mut [u8]) -> bool,
) -> Result<Nested, u32> {
    if !matches!(cmd, ENGINES | NVENC) {
        return Err(NOT_SUPPORTED);
    }
    if p.len() != 16 {
        return Err(INVALID_PARAM_STRUCT);
    }
    let ptr = u64::from_le_bytes(p[8..].try_into().unwrap());
    let capacity = word(p, 0) as usize;
    if cmd == NVENC && capacity != NVENC_BYTES {
        return Err(INVALID_ARGUMENT);
    }
    if (cmd == NVENC && (ptr == 0 || ptr > USER_END - NVENC_BYTES as u64)) || ptr >= USER_END {
        return Err(INVALID_POINTER);
    }
    let mut result = Nested {
        ptr,
        data: [0; ENGINE_COUNT * 4],
        len: 0,
    };
    if cmd == NVENC {
        let mut wire = [0; 12];
        query(NVENC_V2, &mut wire, physical)?;
        result.len = NVENC_BYTES;
        result.data[..NVENC_BYTES].copy_from_slice(&wire[..NVENC_BYTES]);
    } else {
        let mut wire = [0; ENGINE_BYTES];
        query(ENGINES_V2, &mut wire, physical)?;
        let count = word(&wire, 0) as usize;
        if ptr != 0 {
            if capacity < count {
                return Err(BUFFER_TOO_SMALL);
            }
            result.len = count * 4;
            if ptr > USER_END - result.len as u64 {
                return Err(INVALID_POINTER);
            }
            result.data[..result.len].copy_from_slice(&wire[4..4 + result.len]);
        }
        put(p, 0, count as u32);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topology_uses_only_present_gpcs_and_no_user_route() {
        let mut p = [0; 24];
        let mut masks = [0; 32];
        masks[3] = 5;
        assert_eq!(topology(0x2080122a, &mut p, 8, &masks), 0);
        assert_eq!(word(&p, 16), 8);
        for id in [0, 2, 32, u32::MAX] {
            put(&mut p, 16, id);
            assert_eq!(topology(0x2080122b, &mut p, 8, &masks), INVALID_ARGUMENT);
        }
        put(&mut p, 16, 3);
        assert_eq!(topology(0x2080122b, &mut p, 8, &masks), 0);
        assert_eq!(word(&p, 20), 5);
        p[0] = 1;
        assert_eq!(topology(0x2080122b, &mut p, 8, &masks), NOT_SUPPORTED);
    }

    #[test]
    fn exception_session_routes_only_the_notification_mask() {
        for mask in [0u32, 1, 0x20, 0x3f, 0xffff] {
            let mut p = mask.to_le_bytes();
            let mut calls = 0;
            assert_eq!(
                child(0x83de, SET_EXCEPTION_MASK, &mut p, |cmd, q| {
                    calls += 1;
                    assert!(child_request(0x83de, cmd, q));
                    assert_eq!(word(q, 0), mask);
                    q.fill(0xff);
                    true
                }),
                0
            );
            assert_eq!(calls, 1);
            assert_eq!(word(&p, 0), mask);
            assert_eq!(
                child(0x83de, SET_EXCEPTION_MASK, &mut p, |_, _| false),
                NOT_SUPPORTED
            );
        }
        for (class, cmd, mask, n, status) in [
            (0x83de, SET_EXCEPTION_MASK, 0x40u32, 4, INVALID_ARGUMENT),
            (0x83de, SET_EXCEPTION_MASK, u32::MAX, 4, INVALID_ARGUMENT),
            (0x83de, SET_EXCEPTION_MASK, 0, 3, INVALID_PARAM_STRUCT),
            (0x83de, 0x83de0301, 0, 4, NOT_SUPPORTED),
            (0xc7c0, SET_EXCEPTION_MASK, 0, 4, NOT_SUPPORTED),
        ] {
            let p = &mut mask.to_le_bytes()[..n];
            assert!(!child_request(class, cmd, p));
            assert_eq!(child(class, cmd, p, |_, _| panic!()), status);
        }
    }

    #[test]
    fn binapi_requires_the_exact_physical_child_and_clean_request() {
        let mut p = [9; 992];
        assert!(!child_request(0x2081, 0x20810108, &p));
        assert_eq!(
            child(0x2081, 0x20810108, &mut p, |cmd, q| {
                assert!(child_request(0x2081, cmd, q));
                assert!(!child_request(ZBC, cmd, q));
                q[4] = 7;
                true
            }),
            0
        );
        assert_eq!(p[4], 7);
        assert_eq!(
            child(0x2081, 0x20810108, &mut p, |_, _| false),
            NOT_SUPPORTED
        );
    }

    #[test]
    fn zbc_gets_use_the_selected_child_and_the_actual_table_range() {
        for table in 1..=3 {
            let mut range = [0xaa; 12];
            put(&mut range, 8, table);
            let bounds = |cmd, q: &mut [u8]| {
                assert_eq!(cmd, ZBC_SIZE);
                assert!(child_request(ZBC, cmd, q));
                assert_eq!(word(q, 8), table);
                put(q, 0, 1);
                put(q, 4, 15);
                true
            };
            assert_eq!(child(ZBC, ZBC_SIZE, &mut range, bounds), 0);
            assert_eq!((word(&range, 0), word(&range, 4)), (1, 15));
            for index in [0, 1, 15, 16] {
                let mut p = [0xaa; 56];
                put(&mut p, 44, index);
                put(&mut p, 52, table);
                let before = p;
                let mut calls = 0;
                let result = child(ZBC, ZBC_ENTRY, &mut p, |cmd, q| {
                    calls += 1;
                    if calls == 1 {
                        return bounds(cmd, q);
                    }
                    assert_eq!(cmd, ZBC_ENTRY);
                    assert!(child_request(ZBC, cmd, q));
                    assert_eq!((word(q, 44), word(q, 52)), (index, table));
                    q[..44].fill(7);
                    q[48..52].fill(0xff);
                    q[48] = 1;
                    true
                });
                if matches!(index, 0 | 16) {
                    assert_eq!((calls, result, p), (1, INVALID_ARGUMENT, before));
                    continue;
                }
                assert_eq!((calls, result), (2, 0));
                let mut expected = [0; 56];
                match table {
                    1 => expected[..16].fill(7),
                    2 => expected[32..36].fill(7),
                    _ => expected[36..40].fill(7),
                }
                expected[40..44].fill(7);
                put(&mut expected, 44, index);
                expected[48] = 1;
                put(&mut expected, 52, table);
                assert_eq!(p, expected);
            }
        }
    }

    #[test]
    fn zbc_rejects_wrong_child_mutations_and_malformed_replies() {
        let mut r = [0; 12];
        put(&mut r, 8, 1);
        for (class, cmd) in [(0x2081, ZBC_SIZE), (ZBC, 0x90960102), (0x2081, 0x20810107)] {
            assert!(!child_request(class, cmd, &r));
            assert_eq!(
                child(class, cmd, &mut r, |_, _| unreachable!()),
                NOT_SUPPORTED
            );
        }
        for (offset, value) in [(0, 2), (4, 256), (8, 3)] {
            let before = r;
            assert_eq!(
                child(ZBC, ZBC_SIZE, &mut r, |_, q| {
                    put(q, offset, value);
                    true
                }),
                INVALID_DATA
            );
            assert_eq!(r, before);
        }
        let mut p = [0; 56];
        put(&mut p, 52, 1);
        let before = p;
        assert_eq!(
            child(ZBC, ZBC_ENTRY, &mut p, |cmd, q| {
                if cmd == ZBC_ENTRY {
                    q[48] = 2;
                }
                true
            }),
            INVALID_DATA
        );
        assert_eq!(p, before);
        for (offset, value) in [(0, 1), (44, 256), (48, 1), (52, 0), (52, 4)] {
            let mut bad = p;
            put(&mut bad, offset, value);
            assert!(!child_request(ZBC, ZBC_ENTRY, &bad));
        }
    }

    #[test]
    fn zbc_set_color_clear_validates_format_and_skip_flag() {
        let mut p = [0u8; 40];
        put(&mut p, 0, 0x3f80_0000);
        put(&mut p, 32, 0x04); // RF32_GF32_BF32_AF32
        p[37] = 0xaa; // user padding must be cleared on wire
        let mut calls = 0;
        assert_eq!(
            child(ZBC, ZBC_SET_COLOR, &mut p, |cmd, q| {
                calls += 1;
                assert_eq!(cmd, ZBC_SET_COLOR);
                assert!(child_request(ZBC, cmd, q));
                assert_eq!(word(q, 0), 0x3f80_0000);
                assert_eq!(word(q, 32), 0x04);
                assert_eq!(&q[36..40], &[0; 4]);
                true
            }),
            0
        );
        assert_eq!(calls, 1);
        assert_eq!(child(ZBC, ZBC_SET_COLOR, &mut p, |_, _| false), NOT_SUPPORTED);
        for (fmt, skip, expected) in [
            (0x41, 0, INVALID_ARGUMENT),
            (0x04, 1, INVALID_ARGUMENT),
        ] {
            let mut bad = [0u8; 40];
            put(&mut bad, 32, fmt);
            bad[36] = skip;
            assert!(!child_request(ZBC, ZBC_SET_COLOR, &bad));
            assert_eq!(child(ZBC, ZBC_SET_COLOR, &mut bad, |_, _| panic!()), expected);
        }
        let mut short = [0u8; 36];
        assert_eq!(
            child(ZBC, ZBC_SET_COLOR, &mut short, |_, _| panic!()),
            INVALID_PARAM_STRUCT
        );
    }

    #[test]
    fn boost_is_bounded_and_needs_success_from_its_owner() {
        let mut p = [0; 8];
        put(&mut p, 0, 2);
        put(&mut p, 4, 2);
        assert_eq!(
            boost(&p, |cmd, q| {
                assert_eq!(cmd, 0x20800a9a);
                assert_eq!(q, [2, 0, 0, 0, 2, 0, 0, 0]);
                assert!(boost_request(cmd, q));
                assert!(!physical_request(cmd, q));
                true
            }),
            0
        );
        assert_eq!(boost(&p, |_, _| false), NOT_SUPPORTED);
        for (flags, duration) in [
            (2, 0),
            (2, 3),
            (2, u32::MAX),
            (2, 3601),
            (3, 1),
            (0, 0),
            (0x102, 2),
        ] {
            put(&mut p, 0, flags);
            put(&mut p, 4, duration);
            assert!(!boost_request(BOOST_SET_2X, &p));
            assert_eq!(cuda_boost_mode(&p), None);
            assert_ne!(boost(&p, |_, _| unreachable!()), 0);
        }
        put(&mut p, 0, 0x12);
        put(&mut p, 4, u32::MAX);
        assert!(boost_request(BOOST_SET_2X, &p));
        assert_eq!(cuda_boost_mode(&p), Some(true));
        put(&mut p, 0, 0x10);
        put(&mut p, 4, 0);
        assert!(boost_request(BOOST_SET_2X, &p));
        assert_eq!(cuda_boost_mode(&p), Some(false));
    }

    fn engines(cmd: u32, p: &mut [u8]) -> bool {
        assert_eq!(cmd, ENGINES_V2);
        assert!(physical_request(cmd, p));
        put(p, 0, 3);
        put(p, 4, 1);
        put(p, 8, 9);
        put(p, 12, 11);
        p[16..].fill(0xff);
        true
    }

    fn descriptor(capacity: u32, ptr: u64) -> [u8; 16] {
        let mut p = [0xaa; 16];
        put(&mut p, 0, capacity);
        p[8..].copy_from_slice(&ptr.to_le_bytes());
        p
    }

    #[test]
    fn cpu_wire_layout_and_persistence() {
        let mut p = [0xff; 108];
        let mut cpu = Cpu {
            kind: 0,
            capabilities: 0x810,
            clock_mhz: 3186,
            l1_kb: 32,
            l2_kb: 2048,
            line_size: 64,
            logical: 8,
            physical: 4,
            name: b"Guest CPU\0tail",
            family: 6,
            model: 197,
            stepping: 2,
            cores_on_die: 4,
            cc_enabled: false,
        };
        assert_eq!(cpu_info(&mut p, &cpu), 0);
        assert_eq!(word(&p, 4), 0x810);
        assert_eq!(word(&p, 24), 8);
        assert_eq!(word(&p, 28), 4);
        assert_eq!(&p[32..41], b"Guest CPU");
        assert!(p[41..84].iter().all(|&b| b == 0));
        assert_eq!(word(&p, 84), 6);
        assert_eq!(word(&p, 88), 197);
        assert_eq!(word(&p, 92), 2);
        assert_eq!(word(&p, 96), 4);
        assert_eq!(&p[100..], &[0; 8]);
        cpu.physical = 9;
        let before = p;
        assert_eq!(cpu_info(&mut p, &cpu), INVALID_DATA);
        assert_eq!(before, p);
        assert_eq!(cpu_info(&mut p[..107], &cpu), INVALID_PARAM_STRUCT);
        let mut flag = [1];
        assert_eq!(inline(PERSISTENCE, &mut flag, |_, _| unreachable!()), 0);
        assert_eq!(flag, [0]);
    }

    #[test]
    fn legacy_engine_query_bounds_and_count_only() {
        let mut p = descriptor(0, 0);
        let count = nested(ENGINES, &mut p, engines).unwrap();
        assert_eq!((word(&p, 0), count.ptr, count.bytes().len()), (3, 0, 0));
        let mut p = descriptor(40, 0x2300);
        let r = nested(ENGINES, &mut p, engines).unwrap();
        assert_eq!((word(&p, 0), r.ptr, r.bytes().len()), (3, 0x2300, 12));
        assert_eq!(word(r.bytes(), 8), 11);
        for (capacity, ptr, error) in [
            (2, 0x1000, BUFFER_TOO_SMALL),
            (3, USER_END - 11, INVALID_POINTER),
            (3, u64::MAX, INVALID_POINTER),
        ] {
            let mut p = descriptor(capacity, ptr);
            let before = p;
            assert_eq!(nested(ENGINES, &mut p, engines).err(), Some(error));
            assert_eq!(p, before);
        }
    }

    #[test]
    fn engines_validate_every_reply_and_zero_unused_slots() {
        let mut p = [0xab; ENGINE_BYTES];
        assert_eq!(inline(ENGINES_V2, &mut p, engines), 0);
        assert_eq!(word(&p, 0), 3);
        assert_eq!(&p[16..], &[0; ENGINE_BYTES - 16]);
        for (offset, bad) in [(0, 0), (0, 85), (8, 1), (12, 0), (12, 84)] {
            let before = p;
            assert_eq!(
                inline(ENGINES_V2, &mut p, |cmd, q| {
                    engines(cmd, q);
                    put(q, offset, bad);
                    true
                }),
                INVALID_DATA
            );
            assert_eq!(p, before);
        }
    }

    #[test]
    fn ofa0_can_query_channel_partners_but_has_no_copy_engine_controls() {
        let mut p = [0; 144];
        put(&mut p, 0, 51);
        put(&mut p, 4, 0xc56f);
        assert!(physical_request(PARTNERS, &p));
        assert!(!physical_request(CE_PCE_MASK, &[51, 0, 0, 0, 0, 0, 0, 0]));
        put(&mut p, 0, 62);
        assert!(!physical_request(PARTNERS, &p));
    }

    #[test]
    fn partner_class_runqueue_and_engine_are_the_only_inputs() {
        let mut p = [0xaa; 144];
        put(&mut p, 0, 1);
        put(&mut p, 4, 0xc56f);
        put(&mut p, 8, 0);
        assert_eq!(
            inline(PARTNERS, &mut p, |cmd, q| {
                assert!(physical_request(cmd, q));
                assert_eq!(word(q, 4), 0xc56f);
                put(q, 12, 1);
                put(q, 16, 9);
                true
            }),
            0
        );
        assert_eq!(word(&p, 16), 9);
        assert_eq!(&p[20..], &[0; 124]);
        for (offset, bad) in [(0, 0), (4, 0xbeef0100), (8, 2)] {
            let mut q = p;
            put(&mut q, offset, bad);
            assert_eq!(
                inline(PARTNERS, &mut q, |_, _| unreachable!()),
                INVALID_ARGUMENT
            );
        }
        for (offset, bad) in [(4, 0xdead), (12, 33), (16, 1)] {
            let before = p;
            assert_eq!(
                inline(PARTNERS, &mut p, |_, q| {
                    put(q, 12, 1);
                    put(q, 16, 9);
                    put(q, offset, bad);
                    true
                }),
                INVALID_DATA
            );
            assert_eq!(p, before);
        }
    }

    #[test]
    fn ce_all_caps_combines_physical_caps_with_noncontiguous_engine_ids() {
        let mut out = [0xff; 136];
        let mut calls = Vec::new();
        ce_all_caps(
            &mut out,
            |_| true,
            |cmd, data| {
                assert!(data[if cmd == CE_PCE_MASK { 4 } else { 0 }..]
                    .iter()
                    .all(|&b| b == 0));
                calls.push(cmd);
                match cmd {
                    0x20802a0b => {
                        assert_eq!(data.len(), 136);
                        data[4..8].copy_from_slice(&[0x35, 0x40, 0xa2, 0x10]);
                        data[128] = 2;
                    }
                    0x20800170 => {
                        assert_eq!(data.len(), ENGINE_BYTES);
                        for (i, id) in [7, 1, 11, 12, 19, 51, 52, 61, 9].into_iter().enumerate() {
                            put(data, i * 4, id);
                        }
                    }
                    CE_PCE_MASK => {
                        assert!(matches!(word(data, 0), 10 | 12 | 52 | 61));
                        put(data, 4, 1);
                    }
                    _ => panic!(),
                }
                true
            },
        )
        .unwrap();
        assert_eq!(
            calls,
            [
                0x20802a0b,
                0x20800170,
                CE_PCE_MASK,
                CE_PCE_MASK,
                CE_PCE_MASK,
                CE_PCE_MASK
            ]
        );
        let mut expected = [0; 136];
        expected[4..8].copy_from_slice(&[0x35, 0x40, 0xa2, 0x10]);
        // COPY1 from firmware, COPY2/3/10/19 from the counted list.
        put(&mut expected, 128, 0x8040e);
        assert_eq!(out, expected);
    }

    #[test]
    fn ce_caps_exclude_stubbed_and_unroutable_engines_without_losing_grce() {
        let mut out = [0xff; 136];
        for fail in [false, true] {
            out.fill(0xff);
            let result = ce_all_caps(
                &mut out,
                |id| id != 14,
                |cmd, data| {
                    match cmd {
                        CE_ALL_PHYSICAL_CAPS => {
                            data[0] = 1;
                            data[2] = 1;
                            data[128] = 0x3f;
                        }
                        ENGINES_V2 => {
                            for (i, id) in [6, 9, 10, 11, 12, 13, 14].into_iter().enumerate() {
                                put(data, 4 * i, id);
                            }
                        }
                        CE_PCE_MASK => {
                            assert!(physical_request(cmd, data));
                            match word(data, 0) {
                                11 | 12 | 14 => put(data, 4, 1),
                                13 if fail => put(data, 0, 12),
                                13 => (),
                                _ => panic!("GRCE does not need a dedicated PCE"),
                            }
                        }
                        _ => panic!(),
                    }
                    true
                },
            );
            if fail {
                assert_eq!(result, Err(INVALID_DATA));
                assert_eq!(out, [0xff; 136]);
            } else {
                assert_eq!(result, Ok(()));
                assert_eq!(&out[128..], &0xfu64.to_le_bytes());
            }
        }
    }

    #[test]
    fn ce_all_caps_rejects_bad_lists_and_never_commits_partial_replies() {
        let mut out = [0xaa; 136];
        assert_eq!(
            ce_all_caps(&mut out[..135], |_| true, |_, _| unreachable!()),
            Err(INVALID_PARAM_STRUCT)
        );
        for fail in [CE_ALL_PHYSICAL_CAPS, ENGINES_V2] {
            assert_eq!(
                ce_all_caps(&mut out, |_| true, |id, _| id != fail),
                Err(NOT_SUPPORTED)
            );
        }
        for list in [[0, 0, 0], [85, 1, 2], [2, 11, 11], [1, 84, 0]] {
            let result = ce_all_caps(
                &mut out,
                |_| true,
                |cmd, data| {
                    if cmd == ENGINES_V2 {
                        for (i, id) in list.into_iter().enumerate() {
                            put(data, 4 * i, id);
                        }
                    }
                    true
                },
            );
            assert_eq!(result, Err(INVALID_DATA));
        }
        assert_eq!(out, [0xaa; 136]);
    }

    #[test]
    fn ce_two_caps_bytes_or_full_mask() {
        for (cmd, value) in [(CE_CAPS, 0x03e0), (CE_PCE_MASK, 0xffff03e0)] {
            let mut p = [0xff; 8];
            put(&mut p, 0, 11);
            assert_eq!(
                inline(cmd, &mut p, |id, q| {
                    assert_eq!(
                        id,
                        if cmd == CE_CAPS {
                            CE_PHYSICAL_CAPS
                        } else {
                            cmd
                        }
                    );
                    assert!(!physical_request(CE_CAPS, q));
                    assert!(physical_request(id, q));
                    assert_eq!(word(q, 0), 11);
                    put(q, 4, 0xffff03e0);
                    true
                }),
                0
            );
            assert_eq!(word(&p, 4), value);
            for bad in [1, 8, 19, 51, 62, u32::MAX] {
                put(&mut p, 0, bad);
                assert_eq!(inline(cmd, &mut p, |_, _| unreachable!()), INVALID_ARGUMENT);
            }
        }
    }

    #[test]
    fn nvenc_pointer_stays_in_host_and_nvdec_instance_is_bounded() {
        let mut p = descriptor(6, 0x4230);
        let enc = nested(NVENC, &mut p, |cmd, q| {
            assert_eq!(cmd, NVENC_V2);
            assert!(physical_request(cmd, q));
            q[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
            true
        })
        .unwrap();
        assert_eq!(enc.ptr, 0x4230);
        assert_eq!(enc.bytes(), &[1, 2, 3, 4, 5, 6]);
        for (count, ptr) in [(5, 0x4230), (6, 0), (6, USER_END - 5)] {
            assert!(nested(NVENC, &mut descriptor(count, ptr), |_, _| unreachable!()).is_err());
        }
        let mut dec = [0; 12];
        dec[..8].fill(0xab);
        assert_eq!(
            inline(NVDEC_V2, &mut dec, |cmd, q| {
                assert!(physical_request(cmd, q));
                q[..8].fill(1);
                true
            }),
            0
        );
        assert_eq!(&dec[..8], &[1; 8]);
        dec[8] = 1;
        assert_eq!(
            inline(NVDEC_V2, &mut dec, |_, _| unreachable!()),
            INVALID_ARGUMENT
        );
    }

    #[test]
    fn unsupported_commands_and_incomplete_physical_controls_do_not_succeed() {
        // Watchdog ownership belongs to the host subdevice. BINAPI is private.
        for (cmd, n) in [(0x2080220b, 0), (0x2080220c, 0), (0x20810107, 2)] {
            let p = &mut [0; 2][..n];
            assert!(!physical_request(cmd, p));
            assert_eq!(inline(cmd, p, |_, _| unreachable!()), NOT_SUPPORTED);
        }
        for cmd in [
            0x20808159,
            0x20810107,
            0x2080200a,
            PERSISTENCE,
            ENGINES,
            NVENC,
        ] {
            assert!(!physical_request(cmd, &[0; 332]));
        }
        let mut p = [0xff; ENGINE_BYTES];
        assert_eq!(
            inline(0x20808159, &mut p[..332], |_, _| unreachable!()),
            NOT_SUPPORTED
        );
        assert_eq!(
            inline(ENGINES_V2, &mut p, |_, q| {
                q.fill(1);
                false
            }),
            NOT_SUPPORTED
        );
        assert_eq!(p, [0xff; ENGINE_BYTES]);
        for cmd in [
            PARTNERS,
            ENGINES_V2,
            CE_PHYSICAL_CAPS,
            CE_PCE_MASK,
            NVDEC_V2,
            NVENC_V2,
        ] {
            let n = wire_size(cmd).unwrap();
            assert!(!physical_request(cmd, &[0; ENGINE_BYTES][..n - 1]));
            assert!(!physical_request(cmd, &p[..n]));
        }
    }
}

/// R615 NV2080 graphics context requests. Rebuild routes on the physical
/// subdevice. Compute WFI, CTA and CILP are selected by GSP on a promoted
/// channel. Never accept GFXP, which needs separate pool bindings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GrMode {
    Zcull(u64),
    Preempt { flags: u32, compute: u32 },
}

impl GrMode {
    pub(crate) fn parse(cmd: u32, root: u32, p: &[u8]) -> Option<(u32, Self)> {
        let mode = match cmd {
            0x20801208
                if p.len() == 24 && word(p, 0) == root && word(p, 16) == 2 && word(p, 20) == 0 =>
            {
                let va = u64::from_le_bytes(p[8..16].try_into().ok()?);
                if va == 0 || va & 4095 != 0 || va >= 1 << 49 {
                    return None;
                }
                Self::Zcull(va)
            }
            0x20801210 if p.len() == 32 && p[16..] == [0; 16] && word(p, 8) == 0 => {
                let (flags, compute) = (word(p, 0), word(p, 12));
                if !(1..=3).contains(&flags) || compute > 2 || (compute != 0 && flags & 1 == 0) {
                    return None;
                }
                Self::Preempt { flags, compute }
            }
            _ => return None,
        };
        let ch = word(p, 4);
        (ch != 0 && ch != root).then_some((ch, mode))
    }

    pub(crate) fn physical(cmd: u32, client: u32, handle: u32, p: &mut [u8]) -> bool {
        let Some((channel, mode)) = Self::parse(cmd, client, p) else {
            return false;
        };
        if channel != handle || handle >> 24 != 0xd1 {
            return false;
        }
        if matches!(mode, Self::Zcull(_)) {
            put(p, 0, client);
        }
        true
    }
}

#[test]
fn rm_gr_uses_the_physical_channel_and_no_unallocated_preemption_modes() {
    let mut p = [0u8; 32];
    put(&mut p, 0, 0xc1d00003);
    put(&mut p, 4, 0xbeef0100);
    put(&mut p, 8, 0x4280000);
    put(&mut p, 16, 2);
    assert_eq!(
        GrMode::parse(0x20801208, 0xc1d00003, &p[..24]),
        Some((0xbeef0100, GrMode::Zcull(0x4280000)))
    );
    assert!(GrMode::parse(0x20801208, 0xc1d00004, &p[..24]).is_none());
    assert!(!GrMode::physical(
        0x20801208,
        0xc1000001,
        0xd100003a,
        &mut p[..24]
    ));
    put(&mut p, 0, 0xc1000001);
    put(&mut p, 4, 0xd100003a);
    assert!(GrMode::physical(
        0x20801208,
        0xc1000001,
        0xd100003a,
        &mut p[..24]
    ));
    put(&mut p, 0, 1);
    p[8..].fill(0);
    put(&mut p, 12, 1);
    assert!(GrMode::physical(0x20801210, 0xc1000001, 0xd100003a, &mut p));
    put(&mut p, 12, 2);
    assert!(GrMode::physical(0x20801210, 0xc1000001, 0xd100003a, &mut p));
    let mut unselected = p;
    put(&mut unselected, 0, 2);
    assert!(GrMode::parse(0x20801210, 0xc1d00003, &unselected).is_none());
    for at in [8, 12, 16, 24] {
        let mut bad = p;
        put(&mut bad, at, 3);
        assert!(GrMode::parse(0x20801210, 0xc1d00003, &bad).is_none());
    }
}
