// SPDX-License-Identifier: GPL-2.0
//! GA106 NVDEC0 on GSP 615.78.08. The Linux owner supplies a separate
//! restricted C56F channel in the graphics VM. Firmware chooses the Falcon
//! context size and the SET_OBJECT operand, independently of the chip ID.
//!
//! Use the same context and WFI encoders as AluminOS nvidia_video_channel.rs.
//! Unlike its IRQ-driven queue, this path polls a coherent word and GP_GET.
//! All DMA and VRAM backing must survive both and the eventual RM teardown.
#![forbid(unsafe_code)]

#[cfg(not(test))]
use super::{compute_channel as rm, nvidia_video as video};

#[cfg(test)]
#[rustfmt::skip]
#[path = "compute_channel.rs"]
mod rm;
#[cfg(test)]
#[rustfmt::skip]
#[path = "../../kernel/src/nvidia/nvidia_video.rs"]
mod video;

pub(crate) const CLASS: u32 = 0xc7b0;
pub(crate) const DEVICE_INFO: u32 = 0x20801112;
pub(crate) const DEVICE_BYTES: usize = 12 + 32 * 104;
pub(crate) const FALCON_INFO: u32 = 0x208001b0;
pub(crate) const FALCON_BYTES: usize = 4 + 64 * 20;
pub(crate) const PROMOTE_CTX: u32 = 0x2080012b;
pub(crate) const PROMOTE_BYTES: usize = 48 + 16 * 32;

// Values from separate namespaces. The RM_ENGINE_* constants are only for
// FIFO device-table lookup. The NV2080_* constants select the engine for
// channel allocation, context promotion and scheduling.
const RM_ENGINE_NVDEC0: u32 = 0x1d;
const RM_ENGINE_NVENC0: u32 = 0x25;
const RM_ENGINE_OFA0: u32 = 0x3e;
pub(crate) const NV2080_NVDEC0: u32 = 0x13;
pub(crate) const NV2080_NVENC0: u32 = 0x1b;
pub(crate) const NV2080_OFA0: u32 = 0x33;
const PAGE: u64 = 4096;
const VRAM_ALIGN: u64 = 65536;

fn get(p: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([p[at], p[at + 1], p[at + 2], p[at + 3]])
}

fn put(p: &mut [u8], at: usize, value: u32) {
    p[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// Read all pages, including those after NVDEC0, to reject ambiguous
/// descriptor matches. Each CONTROL request uses caller-owned heap scratch
/// (at least outputs::CONTROL + DEVICE_BYTES, larger than display scratch).
pub(crate) struct Discovery {
    next: Option<u32>,
    descriptor: Option<u32>,
    nvenc: Option<u32>,
    ofa: Option<u32>,
}

/// Discovered Falcon context requirements for video engines present on this GPU.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Contexts {
    pub(crate) nvdec: Option<Context>,
    pub(crate) nvenc: Option<Context>,
    pub(crate) ofa: Option<Context>,
}

impl Contexts {
    pub(crate) fn for_engine(self, engine: u32) -> Option<Context> {
        match engine {
            NV2080_NVDEC0 => self.nvdec,
            NV2080_NVENC0 => self.nvenc,
            NV2080_OFA0 => self.ofa,
            _ => None,
        }
    }
}

impl Discovery {
    pub(crate) fn new() -> Self {
        Self {
            next: Some(0),
            descriptor: None,
            nvenc: None,
            ofa: None,
        }
    }

    pub(crate) fn query(&self, out: &mut [u8]) -> Option<()> {
        let start = self.next?;
        if out.len() != DEVICE_BYTES {
            return None;
        }
        out.fill(0);
        put(out, 0, start);
        Some(())
    }

    /// Returns true if another DEVICE_INFO page is required. A failed
    /// response cannot advance the cursor or replace a validated descriptor.
    pub(crate) fn more(&mut self, reply: &[u8]) -> Option<bool> {
        let start = self.next?;
        let (found, next) = video::engine_descriptor(reply, start, RM_ENGINE_NVDEC0).ok()?;
        let (found_nvenc, _) = video::engine_descriptor(reply, start, RM_ENGINE_NVENC0).ok()?;
        let (found_ofa, _) = video::engine_descriptor(reply, start, RM_ENGINE_OFA0).ok()?;
        if (self.descriptor.is_some() && found.is_some())
            || (self.nvenc.is_some() && found_nvenc.is_some())
            || (self.ofa.is_some() && found_ofa.is_some())
        {
            return None;
        }
        let descriptor = self.descriptor.or(found);
        if next.is_none() && descriptor.is_none() {
            return None;
        }
        self.descriptor = descriptor;
        self.nvenc = self.nvenc.or(found_nvenc);
        self.ofa = self.ofa.or(found_ofa);
        self.next = next;
        Some(next.is_some())
    }

    /// Resolve a zero-input FALCON_INFO response after the last device page.
    /// Keep the exact firmware size separate from mapping and allocation sizes.
    pub(crate) fn context(&self, falcons: &[u8]) -> Option<Context> {
        if self.next.is_some() {
            return None;
        }
        let size = video::context_bytes(falcons, self.descriptor?).ok()?;
        Some(Context { size })
    }

    /// Resolve all discovered video Falcon context sizes (NVDEC0 required;
    /// NVENC0 and OFA0 optional if absent from the chip's FIFO device table).
    pub(crate) fn contexts(&self, falcons: &[u8]) -> Option<Contexts> {
        let nvdec = self.context(falcons)?;
        let nvenc = match self.nvenc {
            Some(desc) => Some(Context {
                size: video::context_bytes(falcons, desc).ok()?,
            }),
            None => None,
        };
        let ofa = match self.ofa {
            Some(desc) => Some(Context {
                size: video::context_bytes(falcons, desc).ok()?,
            }),
            None => None,
        };
        Some(Contexts {
            nvdec: Some(nvdec),
            nvenc,
            ofa,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Context {
    size: u64,
}

impl Context {
    /// Zero and register the entire contiguous VRAM extent with channel::vram.
    pub(crate) fn backing_bytes(self) -> u64 {
        self.size.next_multiple_of(VRAM_ALIGN)
    }

    /// Map only the pages that cover the required context, in a private range
    /// disjoint from the NVDEC FIFO, fence, GR backing and all GEM mappings.
    pub(crate) fn mapping_bytes(self) -> u64 {
        self.size.next_multiple_of(PAGE)
    }

    /// Exact firmware-reported Falcon context size in bytes.
    pub(crate) fn size(self) -> u64 {
        self.size
    }

    /// Submit on the subdevice *after* allocating the C7B0 object, before
    /// scheduling. NVDEC uses the virtual-address fields, not GR buffer IDs.
    // The shared encoder returns a 560-byte value. Drop its frame before
    // object_control enters the sleeping transport on the probe stack.
    #[inline(never)]
    pub(crate) fn promote(self, client: u32, channel: u32, va: u64, out: &mut [u8]) -> Option<()> {
        if out.len() != PROMOTE_BYTES || client == channel {
            return None;
        }
        out.copy_from_slice(&video::promote(client, channel, 0, va, self.size).ok()?);
        Some(())
    }

    /// Encode NV2080_CTRL_GPU_PROMOTE_CTX_PARAMS for a video Falcon engine
    /// (NVDEC0/NVENC0/OFA0) using the virtual-address fields (matching ce_probe's
    /// verified GA106 NVDEC promotion on an externally-owned VA space).
    #[inline(never)]
    pub(crate) fn promote_icd(
        self,
        engine: u32,
        client: u32,
        channel: u32,
        va: u64,
        out: &mut [u8],
    ) -> Option<()> {
        if out.len() != PROMOTE_BYTES
            || !matches!(engine, NV2080_NVDEC0 | NV2080_NVENC0 | NV2080_OFA0)
            || client == 0
            || channel == 0
            || client == channel
            || va == 0
            || va & (PAGE - 1) != 0
            || va.checked_add(self.mapping_bytes())? > 1 << 40
        {
            return None;
        }
        out.fill(0);
        put(out, 0, engine);
        put(out, 4, client);
        put(out, 12, client);
        put(out, 16, channel);
        out[24..32].copy_from_slice(&va.to_le_bytes());
        out[32..40].copy_from_slice(&self.size.to_le_bytes());
        Some(())
    }
}

/// Allocate the group under the RM device. Reuse rm::context(vaspace)
/// under that group and rm::schedule(true/false) for runlist control.
pub(crate) fn group(vaspace: u32) -> Option<[u8; 28]> {
    let mut p = rm::group(vaspace)?;
    put(&mut p, 12, NV2080_NVDEC0);
    Some(p)
}

/// The instance, USERD, method-save area and FIFO belong solely to NVDEC.
/// The same rm::GET_METHOD_SIZE control is used on the AluminOS video path.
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
    put(&mut p, 136, NV2080_NVDEC0);
    Some(p)
}

/// NV_NVDEC_ALLOCATION_PARAMETERS: struct size, flags, zero-based instance.
pub(crate) fn object() -> [u8; 12] {
    [12, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
}

/// Submit on the subdevice with rm::RUNLISTS.
pub(crate) fn query_nvdec(out: &mut [u8]) -> Option<()> {
    if out.len() != rm::LIST_BYTES {
        return None;
    }
    out.fill(0);
    put(out, 0, NV2080_NVDEC0);
    Some(())
}

/// As on the GR and CE queues, the host PF rings BAR0+0xbb0090 with the
/// actual runlist ID and ChID. Never assume a fixed GA106 runlist number.
pub(crate) fn doorbell(reply: &[u8], chid: u32) -> Option<u32> {
    if reply.len() != rm::LIST_BYTES || get(reply, 0) != NV2080_NVDEC0 || chid >= 4096 {
        return None;
    }
    let stride = rm::LIST_BYTES / 3;
    let pri = get(reply, stride);
    let list = get(reply, 2 * stride);
    (pri != 0 && pri & 0x3ff == 0 && list < 128).then_some((list << 16) | chid)
}

/// Validate the response to rm::GET_CLASS_ENGINE / rm::class_query(handle).
/// The SET_OBJECT engine field is a hardware selector, not the RM type.
pub(crate) fn class_engine(handle: u32, reply: &[u8]) -> Option<u32> {
    if handle == 0
        || reply.len() != 16
        || get(reply, 0) != handle
        || get(reply, 8) != CLASS
        || get(reply, 12) != NV2080_NVDEC0
    {
        return None;
    }
    let operand = get(reply, 4);
    (operand & 0xffff == CLASS && operand >> 16 < 31).then_some(operand)
}

/// Bind subchannel 4 to the RM-returned decoder and issue a C56F WFI
/// release. Use once for the initial idle probe and after each NVK batch.
/// The caller keeps the fence word private and checks both its new nonzero
/// value and the exact GP_GET before changing mappings or command backing.
pub(crate) fn release(operand: u32, fence: u64, value: u32) -> Option<[u32; 8]> {
    if operand & 0xffff != CLASS || value == 0 {
        return None;
    }
    video::release(operand, fence, value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    const DECODER: u32 = 0xc40000b0;
    const CHANNEL: u32 = 0xc400c56f;
    const CLIENT: u32 = 0xc1000001;
    const ENGINE: u32 = 0x5c7b0;
    const DESCRIPTOR: u32 = 0x2345;

    fn falcons(bytes: u32) -> Vec<u8> {
        let mut p = vec![0; FALCON_BYTES];
        put(&mut p, 0, 2);
        put(&mut p, 4, 0x1111);
        put(&mut p, 12, 4096);
        put(&mut p, 16, 1);
        put(&mut p, 24, DESCRIPTOR);
        put(&mut p, 32, bytes);
        put(&mut p, 36, 1);
        p
    }

    fn page(d: &Discovery, start: u32, n: u32, more: bool, found: bool) -> Vec<u8> {
        let mut p = vec![0xa5; DEVICE_BYTES];
        d.query(&mut p).unwrap();
        assert_eq!(get(&p, 0), start);
        assert!(p[4..].iter().all(|v| *v == 0));
        put(&mut p, 4, n);
        p[8] = u8::from(more);
        if found {
            put(&mut p, 12, DESCRIPTOR);
            put(&mut p, 20, 0x1d);
        }
        p
    }

    #[test]
    fn discovery_and_promotion_keep_firmware_size() {
        assert_eq!((DEVICE_INFO, DEVICE_BYTES), (0x20801112, 3340));
        assert_eq!((FALCON_INFO, FALCON_BYTES), (0x208001b0, 1284));
        assert_eq!((PROMOTE_CTX, PROMOTE_BYTES), (0x2080012b, 560));
        let mut d = Discovery::new();
        let f = falcons(0x18004);
        let mut p = page(&d, 0, 32, true, false);
        // Same numeric value as the NV2080 engine but in the RM namespace.
        put(&mut p, 20, 0x13);
        assert_eq!(d.more(&p), Some(true));
        let p = page(&d, 32, 32, true, true);
        assert_eq!(d.more(&p), Some(true));
        assert_eq!(d.context(&f), None);
        let p = page(&d, 64, 5, false, false);
        assert_eq!(d.more(&p), Some(false));
        assert_eq!(d.more(&p), None);
        assert_eq!(d.query(&mut vec![0; DEVICE_BYTES]), None);
        let ctx = d.context(&f).unwrap();
        assert_eq!(ctx.mapping_bytes(), 0x19000);
        assert_eq!(ctx.backing_bytes(), 0x20000);
        let mut out = vec![0xcc; PROMOTE_BYTES];
        ctx.promote(CLIENT, CHANNEL, 0x1_8000_0000, &mut out)
            .unwrap();
        let mut expected = vec![0; PROMOTE_BYTES];
        for (off, v) in [
            (0, 0x13),
            (4, CLIENT),
            (12, CLIENT),
            (16, CHANNEL),
            (24, 0x80000000),
            (28, 1),
            (32, 0x18004),
        ] {
            put(&mut expected, off, v);
        }
        assert_eq!(out, expected);
        for (client, ch, va) in [
            (0, CHANNEL, 4096),
            (CLIENT, CLIENT, 4096),
            (CLIENT, 0, 4096),
            (CLIENT, CHANNEL, 1),
            (CLIENT, CHANNEL, (1 << 40) - 4096),
        ] {
            assert_eq!(ctx.promote(client, ch, va, &mut out), None);
            assert_eq!(out, expected);
        }
        assert_eq!(ctx.promote(CLIENT, CHANNEL, 4096, &mut out[1..]), None);
    }

    #[test]
    fn device_table_rejects_replay_ambiguity_and_missing_decoder() {
        let mut d = Discovery::new();
        assert_eq!(d.query(&mut vec![0; DEVICE_BYTES - 1]), None);
        for (n, more, found) in [(0, true, false), (33, false, true), (2, false, false)] {
            let p = page(&d, 0, n, more, found);
            assert_eq!(d.more(&p), None);
        }
        let mut a = page(&d, 0, 2, true, true);
        put(&mut a, 124, 0x1d);
        assert_eq!(d.more(&a), None);
        put(&mut a, 124, 1);
        assert_eq!(d.more(&a[1..]), None);
        assert_eq!(d.more(&a), Some(true));
        assert_eq!(d.more(&a), None);
        let b = page(&d, 2, 1, false, true);
        assert_eq!(d.more(&b), None);
        assert_eq!(d.context(&falcons(4096)), None);
        let b = page(&d, 2, 1, false, false);
        assert_eq!(d.more(&b), Some(false));
        for (at, bad) in [
            (0, 65),
            (4, DESCRIPTOR),
            (24, 123),
            (32, 0),
            (32, (16 << 20) + 1),
            (36, 0),
            (36, 4),
        ] {
            let mut f = falcons(4096);
            put(&mut f, at, bad);
            assert_eq!(d.context(&f), None);
        }
        assert_eq!(d.context(&falcons(4096)[1..]), None);
        assert_eq!(
            d.context(&falcons(16 << 20)).unwrap().backing_bytes(),
            16 << 20
        );
    }

    #[test]
    fn caller_cannot_loop_beyond_the_last_rm_page() {
        let mut d = Discovery::new();
        for start in (0..224).step_by(32) {
            let p = page(&d, start, 32, true, false);
            assert_eq!(d.more(&p), Some(true));
        }
        let mut p = page(&d, 224, 32, true, true);
        assert_eq!(d.more(&p), None);
        p[8] = 0;
        assert_eq!(d.more(&p), Some(false));
    }

    #[test]
    fn nvdec_instance_zero_has_restricted_channel_and_distinct_engine() {
        let vaspace = 0xc70090f1;
        let mut expected = [0; 28];
        put(&mut expected, 8, vaspace);
        put(&mut expected, 12, 0x13);
        assert_eq!(group(vaspace), Some(expected));
        assert!(group(0).is_none());
        let build = |chid, userd| {
            channel(
                0xc4009067, chid, 0x300000, 0x400000, userd, 0x2000000, 0x4020,
            )
        };
        let p = build(24, 0x401000).unwrap();
        assert_eq!(get(&p, 8), 0x300000);
        assert_eq!(get(&p, 16), 512);
        assert_eq!(get(&p, 20), 0x603080);
        assert_eq!(get(&p, 24), 0xc4009067);
        assert_eq!(get(&p, 136), 0x13);
        assert_eq!(get(&p, 176), 0x401000);
        assert_eq!(get(&p, 224), 0x2000000);
        assert_eq!(get(&p, 232), 0x4020);
        assert_eq!(get(&p, 252), 0x14);
        assert!(build(4096, 0x401000).is_none());
        assert!(build(24, 0x400000).is_none());
        assert_eq!(object(), [12, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn pf_token_validates_runlist_not_the_engine_ordinal() {
        let mut q = vec![0xcc; rm::LIST_BYTES];
        query_nvdec(&mut q).unwrap();
        assert_eq!(q[0], 0x13);
        assert!(q[1..].iter().all(|v| *v == 0));
        assert_eq!(doorbell(&q, 24), None);
        put(&mut q, 336, 0xc00800);
        put(&mut q, 672, 6);
        assert_eq!(doorbell(&q, 24), Some(0x60018));
        assert_eq!(doorbell(&q, 4096), None);
        assert_eq!(doorbell(&q[1..], 24), None);
        assert!(query_nvdec(&mut q[1..]).is_none());
        for (at, bad) in [
            (0, 0x1d),
            (0, 11),
            (336, 0xc00804),
            (336, 0xfffffffb),
            (672, 128),
            (672, u32::MAX),
        ] {
            let mut malformed = q.clone();
            put(&mut malformed, at, bad);
            assert_eq!(doorbell(&malformed, 24), None);
        }
    }

    #[test]
    fn bind_real_c7b0_on_subchannel_four_then_release_with_wfi() {
        let mut reply = rm::class_query(DECODER).unwrap();
        put(&mut reply, 4, ENGINE);
        put(&mut reply, 8, CLASS);
        put(&mut reply, 12, 0x13);
        let operand = class_engine(DECODER, &reply).unwrap();
        let fence = 0x12_34567000;
        let serial = 0xa2000001;
        let stream = release(operand, fence, serial).unwrap();
        assert_eq!(
            stream,
            [0x20018000, ENGINE, 0x20058017, 0x34567000, 0x12, serial, 0, 0x100001]
        );
        let irq = video::completion(operand, fence, serial).unwrap();
        assert_eq!(stream, irq[..8]);
        for (at, bad) in [(0, 0), (4, 0x1fc7b0), (4, 0x5c5b0), (8, 0xc5b0), (12, 0x1d)] {
            let mut p = reply;
            put(&mut p, at, bad);
            assert!(class_engine(DECODER, &p).is_none());
        }
        assert!(class_engine(DECODER, &reply[1..]).is_none());
        assert!(release(operand, fence, 0).is_none());
        assert!(release(0xc5b0, fence, 1).is_none());
        assert!(release(0x1fc7b0, fence, 1).is_none());
        assert!(release(operand, (1 << 40) - 4, 1).is_some());
        for bad in [0, 1, 1 << 40, u64::MAX] {
            assert!(release(operand, bad, 1).is_none());
        }
    }

    #[test]
    fn icd_video_contexts_and_promote_encode_nvdec_nvenc_and_ofa() {
        const NVENC_DESC: u32 = 0x3456;
        const OFA_DESC: u32 = 0x4567;
        let mut d = Discovery::new();
        let mut p = page(&d, 0, 3, false, true);
        put(&mut p, 12 + 104, NVENC_DESC);
        put(&mut p, 12 + 104 + 8, RM_ENGINE_NVENC0);
        put(&mut p, 12 + 2 * 104, OFA_DESC);
        put(&mut p, 12 + 2 * 104 + 8, RM_ENGINE_OFA0);
        assert_eq!(d.more(&p), Some(false));

        let mut f = vec![0; FALCON_BYTES];
        put(&mut f, 0, 3);
        put(&mut f, 4, DESCRIPTOR);
        put(&mut f, 12, 0x3000);
        put(&mut f, 16, 1);
        put(&mut f, 24, NVENC_DESC);
        put(&mut f, 32, 0x2400);
        put(&mut f, 36, 1);
        put(&mut f, 44, OFA_DESC);
        put(&mut f, 52, 0x1000);
        put(&mut f, 56, 1);

        let all = d.contexts(&f).unwrap();
        assert_eq!(all.for_engine(NV2080_NVDEC0).unwrap().size(), 0x3000);
        let enc = all.for_engine(NV2080_NVENC0).unwrap();
        assert_eq!(enc.size(), 0x2400);
        assert_eq!(enc.mapping_bytes(), 0x3000);
        assert_eq!(enc.backing_bytes(), 0x10000);
        assert_eq!(all.for_engine(NV2080_OFA0).unwrap().size(), 0x1000);
        assert_eq!(all.for_engine(1), None);

        let mut out = vec![0xaa; PROMOTE_BYTES];
        enc.promote_icd(NV2080_NVENC0, CLIENT, CHANNEL, 0xfc00000000, &mut out)
            .unwrap();
        assert_eq!(get(&out, 0), NV2080_NVENC0);
        assert_eq!(get(&out, 4), CLIENT);
        assert_eq!(get(&out, 12), CLIENT);
        assert_eq!(get(&out, 16), CHANNEL);
        assert_eq!(u64::from_le_bytes(out[24..32].try_into().unwrap()), 0xfc00000000);
        assert_eq!(u64::from_le_bytes(out[32..40].try_into().unwrap()), 0x2400);
        assert_eq!(get(&out, 40), 0);

        // NVDEC0 promote_icd must match the verified native video::promote wire format.
        let dec = all.for_engine(NV2080_NVDEC0).unwrap();
        let mut a = vec![0; PROMOTE_BYTES];
        let mut b = vec![0; PROMOTE_BYTES];
        dec.promote(CLIENT, CHANNEL, 0xfc00000000, &mut a).unwrap();
        dec.promote_icd(NV2080_NVDEC0, CLIENT, CHANNEL, 0xfc00000000, &mut b)
            .unwrap();
        assert_eq!(a, b);

        assert!(enc
            .promote_icd(1, CLIENT, CHANNEL, 0xfc00000000, &mut out)
            .is_none());
        assert!(enc
            .promote_icd(NV2080_NVENC0, CLIENT, CHANNEL, 0xfc00000001, &mut out)
            .is_none());
    }
}
