// SPDX-License-Identifier: GPL-2.0
//! R615 NV_CHANNEL_ALLOC_PARAMS, GA106 restricted graphics, copy and OFA channels.
//! Treat user handles as lookup keys only. Rebuild the GSP request from pins.
#![forbid(unsafe_code)]

pub(crate) const CLASS: u32 = 0xc56f;
pub(crate) const BYTES: usize = 376;

pub(crate) const DISP_SW: u32 = 0x9072;
const COPY: u32 = 0xc7b5;
const VIDEO_NVDEC: u32 = 0xc7b0;
const VIDEO_NVENC: u32 = 0xc7b7;
const VIDEO_OFA: u32 = 0xc7fa;
const NVDEC0: u32 = 0x13;
const NVENC0: u32 = 0x1b;
const OFA0: u32 = 0x33;
const GR0: u32 = 1;
const SW: u32 = 0x22;
// R615 alloc_channel.h, NVOS04_FLAGS_GROUP_CHANNEL_THREAD_ONE (29:28)
// and GROUP_CHANNEL_RUNQUEUE_ONE (4). kfifoValidateSCGTypeAndRunqueue_GP102
// rejects COMPUTE1 on runqueue zero. An explicit CUDA GPFIFO instead
// selects either runqueue with the thread field left at zero.
const RUNQUEUE_ONE: u32 = 1 << 4;
const COMPUTE_ONE: u32 = (1 << 28) | RUNQUEUE_ONE;

/// These KernelGraphicsObject classes accept RS_OPTIONAL(NV_GR_ALLOCATION_PARAMETERS).
pub(crate) fn gr_class(class: u32) -> bool {
    matches!(class, 0x902d | 0xa140 | 0xc797 | 0xc7c0)
}

/// Class-specific copy length for a non-NULL NVOS21/64 parameter pointer.
pub(crate) fn engine_size(class: u32) -> Option<u32> {
    match class {
        DISP_SW => Some(12),     // NV9072_ALLOCATION_PARAMETERS
        COPY => Some(8),         // NVB0B5_ALLOCATION_PARAMETERS
        VIDEO_NVDEC => Some(12), // NV_BSP_ALLOCATION_PARAMETERS
        VIDEO_NVENC => Some(12), // NV_MSENC_ALLOCATION_PARAMETERS
        VIDEO_OFA => Some(12),   // NV_OFA_ALLOCATION_PARAMETERS
        _ if gr_class(class) => Some(16),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Engine {
    pub(crate) engine: u32,
    pub(crate) index: u32,
}

impl Engine {
    /// Validate only supported arguments. The transport builds fresh
    /// allocation parameters from these values, including output-only caps.
    pub(crate) fn parse(class: u32, p: &[u8]) -> Result<Self, u32> {
        let size = engine_size(class).ok_or(0x22u32)?;
        let optional = gr_class(class) || matches!(class, VIDEO_NVDEC | VIDEO_NVENC);
        if p.len() != size as usize && !(p.is_empty() && optional) {
            return Err(0x3a);
        }
        let word = |i: usize| u32::from_le_bytes(p[i..i + 4].try_into().unwrap());
        match class {
            DISP_SW => {
                // GA106 exposes four logical heads. Admit only the current
                // display on the specified head, never a user display mask.
                if word(0) >= 4 {
                    return Err(0x1f);
                }
                if word(4) != 0 {
                    return Err(0x56);
                }
                Ok(Self {
                    engine: SW,
                    index: word(0),
                })
            }
            COPY => {
                // Version zero selects an instance. Version one uses the
                // NV2080 engine ordinal. This ICD uses COPY2 and COPY3
                // for the two device-owned asynchronous queues.
                let engine = match (word(0), word(4)) {
                    (0, n @ 0..=3) => 9 + n,
                    (1, e @ 9..=12) => e,
                    (0 | 1, _) => return Err(0x1f),
                    _ => return Err(0x56),
                };
                Ok(Self { engine, index: 0 })
            }
            VIDEO_NVDEC | VIDEO_NVENC | VIDEO_OFA => {
                let engine = match class {
                    VIDEO_NVDEC => NVDEC0,
                    VIDEO_NVENC => NVENC0,
                    _ => OFA0,
                };
                if p.is_empty() {
                    return Ok(Self { engine, index: 0 });
                }
                // R615 kernel_{nvdec,nvenc,ofa}_engdesc.c: GA106 exposes
                // instance zero for each video engine. Forward only
                // prohibitMultipleInstances to Core.
                if word(0) != size {
                    return Err(0x3a);
                }
                if word(4) > 1 || word(8) != 0 {
                    return Err(0x1f);
                }
                Ok(Self {
                    engine,
                    index: word(4),
                })
            }
            _ => {
                // R615 nvos.h. Core always constructs a fresh v2 request
                // for GSP. The caller's final caps word is output only.
                if !p.is_empty() {
                    if word(8) != size {
                        return Err(0x3a);
                    }
                    if word(0) != 2 || word(4) != 0 {
                        return Err(0x56);
                    }
                }
                Ok(Self { engine: GR0, index: 0 })
            }
        }
    }

    pub(crate) fn allowed_on(self, parent: u32) -> bool {
        match parent {
            GR0 => matches!(self.engine, GR0 | SW | 9..=11),
            9..=12 | NVDEC0 | NVENC0 | OFA0 => self.engine == parent,
            _ => false,
        }
    }

    /// R615 channel_descendant.c: on Ampere a GR-bound channel selects
    /// its partner CE from its runqueue. The actual engine comes from the
    /// physical GET_CLASS reply, not from the userspace CE preference.
    pub(crate) fn accepts(self, parent: u32, physical: u32) -> bool {
        if !self.allowed_on(parent) {
            false
        } else if parent == GR0 && (9..=11).contains(&self.engine) {
            (9..=11).contains(&physical)
        } else {
            self.engine == physical
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Request {
    pub(crate) notifier: u32,
    pub(crate) fifo_handle: u32,
    pub(crate) fifo: u64,
    pub(crate) entries: u32,
    pub(crate) share: u32,
    pub(crate) space: u32,
    pub(crate) userd: u32,
    pub(crate) offset: u64,
    pub(crate) engine: u32,
    pub(crate) queue_flags: u32,
}
impl Request {
    pub(crate) fn runqueue_one(&self) -> bool {
        self.queue_flags & RUNQUEUE_ONE != 0
    }

    pub(crate) fn parse(data: &[u8]) -> Result<Self, u32> {
        if data.len() != BYTES {
            return Err(0x3a);
        }
        let word = |off: usize| u32::from_le_bytes(data[off..off + 4].try_into().unwrap());
        let addr = |off: usize| u64::from_le_bytes(data[off..off + 8].try_into().unwrap());
        let flags = word(20);
        let req = Self {
            notifier: word(0),
            fifo_handle: word(4),
            fifo: addr(8),
            entries: word(16),
            share: word(24),
            space: word(28),
            userd: word(36),
            offset: addr(72),
            engine: if word(4) != 0 && word(24) != 0 && word(136) == 0 {
                GR0
            } else {
                word(136)
            },
            queue_flags: flags,
        };
        if req.notifier == 0
            || (req.share != 0 && req.space != 0)
            || (req.share == 0 && req.space == 0 && req.fifo_handle == 0)
            || req.userd == 0
            || req.fifo == 0
            || req.fifo & 4095 != 0
            || !req.entries.is_power_of_two()
            || !(512..=32768).contains(&req.entries)
            || req
                .fifo
                .checked_add(u64::from(req.entries) * 8)
                .is_none_or(|end| end > 1 << 40)
            || req.offset & 511 != 0
            || req.offset.checked_add(512).is_none()
        {
            return Err(0x1f);
        }
        // R615 kchannelConstruct: an explicit context share belongs to
        // a TSG. A direct DEVICE channel instead names the pointer-based
        // hVASpace. For an explicit CUDA FIFO with neither supplied,
        // defer engine and VA resolution to the owning legacy COPY TSG.
        let direct_video = matches!(req.engine, 11 | 12 | NVDEC0 | NVENC0 | OFA0)
            && req.share == 0
            && req.space == 0
            && req.fifo_handle != 0
            && req.fifo_handle != req.userd
            && flags == 0;
        if !matches!(
            (req.engine, req.share, req.fifo_handle, flags),
            (GR0, 1.., 0, 0 | COMPUTE_ONE)
                | (GR0, 1.., 1.., 0 | RUNQUEUE_ONE)
                | (0, 0, 1.., 0)
                | (11 | 12 | NVDEC0 | NVENC0 | OFA0, 0, 0, 0)
        ) && !direct_video
            || (!direct_video
                && req.fifo_handle != 0
                && (req.fifo_handle != req.userd || word(136) != 0))
            || (!direct_video && req.fifo_handle != 0 && req.space != 0)
            || word(32) != 0
            || data[40..68]
                .iter()
                .chain(&data[80..136])
                .chain(&data[140..])
                .any(|&v| v != 0)
        {
            return Err(0x56);
        }
        Ok(req)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_params_for_ampere_channel_descendants() {
        for class in [0x902d, 0xa140, 0xc797, 0xc7c0] {
            let args = Engine::parse(class, &[]).unwrap();
            assert_eq!(args.engine, GR0);
            assert!(args.allowed_on(GR0));
            assert!(!args.allowed_on(9));
            assert!(!args.accepts(GR0, 9));
            assert_eq!(Engine::parse(class, &[0; 16]), Err(0x3a));
            let mut params = [0; 16];
            params[0] = 2;
            params[8] = 16;
            params[12..].fill(0xff);
            assert_eq!(Engine::parse(class, &params), Ok(args));
            assert_eq!(Engine::parse(class, &params[..15]), Err(0x3a));
            for (off, value, status) in [(0, 1, 0x56), (4, 1, 0x56), (8, 12, 0x3a)] {
                let mut bad = params;
                bad[off] = value;
                assert_eq!(Engine::parse(class, &bad), Err(status));
            }
        }
        for class in [DISP_SW, COPY, VIDEO_OFA] {
            assert_eq!(Engine::parse(class, &[]), Err(0x3a));
        }
        assert_eq!(Engine::parse(0xc997, &[]), Err(0x22));
        for instance in 0..4 {
            let mut params = [0; 8];
            params[4] = instance;
            let args = Engine::parse(COPY, &params).unwrap();
            params[0] = 1;
            params[4] += 9;
            assert_eq!(Engine::parse(COPY, &params), Ok(args));
            assert_eq!(args.engine, u32::from(instance) + 9);
            assert!(args.allowed_on(args.engine));
            assert_eq!(args.accepts(GR0, 9), instance < 3);
            assert!(!args.accepts(GR0, 12));
            assert_eq!(args.allowed_on(12), instance == 3);
            assert_eq!(args.allowed_on(GR0), instance < 3);
            assert!(!args.accepts(args.engine, GR0));
        }
        for (version, engine) in [(0, 4), (0, 9), (1, 0), (1, 8), (1, 13), (2, 9)] {
            let mut params = [0; 8];
            params[0] = version;
            params[4] = engine;
            assert!(Engine::parse(COPY, &params).is_err());
        }
        let mut p = [0; 12];
        assert_eq!(Engine::parse(DISP_SW, &p[..8]), Err(0x3a));
        p[0] = 4;
        assert_eq!(Engine::parse(DISP_SW, &p), Err(0x1f));
        p[0] = 3;
        p[4] = 1;
        assert_eq!(Engine::parse(DISP_SW, &p), Err(0x56));
        p[4] = 0;
        p[8..].fill(0xff);
        assert_eq!(
            Engine::parse(DISP_SW, &p),
            Ok(Engine {
                engine: SW,
                index: 3
            })
        );
    }

    #[test]
    fn c7fa_requires_its_wire_size_boolean_and_sole_ampere_instance() {
        let mut p = [0; 12];
        assert_eq!(Engine::parse(VIDEO_OFA, &[]), Err(0x3a));
        assert_eq!(Engine::parse(VIDEO_OFA, &p), Err(0x3a));
        p[0] = 12;
        for flag in [0, 1] {
            p[4] = flag;
            let args = Engine::parse(VIDEO_OFA, &p).unwrap();
            assert_eq!((args.engine, args.index), (51, u32::from(flag)));
            assert!(args.accepts(51, 51));
            for other in [GR0, 11, 12, 62] {
                assert!(!args.allowed_on(other));
                assert!(!args.accepts(51, other));
            }
        }
        p[4] = 2;
        assert_eq!(Engine::parse(VIDEO_OFA, &p), Err(0x1f));
        p[4] = 0;
        p[8] = 1;
        assert_eq!(Engine::parse(VIDEO_OFA, &p), Err(0x1f));
        for (class, expected_engine) in [(VIDEO_NVDEC, NVDEC0), (VIDEO_NVENC, NVENC0)] {
            assert_eq!(
                Engine::parse(class, &[]),
                Ok(Engine {
                    engine: expected_engine,
                    index: 0,
                })
            );
            let mut vp = [0; 12];
            assert_eq!(Engine::parse(class, &vp), Err(0x3a));
            vp[0] = 12;
            vp[4] = 1;
            let args = Engine::parse(class, &vp).unwrap();
            assert_eq!((args.engine, args.index), (expected_engine, 1));
            assert!(args.accepts(expected_engine, expected_engine));
            assert!(!args.allowed_on(GR0));
            vp[8] = 1;
            assert_eq!(Engine::parse(class, &vp), Err(0x1f));
        }
    }

    #[test]
    fn gr_fifo_runqueue_one_requires_a_share() {
        let mut d = [0; BYTES];
        for (off, v) in [
            (0, 0x5c000018u32),
            (4, 0x5c000014),
            (8, 0x200000),
            (12, 2),
            (16, 1024),
            (24, 0x5c000013),
            (36, 0x5c000014),
            (72, 8192),
        ] {
            d[off..off + 4].copy_from_slice(&v.to_le_bytes());
        }
        let r = Request::parse(&d).unwrap();
        assert_eq!(
            (r.fifo, r.engine, r.fifo_handle),
            (0x200200000, GR0, r.userd)
        );
        assert!(!r.runqueue_one());
        d[20] = 0x10;
        let sibling = Request::parse(&d).unwrap();
        assert!(sibling.runqueue_one());
        assert_eq!(sibling.queue_flags, 0x10);
        for bit in (0..32).filter(|&b| b != 4) {
            let mut bad = d;
            bad[20..24].copy_from_slice(&(0x10u32 | (1 << bit)).to_le_bytes());
            assert_eq!(Request::parse(&bad), Err(0x56));
        }
        let mut legacy = d;
        legacy[24..28].fill(0);
        assert_eq!(Request::parse(&legacy), Err(0x56));
        legacy[20] = 0;
        assert_eq!(Request::parse(&legacy).unwrap().engine, 0);
        for (off, value) in [(136, 11), (28, 1), (32, 1)] {
            let mut bad = legacy;
            bad[off] = value;
            assert!(Request::parse(&bad).is_err());
        }
        d[4] += 1;
        assert!(Request::parse(&d).is_err());
    }

    #[test]
    fn direct_channels_use_the_explicit_pointer_space_only() {
        for (engine, fifo, offset) in [
            (11, 0x4100000, 0x7fc00),
            (12, 0x423b000, 0x7fa00),
            (51, 0x7500000, 0x7c200),
        ] {
            let mut p = [0; BYTES];
            for (at, value) in [
                (0, 0xbeef000cu32),
                (8, fifo),
                (16, 32768),
                (28, 0xbeef0300),
                (36, 3),
                (72, offset),
                (136, engine),
            ] {
                p[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
            let r = Request::parse(&p).unwrap();
            assert_eq!((r.engine, r.share, r.space), (engine, 0, 0xbeef0300));
            for (at, value) in [
                (24, 1u32),
                (20, 0x1000_0010),
                (28, 0),
                (32, 1),
                (136, 1),
                (136, 13),
                (136, 62),
                (248, 1),
                (252, 1),
            ] {
                let mut bad = p;
                bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
                assert!(Request::parse(&bad).is_err());
            }
        }
    }

    #[test]
    fn icd_second_gr_channel_only_admits_the_paired_runqueue_and_thread() {
        let mut d = [0u8; BYTES];
        for (off, v) in [
            (0, 0xbeec000cu32),
            (8, 0x4d80000),
            (16, 32768),
            (20, 0x1000_0010),
            (24, 0xcef000c1),
            (36, 3),
            (72, 0x7ee00),
            (136, 1),
        ] {
            d[off..off + 4].copy_from_slice(&v.to_le_bytes());
        }
        let r = Request::parse(&d).unwrap();
        assert!(r.runqueue_one());
        assert_eq!((r.share, r.engine), (0xcef000c1, GR0));
        for bit in 0..32 {
            let mut bad = d;
            bad[20..24].copy_from_slice(&(0x1000_0010u32 ^ (1 << bit)).to_le_bytes());
            assert_eq!(Request::parse(&bad), Err(0x56), "flag bit {bit}");
        }
        d[20..24].copy_from_slice(&0x2000_0010u32.to_le_bytes());
        assert_eq!(Request::parse(&d), Err(0x56));
    }

    #[test]
    fn actual_gr_request_and_invalid_descriptors() {
        let mut d = [0u8; BYTES];
        for (off, v) in [
            (0, 0xbeef000cu32),
            (8, 0x4020000),
            (16, 32768),
            (24, 0xcef00000),
            (36, 3),
            (72, 0x7fe00),
            (136, 1),
        ] {
            d[off..off + 4].copy_from_slice(&v.to_le_bytes());
        }
        let r = Request::parse(&d).unwrap();
        assert!(!r.runqueue_one());
        assert_eq!(r.offset + 512, 0x80000);
        for at in [
            4, 8, 16, 20, 28, 32, 40, 72, 80, 136, 140, 144, 148, 152, 176, 224, 252, 256, 375,
        ] {
            let mut bad = d;
            bad[at] ^= 1;
            assert!(Request::parse(&bad).is_err(), "{at}");
        }
        assert_eq!(Request::parse(&d[..375]), Err(0x3a));
    }
}
