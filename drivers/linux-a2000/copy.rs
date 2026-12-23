// SPDX-License-Identifier: GPL-2.0
//! Virtual-address copy on an RM-owned GA106 channel.
//!
//! R570.144 g_gpu_class_list.c selects AMPERE_CHANNEL_GPFIFO_A and
//! AMPERE_DMA_COPY_B for GA106. AMPERE_DMA_COPY_A (C6B5) belongs to GA100.
//! Field definitions are in class/clc56f.h and class/clc7b5.h.
//!
//! The submitter must pin the mappings, exclude aliases of the command,
//! ring and data buffers, and publish the stream before advancing GP_PUT.
//! Retain the mappings through both semaphore completion and FIFO retirement.
#![forbid(unsafe_code)]

/// Offset of the first 16-byte sector of a 64-byte row in a GA106 GOB.
/// The other three sectors start 32, 256, and 288 bytes later.
#[inline]
pub(crate) fn gob_row(pitch: u32, x: u32, y: u32, log: u8) -> Option<usize> {
    if log > 5 || pitch % 64 != 0 || x % 64 != 0 || x >= pitch {
        return None;
    }
    let rows = 8usize << log;
    let y = y as usize;
    let band = (y & !(rows - 1)).checked_mul(pitch as usize)?;
    let tile = x as usize * rows + (y % rows) / 8 * 512;
    band.checked_add(tile + ((y & 6) << 5) + ((y & 1) << 4))
}

#[cfg(test)]
#[test]
fn tiled_sectors_cover_each_byte_exactly_once() {
    for log in 0..=5 {
        let rows = 16 << log;
        let mut visited = [false; 512 * 3 * 64 / 16];
        for y in 0..rows {
            for x in [0, 64, 128] {
                let base = gob_row(192, x, y, log).unwrap();
                for extra in [0, 32, 256, 288] {
                    let i = (base + extra) / 16;
                    assert!(i < rows as usize * 12 && !visited[i]);
                    visited[i] = true;
                }
            }
        }
        assert!(visited[..rows as usize * 12].iter().all(|v| *v));
    }
    assert_eq!(gob_row(192, 64, 8, 1), Some(1536));
    assert_eq!(gob_row(192, 0, 16, 1), Some(3072));
    assert_eq!(gob_row(192, 0, 7, 0), Some(208));
    assert_eq!(gob_row(192, 0, 7, 6), None);
}

pub(crate) const GPFIFO_CLASS: u32 = 0xc56f;
pub(crate) const COPY_CLASS: u32 = 0xc7b5;

const PUSH_LIMIT: u64 = 1 << 40;
const DATA_LIMIT: u64 = 1 << 49;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    Class,
    Length,
    Address,
    Overlap,
}

/// C56F main-level unconditional fetch with SYNC_PROCEED. The length field
/// holds dwords. The caller must additionally check the backing object's size.
pub(crate) fn entry(push_va: u64, words: usize) -> Result<[u32; 2], Error> {
    if words == 0 || words >= 1 << 21 {
        return Err(Error::Length);
    }
    if push_va == 0 || push_va & 3 != 0 || push_va > PUSH_LIMIT - 4 * words as u64 {
        return Err(Error::Address);
    }
    Ok([
        push_va as u32,
        (push_va >> 32) as u32 | (words as u32) << 10,
    ])
}

// C56F incrementing methods on subchannel zero. All methods below are
// byte offsets and all payload lengths are compile-time constants.
const fn packet(method: u32, count: u32) -> u32 {
    (1 << 29) | (count << 16) | (method >> 2)
}

fn check_ranges(
    class_engine: u32,
    src: u64,
    src_bytes: u64,
    dst: u64,
    dst_bytes: u64,
    fence: u64,
) -> Result<(), Error> {
    // SET_OBJECT reserves engine 31 for software methods.
    if class_engine & 0xffff != COPY_CLASS || class_engine >> 16 >= 31 {
        return Err(Error::Class);
    }
    if src_bytes == 0 || dst_bytes == 0 {
        return Err(Error::Length);
    }
    if src == 0
        || dst == 0
        || fence == 0
        || fence & 3 != 0
        || src
            .checked_add(src_bytes)
            .is_none_or(|end| end > DATA_LIMIT)
        || dst
            .checked_add(dst_bytes)
            .is_none_or(|end| end > DATA_LIMIT)
        || fence > DATA_LIMIT - 4
    {
        return Err(Error::Address);
    }
    let hits_fence = |start, bytes| start < fence + 4 && fence < start + bytes;
    if (src < dst + dst_bytes && dst < src + src_bytes)
        || hits_fence(src, src_bytes)
        || hits_fence(dst, dst_bytes)
    {
        return Err(Error::Overlap);
    }
    Ok(())
}

/// Bind the RM-provided classEngineID (NV906F_CTRL_GET_CLASS_ENGINEID),
/// copy one row of bytes and release a system-visible 32-bit semaphore.
/// Initialize the semaphore to a different value before submission. No IRQ
/// is requested, so a first-use test can poll with a bounded timeout.
pub(crate) fn linear(
    class_engine: u32,
    src: u64,
    dst: u64,
    bytes: u32,
    fence: u64,
    value: u32,
) -> Result<[u32; 17], Error> {
    let size = u64::from(bytes);
    check_ranges(class_engine, src, size, dst, size, fence)?;

    // LAUNCH_DMA: non-pipelined transfer, SYS flush, release one word,
    // pitch-to-pitch, explicit line count. Both address types are virtual.
    const LAUNCH: u32 = 2 | (1 << 2) | (1 << 3) | (1 << 7) | (1 << 8) | (1 << 9);
    Ok([
        packet(0x000, 1),
        class_engine,
        packet(0x400, 8),
        (src >> 32) as u32,
        src as u32,
        (dst >> 32) as u32,
        dst as u32,
        bytes,
        bytes,
        bytes,
        1,
        packet(0x240, 3),
        (fence >> 32) as u32,
        fence as u32,
        value,
        packet(0x300, 1),
        LAUNCH,
    ])
}

const BLOCK: u32 = 64;
pub(crate) const FRAME_BYTES: u64 = 16 << 20;
pub(crate) type Pixels = [u32; (BLOCK / 4) as usize];

/// One 32-bit block-linear surface copied to a pitch-linear scanout pin.
/// Width is in pixels, both pitches are in bytes.
pub(crate) struct ScanoutCopy {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) src_pitch: u32,
    pub(crate) log: u8,
    pub(crate) dst_pitch: u32,
}

impl ScanoutCopy {
    pub(crate) fn encode(
        self,
        class_engine: u32,
        src: u64,
        src_size: u64,
        dst: u64,
        fence: u64,
        value: u32,
    ) -> Result<([u32; 24], u32), Error> {
        let line = self.width.checked_mul(4).ok_or(Error::Length)?;
        let dst_bytes = u64::from(self.dst_pitch) * u64::from(self.height);
        if self.log > 5
            || line == 0
            || line > self.src_pitch.min(self.dst_pitch)
            || (self.src_pitch | self.dst_pitch) % BLOCK != 0
            || self.height == 0
            || dst_bytes > FRAME_BYTES
        {
            return Err(Error::Length);
        }
        // The last partial band still occupies a full stack of 64x8 GOBs.
        let rows = 8u64 << self.log;
        let padded = u64::from(self.height).next_multiple_of(rows);
        let src_bytes = u64::from(self.src_pitch) * padded;
        if src_bytes > src_size {
            return Err(Error::Length);
        }
        check_ranges(class_engine, src, src_bytes, dst, dst_bytes, fence)?;

        // C7B5, no component remap. SRC_WIDTH and LINE_LENGTH_IN count
        // bytes. PITCH_IN is unused for a block-linear source.
        const LAUNCH: u32 = 2 | (1 << 2) | (1 << 3) | (1 << 8) | (1 << 9);
        let push = [
            packet(0x000, 1),
            class_engine,
            packet(0x728, 6),
            0x1000 | (u32::from(self.log) << 4),
            self.src_pitch,
            self.height,
            1,
            0,
            0,
            packet(0x400, 8),
            (src >> 32) as u32,
            src as u32,
            (dst >> 32) as u32,
            dst as u32,
            0,
            self.dst_pitch,
            line,
            self.height,
            packet(0x240, 3),
            (fence >> 32) as u32,
            fence as u32,
            value,
            packet(0x300, 1),
            LAUNCH,
        ];
        Ok((push, line * self.height))
    }
}

/// A single copy in a pair of identically pitched buffers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Transfer {
    offset: u32,
    pitch: u32,
    width: u32,
    rows: u32,
}

impl Transfer {
    pub(crate) fn linear(bytes: u32) -> Self {
        Self {
            offset: 0,
            pitch: bytes,
            width: bytes,
            rows: 1,
        }
    }

    pub(crate) fn bytes(self) -> u32 {
        self.width * self.rows
    }

    /// Byte offset immediately following the last copied row.
    pub(crate) fn end(self) -> u32 {
        self.offset + (self.rows - 1) * self.pitch + self.width
    }

    pub(crate) fn encode(
        self,
        class: u32,
        src: u64,
        dst: u64,
        fence: u64,
        value: u32,
    ) -> Result<[u32; 17], Error> {
        // Both constructors bound the entire extent to u32. Validate the
        // envelope including row gaps before selecting multiline pitch.
        let start = u64::from(self.offset);
        let mut push = linear(
            class,
            src.checked_add(start).ok_or(Error::Address)?,
            dst.checked_add(start).ok_or(Error::Address)?,
            self.end() - self.offset,
            fence,
            value,
        )?;
        if self.width < self.pitch {
            push[7..11].copy_from_slice(&[self.pitch, self.pitch, self.width, self.rows]);
        }
        Ok(push)
    }
}

#[derive(Default, Clone, Copy)]
struct Rect {
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
}

impl Rect {
    fn include(&mut self, r: Self) {
        if self.bottom == 0 {
            *self = r;
        } else if r.bottom != 0 {
            self.left = self.left.min(r.left);
            self.top = self.top.min(r.top);
            self.right = self.right.max(r.right);
            self.bottom = self.bottom.max(r.bottom);
        }
    }
}

/// STAGE holds the most recent full image. The back pin holds the image
/// before that. Carry exactly one delta across flips, never the union.
#[derive(Default, Clone, Copy)]
pub(crate) struct Damage {
    last: Option<(u32, u32, u32)>,
    previous: Rect,
}

impl Damage {
    /// Replace each 64-byte block in STAGE with a single snapshot of the
    /// corresponding input, returning whether it changed. All offsets are
    /// bytes. The caller publishes this history only after DMA completion.
    pub(crate) fn stage<E>(
        &mut self,
        pitch: u32,
        height: u32,
        index: u32,
        invalid: E,
        mut replace: impl FnMut(u32, u32, u32) -> Result<bool, E>,
    ) -> Result<Transfer, E> {
        if pitch == 0
            || pitch % BLOCK != 0
            || height == 0
            || index > 1
            || u64::from(pitch) * u64::from(height) > FRAME_BYTES
        {
            return Err(invalid);
        }
        let valid = self.last.take() == Some((pitch, height, 1 - index));
        let full = Rect {
            left: 0,
            top: 0,
            right: pitch,
            bottom: height,
        };
        let mut delta = if valid { Rect::default() } else { full };
        for y in 0..height {
            for x in (0..pitch).step_by(BLOCK as usize) {
                if replace(x, y, y * pitch + x)? {
                    delta.include(Rect {
                        left: x,
                        top: y,
                        right: x + BLOCK,
                        bottom: y + 1,
                    });
                }
            }
        }
        let mut needed = delta;
        if valid {
            needed.include(self.previous);
        }
        self.previous = delta;
        self.last = Some((pitch, height, index));
        // Even an identical frame goes through COPY2, semaphore, PRAMIN
        // and C67E retirement, preserving the existing flip contract.
        if needed.bottom == 0 {
            needed = Rect {
                left: pitch - BLOCK,
                top: height - 1,
                right: pitch,
                bottom: height,
            };
        }
        Ok(Transfer {
            offset: needed.top * pitch + needed.left,
            pitch,
            width: needed.right - needed.left,
            rows: needed.bottom - needed.top,
        })
    }
}

// Only host tests load the native AluminOS reference implementation.
#[cfg(test)]
#[rustfmt::skip]
#[allow(dead_code)]
#[path = "../../kernel/src/nvidia/nvidia_ce.rs"]
mod aluminos;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanout_detiles_a_padded_surface_without_copying_padding() {
        let surface = ScanoutCopy {
            width: 1280,
            height: 720,
            src_pitch: 5376,
            log: 4,
            dst_pitch: 5184,
        };
        let (words, bytes) = surface
            .encode(
                0x0005_c7b5,
                1 << 32,
                5376 * 768,
                0x0240_0000,
                0x1_0000_2000_0004,
                77,
            )
            .unwrap();
        assert_eq!(bytes, 1280 * 720 * 4);
        assert_eq!(
            words,
            [
                0x2001_0000,
                0x0005_c7b5,
                0x2006_01ca,
                0x1040,
                5376,
                720,
                1,
                0,
                0,
                0x2008_0100,
                1,
                0,
                0,
                0x0240_0000,
                0,
                5184,
                5120,
                720,
                0x2003_0090,
                0x1_0000,
                0x2000_0004,
                77,
                0x2001_00c0,
                0x30e,
            ]
        );
        assert_eq!(entry(4096, words.len()), Ok([4096, 24 << 10]));
    }

    #[test]
    fn scanout_checks_whole_gob_bands_and_scanout_pin() {
        let encode = |width, height, src_pitch, log, dst_pitch, size, dst, fence| {
            ScanoutCopy {
                width,
                height,
                src_pitch,
                log,
                dst_pitch,
            }
            .encode(COPY_CLASS, 0x10000, size, dst, fence, 1)
        };
        for log in 0..=5 {
            let size = 512 << log;
            let one = |len, dst, fence| encode(1, 1, 64, log, 64, len, dst, fence);
            assert_eq!(one(size - 1, 0x20000, 4), Err(Error::Length));
            assert_eq!(one(size, 0x10000 + size - 4, 4), Err(Error::Overlap));
            assert_eq!(one(size, 0x20000, 0x10000 + size - 4), Err(Error::Overlap));
            assert_eq!(one(size, 0x20000, 0x20000 + 60), Err(Error::Overlap));
            let (words, bytes) = one(size, 0x10000 + size, 4).unwrap();
            assert_eq!((words[3], bytes), (0x1000 | u32::from(log) << 4, 4));
        }
        for dims in [
            (0, 1, 64, 0, 64),
            (1, 0, 64, 0, 64),
            (1, 1, 64, 6, 64),
            (1, 1, 68, 0, 64),
            (1, 1, 64, 0, 68),
            (17, 1, 64, 0, 128),
            (17, 1, 128, 0, 64),
            (2048, 2049, 8192, 0, 8192),
            (u32::MAX, 1, 64, 0, 64),
            (1, u32::MAX, u32::MAX - 63, 5, 64),
        ] {
            let (w, h, p, log, dst) = dims;
            assert_eq!(
                encode(w, h, p, log, dst, u64::MAX, 1 << 32, 4),
                Err(Error::Length)
            );
        }
    }

    #[test]
    fn ga106_packet_and_signal() {
        assert_eq!(GPFIFO_CLASS, 0xc56f);
        assert_eq!(COPY_CLASS, 0xc7b5);
        let stream = linear(
            0x0005_c7b5,
            0x0001_ffff_0010_0000,
            0x0000_00ab_2100_0000,
            4096,
            0x0000_4567_0040_0004,
            0xa200_0001,
        )
        .unwrap();
        assert_eq!(
            stream,
            [
                0x2001_0000,
                0x0005_c7b5,
                0x2008_0100,
                0x1ffff,
                0x0010_0000,
                0xab,
                0x2100_0000,
                4096,
                4096,
                4096,
                1,
                0x2003_0090,
                0x4567,
                0x0040_0004,
                0xa200_0001,
                0x2001_00c0,
                0x38e,
            ]
        );
        assert_eq!(
            entry(PUSH_LIMIT - 68, stream.len()),
            Ok([0xffff_ffbc, 0x44ff])
        );
    }

    #[test]
    fn matches_native_ce_for_virtual_copies() {
        for engine in [0, 1, 4, 30] {
            let binding = COPY_CLASS | engine << 16;
            for bytes in [1, 63, 4096, aluminos::BYTES as u32] {
                for (src, dst) in [
                    (aluminos::INPUT, aluminos::VRAM),
                    (aluminos::VRAM, aluminos::OUTPUT),
                ] {
                    let rect = aluminos::CopyRect {
                        source: src,
                        destination: dst,
                        source_pitch: bytes,
                        destination_pitch: bytes,
                        row_bytes: bytes,
                        rows: 1,
                    };
                    let signal = aluminos::Fence {
                        address: aluminos::FENCE,
                        value: aluminos::FENCE_VALUE,
                        interrupt: false,
                    };
                    let actual = Transfer::linear(bytes)
                        .encode(binding, src, dst, signal.address, signal.value)
                        .unwrap();
                    assert_eq!(
                        actual,
                        aluminos::copy_rect(binding, rect, Some(signal)).unwrap()
                    );
                }
            }
        }
        for words in [1, 17, 32, 1024] {
            for va in [aluminos::PUSH, 1 << 32, PUSH_LIMIT - 4096] {
                assert_eq!(
                    entry(va, words).unwrap(),
                    aluminos::entry(va, words).unwrap()
                );
            }
        }
    }

    #[test]
    fn check_fifo_field_width_and_entire_fetch() {
        assert_eq!(entry(4, (1 << 21) - 1), Ok([4, 0x7fff_fc00]));
        for words in [0, 1 << 21, usize::MAX] {
            assert_eq!(entry(4, words), Err(Error::Length));
        }
        for va in [0, 1, 6, PUSH_LIMIT - 64, PUSH_LIMIT, u64::MAX - 3] {
            assert_eq!(entry(va, 17), Err(Error::Address));
        }
    }

    #[test]
    fn reject_other_classes_and_reserved_engines() {
        for binding in [0xc6b5, 0xc797, 0x001f_c7b5, 0x0020_c7b5, 0xffff_c7b5] {
            assert_eq!(linear(binding, 4, 8, 4, 12, 1), Err(Error::Class));
        }
    }

    #[test]
    fn check_virtual_extents_and_fence_word() {
        let copy = |s, d, n, f| linear(COPY_CLASS, s, d, n, f, 1);
        assert!(copy(4, 8, 4, 12).is_ok());
        assert!(copy(12, 8, 4, 4).is_ok());
        assert!(copy(DATA_LIMIT - 8, 8, 4, DATA_LIMIT - 4).is_ok());
        assert!(copy(4, DATA_LIMIT - 4, 4, 8).is_ok());
        assert_eq!(copy(4, 8, 0, 12), Err(Error::Length));
        for start in [0, DATA_LIMIT - 3, DATA_LIMIT, u64::MAX] {
            assert_eq!(copy(start, 8, 4, 12), Err(Error::Address));
            assert_eq!(copy(4, start, 4, 12), Err(Error::Address));
            assert_eq!(copy(4, 8, 4, start), Err(Error::Address));
        }
        for (src, dst, fence) in [
            (4, 4, 12),
            (4, 7, 12),
            (7, 4, 12),
            (6, 12, 4),
            (4, 10, 12),
            (4, 8, 8),
            (4, 8, 4),
        ] {
            assert_eq!(copy(src, dst, 4, fence), Err(Error::Overlap));
        }
        assert_eq!(copy(4, 8, 4, 13), Err(Error::Address));
    }

    #[test]
    fn scanout_damage_replays_both_pins_and_preserves_every_pixel() {
        assert_eq!(core::mem::size_of::<Pixels>() as u32, BLOCK);
        const PITCH: u32 = 512;
        const H: u32 = 16;
        const BYTES: usize = (PITCH * H) as usize;
        let mut src = [0u8; BYTES];
        let mut stage = [0u8; BYTES];
        let mut pins = [[0xee; BYTES], [0xdd; BYTES]];
        let mut damage = Damage::default();
        for n in 0..800usize {
            let index = n % 2;
            match n {
                2 => src[257] = 1,
                3 => src[3 * PITCH as usize + 144] = 2,
                4 | 5 => (),
                6.. => src[n * 2141 % BYTES] ^= n as u8,
                _ => (),
            }
            let work = damage
                .stage(PITCH, H, index as u32, (), |_, _, at| {
                    let r = at as usize..at as usize + 64;
                    let changed = stage[r.clone()] != src[r.clone()];
                    if changed {
                        stage[r.clone()].copy_from_slice(&src[r]);
                    }
                    Ok(changed)
                })
                .unwrap();
            match n {
                0 | 1 => assert_eq!(work.bytes(), BYTES as u32),
                2 | 4 | 5 => assert_eq!(work.bytes(), 64),
                3 => assert_eq!(work.bytes(), 192 * 4),
                _ => (),
            }
            let push = work
                .encode(COPY_CLASS, 0x400000, 0x1400000, 0x200000, 33)
                .unwrap();
            let rect = aluminos::CopyRect {
                source: 0x400000 + u64::from(work.offset),
                destination: 0x1400000 + u64::from(work.offset),
                source_pitch: push[7],
                destination_pitch: push[8],
                row_bytes: push[9],
                rows: push[10],
            };
            let signal = aluminos::Fence {
                address: 0x200000,
                value: 33,
                interrupt: false,
            };
            assert_eq!(
                push,
                aluminos::copy_rect(COPY_CLASS, rect, Some(signal)).unwrap()
            );
            for row in 0..push[10] {
                let at = (push[6] - 0x1400000 + row * push[8]) as usize;
                let range = at..at + push[9] as usize;
                pins[index][range.clone()].copy_from_slice(&stage[range]);
            }
            let tail = work.end() as usize - 8;
            assert_eq!(&pins[index][tail..tail + 8], &stage[tail..tail + 8]);
            assert_eq!(&pins[index][..], &src[..]);
        }
    }

    #[test]
    fn scanout_bounds_and_history_reset() {
        let mut d = Damage::default();
        for (p, h, i) in [
            (0, 1, 1),
            (32, 1, 1),
            (64, 0, 1),
            (64, 1, 2),
            (8192, 2049, 0),
            (u32::MAX - 63, u32::MAX, 0),
        ] {
            assert!(d.stage(p, h, i, (), |_, _, _| unreachable!()).is_err());
        }
        for (p, h, i) in [(1024, 8, 0), (64, 8, 1), (64, 8, 0), (64, 8, 0), (64, 8, 1)] {
            assert_eq!(
                d.stage(p, h, i, (), |_, _, _| Ok(false)).unwrap().bytes(),
                p * h
            );
        }
        assert!(d.stage(64, 8, 0, (), |_, _, _| Err(())).is_err());
        assert_eq!(
            d.stage(64, 8, 0, (), |_, _, _| Ok(false)).unwrap().bytes(),
            512
        );
        let pitched = Transfer {
            offset: 64,
            pitch: 512,
            width: 64,
            rows: 2,
        };
        assert_eq!(
            pitched.encode(COPY_CLASS, u64::MAX, 4096, 8, 1),
            Err(Error::Address)
        );
        assert_eq!(
            pitched.encode(COPY_CLASS, DATA_LIMIT - 512, 4096, 8, 1),
            Err(Error::Address)
        );
        assert_eq!(
            pitched.encode(COPY_CLASS, 1024, 1536, 8, 1),
            Err(Error::Overlap)
        );
        assert_eq!(
            pitched.encode(COPY_CLASS, 1024, 4096, 1600, 1),
            Err(Error::Overlap)
        );
    }
}
