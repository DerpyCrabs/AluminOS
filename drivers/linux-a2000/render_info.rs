// SPDX-License-Identifier: GPL-2.0
//! GA106 render classes and enabled shader topology, sampled from GSP RM.
//! Wire layouts come from NVIDIA 615.78.08 ctrl0080gpu.h, ctrl0080gr.h and
//! ctrl2080gr.h. The caller owns the live RM device and subdevice.
#![forbid(unsafe_code)]

use self::outputs::{object_control, Error, Transport, DEVICE};
use super::outputs;

const SUBDEVICE: u32 = 0xc1002080;
const CLASSLIST: u32 = 0x800292;
const GR_INFO: u32 = 0x20801228;
const GPC_MASK: u32 = 0x2080122a;
const TPC_MASK: u32 = 0x2080122b;
const CLASS_BYTES: usize = 4 + 200 * 4;
// 63 index/data pairs after the count, then 4 bytes of alignment and
// the 16-byte NV0080_CTRL_GR_ROUTE_INFO. Use RM's default route.
const ROUTE: usize = 512;
const GR_BYTES: usize = ROUTE + 16;
const INDICES: [u32; 3] = [0x0c, 0x20, 0x0d]; // SM version, SMs per TPC, warps per SM

/// A zero class means that RM did not advertise that engine class. Class
/// presence alone says nothing about channel setup or codec support.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Info {
    pub(crate) cls_eng3d: u32,
    pub(crate) cls_compute: u32,
    pub(crate) cls_copy: u32,
    pub(crate) cls_gpfifo: u32,
    pub(crate) cls_eng2d: u32,
    pub(crate) cls_m2mf: u32,
    pub(crate) cls_nvdec: u32,
    pub(crate) gpc_mask: u32,
    /// Indexed by the GPC's bit position, including holes.
    pub(crate) tpc_masks: [u32; 32],
    pub(crate) gpc_count: u32,
    pub(crate) tpc_count: u32,
    pub(crate) sm_count: u32,
    /// Shader architecture in Mesa notation, e.g. 86 for SM 8.6.
    pub(crate) sm: u32,
    pub(crate) sm_per_tpc: u32,
    pub(crate) max_warps_per_sm: u32,
    pub(crate) zcull: Option<[u32; 12]>,
}

// object_control returns exactly the requested parameter size. Only the class
// list has a variable number of entries, bounded before indexing below.
fn get(p: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([p[at], p[at + 1], p[at + 2], p[at + 3]])
}

fn put(p: &mut [u8], at: usize, value: u32) {
    p[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn classes(p: &[u8]) -> Result<Info, Error> {
    let count = get(p, 0) as usize;
    if count > (CLASS_BYTES - 4) / 4 {
        return Err(Error::Reply);
    }
    let mut info = Info::default();
    for i in 0..count {
        let id = get(p, 4 + 4 * i);
        // Full class IDs from g_gpu_class_list.c::gpuGetClassDescriptorList_GA106.
        // RM also advertises management classes and older FIFO interfaces.
        match id {
            0xc797 => info.cls_eng3d = id,
            0xc7c0 => info.cls_compute = id,
            0xc7b5 => info.cls_copy = id,
            0xc36f | 0xc46f | 0xc56f => info.cls_gpfifo = info.cls_gpfifo.max(id),
            0x902d => info.cls_eng2d = id,
            0xa140 => info.cls_m2mf = id,
            0xc7b0 => info.cls_nvdec = id,
            _ => {}
        }
    }
    if info.cls_eng3d == 0 || info.cls_gpfifo == 0 {
        return Err(Error::Reply);
    }
    Ok(info)
}

/// Use the same heap scratch as display discovery. No pointer into a reply
/// survives the next exchange. Only return a snapshot after every GPC succeeds.
pub(crate) fn query(q: &mut impl Transport, scratch: &mut [u8]) -> Result<Info, Error> {
    if scratch.len() < outputs::CONTROL + CLASS_BYTES {
        return Err(Error::Buffer);
    }
    let mut info = classes(object_control(
        q,
        scratch,
        DEVICE,
        CLASSLIST,
        CLASS_BYTES,
        |_| Ok(()),
    )?)?;
    let gr = object_control(q, scratch, SUBDEVICE, GR_INFO, GR_BYTES, |p| {
        put(p, 0, INDICES.len() as u32);
        for (i, &index) in INDICES.iter().enumerate() {
            put(p, 4 + i * 8, index);
        }
        Ok(())
    })?;
    if get(gr, 0) != INDICES.len() as u32
        || INDICES
            .iter()
            .enumerate()
            .any(|(i, &index)| get(gr, 4 + i * 8) != index)
        || gr[ROUTE..] != [0; 16]
    {
        return Err(Error::Reply);
    }
    let version = get(gr, 8);
    let major = version >> 8;
    let minor = version & 255;
    info.sm_per_tpc = get(gr, 16);
    info.max_warps_per_sm = get(gr, 24);
    // Keep the architecture and resource limits representable in Mesa's
    // byte-sized fields. Reject empty SM and warp limits.
    info.sm = major * 10 + minor;
    if major < 5
        || minor > 9
        || info.sm > 255
        || !(1..=255).contains(&info.sm_per_tpc)
        || !(1..=255).contains(&info.max_warps_per_sm)
    {
        return Err(Error::Reply);
    }

    let gpcs = object_control(q, scratch, SUBDEVICE, GPC_MASK, 24, |_| Ok(()))?;
    info.gpc_mask = get(gpcs, 16);
    if gpcs[..16] != [0; 16] || info.gpc_mask == 0 {
        return Err(Error::Reply);
    }
    info.gpc_count = info.gpc_mask.count_ones();
    for (gpc, mask) in info.tpc_masks.iter_mut().enumerate() {
        if info.gpc_mask & (1 << gpc) == 0 {
            continue;
        }
        let tpcs = object_control(q, scratch, SUBDEVICE, TPC_MASK, 24, |p| {
            put(p, 16, gpc as u32);
            Ok(())
        })?;
        *mask = get(tpcs, 20);
        if tpcs[..16] != [0; 16] || get(tpcs, 16) != gpc as u32 || *mask == 0 {
            return Err(Error::Reply);
        }
        info.tpc_count += mask.count_ones();
    }
    // At most 32 GPCs with 32 TPCs each, and at most 255 SMs per TPC.
    info.sm_count = info.tpc_count * info.sm_per_tpc;
    Ok(info)
}

/// R615 returns one entry per physical GR. GA106 uses engine zero.
/// Reject empty divisors and more subregions than Mesa NIL can represent.
pub(crate) fn zcull(p: &[u8], size: u32, alignment: u32) -> Result<[u32; 12], Error> {
    if p.len() != 8 * 40 || size == 0 || !alignment.is_power_of_two() {
        return Err(Error::Reply);
    }
    let mut result = [0; 12];
    for (i, w) in result[..10].iter_mut().enumerate() {
        *w = get(p, 4 * i);
    }
    if [0, 1, 2, 3, 4, 7, 8, 9].iter().any(|&i| result[i] == 0)
        || result[7] > 16
        || [0, 1, 8, 9].iter().any(|&i| result[i] > 65536)
    {
        return Err(Error::Reply);
    }
    result[10] = size;
    result[11] = alignment;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use outputs::{Function, CLIENT};

    struct Mock<F> {
        calls: Vec<u32>,
        gpcs: Vec<u32>,
        amend: F,
    }

    impl<F: FnMut(u32, &mut [u8])> Mock<F> {
        fn new(amend: F) -> Self {
            Self {
                calls: vec![],
                gpcs: vec![],
                amend,
            }
        }
    }

    impl<F: FnMut(u32, &mut [u8])> Transport for Mock<F> {
        fn exchange(&mut self, function: Function, data: &mut [u8]) -> Result<(), Error> {
            assert_eq!(function, Function::Control);
            let (header, p) = data.split_at_mut(outputs::CONTROL);
            assert_eq!(get(header, 0), CLIENT);
            assert_eq!(get(header, 16) as usize, p.len());
            let cmd = get(header, 8);
            self.calls.push(cmd);
            assert_eq!(
                get(header, 4),
                if cmd == CLASSLIST { DEVICE } else { SUBDEVICE }
            );
            let mut request = vec![0; p.len()];
            match cmd {
                0x800292 => {
                    assert_eq!(p.len(), 804);
                    assert_eq!(p, request);
                    let ids = [
                        0xc797, 0xc56f, 0xc7b5, 0xa140, 0xc7c0, 0xc7b0, 0x902d, 0xc36f, 0xc46f,
                        0xff97, 0xffc0, 0xffb0, 0xff6f,
                    ];
                    put(p, 0, ids.len() as u32);
                    for (i, &id) in ids.iter().enumerate() {
                        put(p, 4 + 4 * i, id);
                    }
                }
                0x20801228 => {
                    assert_eq!(p.len(), 528);
                    for (at, value) in [(0, 3), (4, 12), (12, 32), (20, 13)] {
                        put(&mut request, at, value);
                    }
                    assert_eq!(p, request);
                    // Same GR data as AluminOS firmware_topology_and_partner.
                    put(p, 8, 0x806);
                    put(p, 16, 2);
                    put(p, 24, 48);
                }
                0x2080122a => {
                    assert_eq!(p.len(), 24);
                    assert_eq!(p, request);
                    put(p, 16, 2);
                }
                0x2080122b => {
                    assert_eq!(p.len(), 24);
                    let id = get(p, 16);
                    self.gpcs.push(id);
                    put(&mut request, 16, id);
                    assert_eq!(p, request);
                    put(p, 20, 7);
                }
                _ => panic!("unexpected RM control {:#x}", cmd),
            }
            (self.amend)(cmd, p);
            Ok(())
        }
    }

    #[test]
    fn zcull_uses_gr0_geometry_and_exact_save_size() {
        let mut p = [0u8; 320];
        let fields = [224, 32, 3584, 5120, 128, 224, 1344, 16, 224, 64];
        for (i, w) in fields.iter().enumerate() {
            put(&mut p, 4 * i, *w);
        }
        let data = zcull(&p, 657408, 4096).unwrap();
        assert_eq!(data[..10], fields);
        assert_eq!(data[10..], [657408, 4096]);
        assert!(zcull(&p[..319], 657408, 4096).is_err());
        assert!(zcull(&p, 657408, 3).is_err());
        for (i, v) in [(2, 0), (7, 0), (7, 17), (8, 0), (9, u32::MAX)] {
            let mut bad = p;
            put(&mut bad, 4 * i, v);
            assert!(zcull(&bad, 657408, 4096).is_err());
        }
    }

    #[test]
    fn r615_layout_and_aluminos_topology() {
        let mut q = Mock::new(|_, _| {});
        let i = query(&mut q, &mut [0xaa; 844]).unwrap();
        assert_eq!(q.calls, [CLASSLIST, GR_INFO, GPC_MASK, TPC_MASK]);
        assert_eq!(q.gpcs, [1]);
        assert_eq!(
            [
                i.cls_eng3d,
                i.cls_compute,
                i.cls_copy,
                i.cls_gpfifo,
                i.cls_eng2d,
                i.cls_m2mf,
                i.cls_nvdec
            ],
            [0xc797, 0xc7c0, 0xc7b5, 0xc56f, 0x902d, 0xa140, 0xc7b0]
        );
        assert_eq!([i.sm, i.sm_per_tpc, i.max_warps_per_sm], [86, 2, 48]);
        assert_eq!(
            [i.gpc_mask, i.gpc_count, i.tpc_count, i.sm_count],
            [2, 1, 3, 6]
        );
        assert_eq!(i.tpc_masks[1], 7);
    }

    #[test]
    fn holes_preserve_hardware_ids_and_class_list_count_is_authoritative() {
        let mut q = Mock::new(|cmd, p| match cmd {
            CLASSLIST => put(p, 0, 2),
            GPC_MASK => put(p, 16, 0x80000005),
            TPC_MASK => put(p, 20, 1 << get(p, 16)),
            _ => {}
        });
        let i = query(&mut q, &mut [0; outputs::BUFFER_SIZE]).unwrap();
        assert_eq!(q.gpcs, [0, 2, 31]);
        assert_eq!(i.tpc_masks[31], 1 << 31);
        assert_eq!(i.tpc_masks[1], 0);
        assert_eq!([i.gpc_count, i.tpc_count, i.sm_count], [3, 3, 6]);
        assert_eq!([i.cls_compute, i.cls_copy, i.cls_nvdec], [0; 3]);
    }

    #[test]
    fn malformed_replies_fail_without_partial_results() {
        for (command, at, value) in [
            (CLASSLIST, 0, 201),
            (CLASSLIST, 4, 0xdead0097),
            (CLASSLIST, 0, 1),
            (GR_INFO, 4, 32),
            (GR_INFO, 8, u32::MAX),
            (GR_INFO, 16, 0),
            (GR_INFO, 24, 256),
            (GR_INFO, 512, 1),
            (GPC_MASK, 16, 0),
            (TPC_MASK, 16, 0),
            (TPC_MASK, 20, 0),
        ] {
            let mut q = Mock::new(|cmd, p| {
                if cmd == command {
                    put(p, at, value);
                }
            });
            assert_eq!(query(&mut q, &mut [0; 844]), Err(Error::Reply));
            assert_eq!(q.calls.last(), Some(&command));
        }
    }

    #[test]
    fn rm_failure_at_last_gpc_is_propagated() {
        struct FailLast;
        impl Transport for FailLast {
            fn exchange(&mut self, f: Function, data: &mut [u8]) -> Result<(), Error> {
                if get(data, 8) == TPC_MASK && get(data, outputs::CONTROL + 16) == 1 {
                    put(data, 12, 0x56);
                    return Ok(());
                }
                Mock::new(|cmd, p| {
                    if cmd == GPC_MASK {
                        put(p, 16, 3);
                    }
                })
                .exchange(f, data)
            }
        }
        assert_eq!(
            query(&mut FailLast, &mut [0; 844]),
            Err(Error::Status(TPC_MASK, 0x56))
        );
    }

    #[test]
    fn no_rpc_if_scratch_is_too_small() {
        let mut q = Mock::new(|_, _| {});
        assert_eq!(query(&mut q, &mut [0; 843]), Err(Error::Buffer));
        assert!(q.calls.is_empty());
    }
}

// Fixed R615 physical-domain queries used by the GA10x telemetry path in
// nvdriver. Read-only and independent of the client-controlled RM ABI.
#[derive(Clone, Copy)]
pub(crate) enum Metric {
    Clocks,
    Util,
}

impl Metric {
    fn layout(self) -> (u32, usize, usize, usize, usize) {
        // Command, length, count field, first domain field, record stride.
        match self {
            Self::Clocks => (0x20809004, 1544, 4, 12, 48),
            Self::Util => (0x2080a097, 1168, 0, 4, 16),
        }
    }

    pub(crate) fn read(
        self,
        q: &mut impl Transport,
        scratch: &mut [u8],
    ) -> Result<[u32; 2], Error> {
        let (cmd, len, count, first, stride) = self.layout();
        let reply = object_control(q, scratch, SUBDEVICE, cmd, len, |p| {
            put(p, count, 2);
            put(p, first, 1);
            put(p, first + stride, 16);
            Ok(())
        })?;
        self.decode(reply)
    }

    fn decode(self, p: &[u8]) -> Result<[u32; 2], Error> {
        let (_, len, count, first, stride) = self.layout();
        if p.len() != len
            || get(p, count) != 2
            || get(p, first) != 1
            || get(p, first + stride) != 16
        {
            return Err(Error::Reply);
        }
        let pair = [get(p, first + 4), get(p, first + stride + 4)];
        let valid = match self {
            Self::Clocks => pair.iter().all(|v| (1000..=32_000_000).contains(v)),
            Self::Util => {
                pair.iter().all(|v| *v <= 100) && (get(p, 0x488) != 0 || get(p, 0x48c) != 0)
            }
        };
        if !valid {
            return Err(Error::Reply);
        }
        Ok(pair)
    }
}

#[cfg(test)]
#[test]
fn telemetry_rejects_stale_domain_slots() {
    let mut clk = [0; 1544];
    for (offset, value) in [(4, 2), (12, 1), (16, 1230000), (60, 16), (64, 5500000)] {
        put(&mut clk, offset, value);
    }
    assert_eq!(Metric::Clocks.decode(&clk).unwrap(), [1230000, 5500000]);
    put(&mut clk, 60, 1);
    assert!(Metric::Clocks.decode(&clk).is_err());
    let mut util = [0; 1168];
    for (offset, value) in [(0, 2), (4, 1), (8, 86), (20, 16), (24, 17)] {
        put(&mut util, offset, value);
    }
    assert!(Metric::Util.decode(&util).is_err());
    put(&mut util, 0x488, 1);
    assert_eq!(Metric::Util.decode(&util).unwrap(), [86, 17]);
    put(&mut util, 8, 101);
    assert!(Metric::Util.decode(&util).is_err());
}
