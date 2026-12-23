// SPDX-License-Identifier: MIT
//! Decode Mesa b492b11e's transfer-only NVK push buffers into linear copies.
//! The caller resolves both VA ranges to distinct live GEM objects and runs
//! each GEM_COPY synchronously in order. Only then are the waits redundant.
#![forbid(unsafe_code)]

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Copy {
    pub src: u64,
    pub dst: u64,
    pub bytes: u32,
}

// C56F headers on NVK's copy subchannel 4. Match the entire word, including
// opcode, subchannel, reserved bits and exact payload count or immediate.
const ADDRESSES: u32 = 0x2004_8100; // OFFSET_IN_UPPER through OFFSET_OUT_LOWER
const RECTANGLE: u32 = 0x2008_8100; // OFFSET_IN_UPPER through LINE_COUNT
const REMAP: u32 = 0x2001_81c2; // SET_REMAP_COMPONENTS
const IDENTITY_32: u32 = 0x0003_3210; // X,Y,Z,W selectors, one 4-byte component
const EXTENT: u32 = 0x2002_8106; // LINE_LENGTH_IN, LINE_COUNT
const LAUNCH: u32 = 0x2001_80c0;
const LAUNCH_IMMEDIATE: u32 = 0x8000_80c0;
const REFERENCE_ZERO: u32 = 0x8000_8014;
const DMA_NOP: u32 = 0;
const FIFO_NOP_ZERO: u32 = 0x8000_8002;
const COPY_NOP_ZERO: u32 = 0x8000_8040;

// NV90B5 LAUNCH_DMA. All forms flush to system memory and use pitch layout.
const LINEAR: u32 = 0x385; // pipelined, explicit single row
const UPLOAD: u32 = 0x186; // non-pipelined, no remap, implicit single row
const IMAGE: u32 = LINEAR | (1 << 10); // enable component remapping
const WAIT: u32 = 0x586; // non-pipelined, remap, no rows
const VA_END: u64 = 1 << 49; // GA106 C7B5 data address width
const MAX_COPY: u32 = 128 << 10; // GEM_COPY limit

// Bound both the amount of image data and the expansion into individual
// synchronous ioctls, including many small padded rectangles in one push.
const MAX_IMAGE_BYTES: u32 = 16 << 20;
const MAX_IMAGE_COPIES: u32 = 4096;

fn address(words: &[u32], i: usize) -> Result<u64, usize> {
    let high = u64::from(words[i]);
    if high >= VA_END >> 32 {
        return Err(i);
    }
    let va = (high << 32) | u64::from(words[i + 1]);
    if va == 0 || va & 3 != 0 {
        return Err(i + 1);
    }
    Ok(va)
}

struct ImageBudget {
    bytes: u32,
    copies: u32,
}

fn rectangle(
    words: &[u32],
    i: usize,
    copies: &mut Vec<Copy>,
    budget: &mut ImageBudget,
) -> Result<(), usize> {
    if *words.get(i + 1).ok_or(i)? != IDENTITY_32 {
        return Err(i + 1);
    }
    if *words.get(i + 2).ok_or(i)? != RECTANGLE {
        return Err(i + 2);
    }
    if words.len() - i < 11 {
        return Err(i);
    }
    let src = address(words, i + 3)?;
    let dst = address(words, i + 5)?;
    let src_pitch = words[i + 7];
    let dst_pitch = words[i + 8];
    for j in [i + 7, i + 8] {
        if words[j] & 3 != 0 || !(4..=MAX_COPY).contains(&words[j]) {
            return Err(j);
        }
    }
    // With remapping enabled, LINE_LENGTH_IN counts pixels, pitches count bytes.
    let row = words[i + 9].checked_mul(4).ok_or(i + 9)?;
    if row == 0 || row > src_pitch.min(dst_pitch) {
        return Err(i + 9);
    }
    let rows = words[i + 10];
    if rows == 0 {
        return Err(i + 10);
    }
    let span = |pitch| u64::from(rows - 1) * u64::from(pitch) + u64::from(row);
    let src_len = span(src_pitch);
    let dst_len = span(dst_pitch);
    if src_len.max(dst_len) > u64::from(MAX_IMAGE_BYTES)
        || src + src_len > VA_END
        || dst + dst_len > VA_END
        || (src < dst + dst_len && dst < src + src_len)
    {
        return Err(i + 10);
    }

    // Both spans bound row * rows. Only a pair of tight pitches permits
    // crossing a row boundary without reading or overwriting padding.
    let total = row * rows;
    let (chunk, src_step, dst_step) = if src_pitch == row && dst_pitch == row {
        (MAX_COPY, MAX_COPY, MAX_COPY)
    } else {
        (row, src_pitch, dst_pitch)
    };
    let count = total.div_ceil(chunk);
    budget.bytes = budget.bytes.checked_sub(total).ok_or(i + 10)?;
    budget.copies = budget.copies.checked_sub(count).ok_or(i + 10)?;
    for n in 0..count {
        copies.push(Copy {
            src: src + u64::from(n * src_step),
            dst: dst + u64::from(n * dst_step),
            bytes: chunk.min(total - n * chunk),
        });
    }
    Ok(())
}

/// Return the first unsupported word's index. An incomplete sequence at EOF
/// reports its starting header. Decode the whole stream before issuing any IO.
pub(crate) fn decode(words: &[u32]) -> Result<Vec<Copy>, usize> {
    let mut copies = Vec::new();
    let mut budget = ImageBudget {
        bytes: MAX_IMAGE_BYTES,
        copies: MAX_IMAGE_COPIES,
    };
    let mut i = 0;
    while let Some(&header) = words.get(i) {
        let start = i;
        let flags = match header {
            DMA_NOP | FIFO_NOP_ZERO | COPY_NOP_ZERO | REFERENCE_ZERO => {
                i += 1;
                continue;
            }
            ADDRESSES | RECTANGLE => {
                // NVK uses its internal COPY queue to upload shaders when
                // BAR1 is smaller than VRAM. Its unremapped packet specifies
                // both byte pitches before the length, unlike CmdCopyBuffer.
                let upload = header == RECTANGLE;
                let length = i + if upload { 7 } else { 6 };
                if words.len() - i < 5 || (upload && words.len() <= length + 1) {
                    return Err(start);
                }
                let src = address(words, i + 1)?;
                let dst = address(words, i + 3)?;
                if !upload && *words.get(i + 5).ok_or(start)? != EXTENT {
                    return Err(i + 5);
                }
                let bytes = *words.get(length).ok_or(start)?;
                if upload && words[i + 5..i + 7] != [bytes, bytes] {
                    return Err(start);
                }
                let size = u64::from(bytes);
                if !(4..=MAX_COPY).contains(&bytes)
                    || bytes & 3 != 0
                    || src.max(dst) > VA_END - size
                    || src.abs_diff(dst) < size
                {
                    return Err(length);
                }
                if *words.get(length + 1).ok_or(start)? != 1 {
                    return Err(length + 1);
                }
                copies.push(Copy { src, dst, bytes });
                i = length + 2;
                if upload {
                    UPLOAD
                } else {
                    LINEAR
                }
            }
            REMAP => {
                rectangle(words, i, &mut copies, &mut budget)?;
                i += 11;
                IMAGE
            }
            EXTENT => {
                // nvk_cmd_flush_wait_dep on a transfer-only queue issues a
                // dedicated zero-size wait. It cannot inherit any addresses.
                for j in [i + 1, i + 2] {
                    if *words.get(j).ok_or(start)? != 0 {
                        return Err(j);
                    }
                }
                i += 3;
                WAIT
            }
            _ => return Err(i),
        };
        // P_IMMD may also produce an incrementing packet with one data word.
        match *words.get(i).ok_or(start)? {
            word if word == LAUNCH_IMMEDIATE | (flags << 16) => i += 1,
            LAUNCH => {
                if *words.get(i + 1).ok_or(i)? != flags {
                    return Err(i + 1);
                }
                i += 2;
            }
            _ => return Err(i),
        }
    }
    Ok(copies)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SINGLE: [u32; 9] = [
        0x2004_8100,
        0x43,
        0x0010_0004,
        0xa2,
        0x0000_0ffc,
        0x2002_8106,
        131072,
        1,
        0x8385_80c0,
    ];
    const BARRIER: [u32; 4] = [0x2002_8106, 0, 0, 0x8586_80c0];
    const SHADER: [u32; 10] = [
        0x2008_8100,
        1,
        0x1ffc,
        2,
        0x100,
        768,
        768,
        768,
        1,
        0x8186_80c0,
    ];
    const XRGB: [u32; 12] = [
        0x2001_81c2,
        0x0003_3210,
        0x2008_8100,
        1,
        0xffff_f000,
        3,
        0x1004,
        2560,
        2560,
        640,
        384,
        0x8785_80c0,
    ];

    #[test]
    fn shader_upload_on_small_bar() {
        let expected = Copy {
            src: 0x1_0000_1ffc,
            dst: 0x2_0000_0100,
            bytes: 768,
        };
        assert_eq!(decode(&SHADER), Ok(vec![expected]));
        let mut words = SHADER[..9].to_vec();
        words.extend([0x2001_80c0, 0x186]);
        words.extend(SHADER);
        assert_eq!(decode(&words), Ok(vec![expected, expected]));
        for i in [5, 6, 7, 8] {
            let mut bad = SHADER;
            bad[i] += 4;
            assert!(decode(&bad).is_err());
        }
        for n in [0, 2, 131076, u32::MAX] {
            let mut bad = SHADER;
            bad[5..8].fill(n);
            assert_eq!(decode(&bad), Err(7));
        }
    }

    #[test]
    fn tight_xrgb_crosses_rows_and_low_address_wrap() {
        let mut words = XRGB[..11].to_vec();
        words.extend([0x2001_80c0, 0x785]);
        words.extend(BARRIER);
        let copies = decode(&words).unwrap();
        assert_eq!(decode(&XRGB), Ok(copies.clone()));
        assert_eq!(copies.len(), 8);
        for (i, copy) in copies.iter().enumerate() {
            let offset = i as u64 * 131072;
            assert_eq!(copy.src, 0x1_ffff_f000 + offset);
            assert_eq!(copy.dst, 0x3_0000_1004 + offset);
            assert_eq!(copy.bytes, if i < 7 { 131072 } else { 65536 });
        }
    }

    #[test]
    fn padded_image_preserves_each_gap() {
        for (input, output) in [(2560, 2816), (2688, 2560), (2688, 2816)] {
            let mut words = XRGB;
            words[7..9].copy_from_slice(&[input, output]);
            let copies = decode(&words).unwrap();
            assert_eq!(copies.len(), 384);
            for (y, copy) in copies.iter().enumerate() {
                assert_eq!(copy.src, 0x1_ffff_f000 + y as u64 * u64::from(input));
                assert_eq!(copy.dst, 0x3_0000_1004 + y as u64 * u64::from(output));
                assert_eq!(copy.bytes, 2560);
            }
        }
    }

    #[test]
    fn reject_invalid_image_geometry_and_ranges() {
        for (i, value, at) in [
            (3, 0x20000, 3),
            (4, 1, 4),
            (5, 0x20000, 5),
            (6, 2, 6),
            (7, 0, 7),
            (8, 2561, 8),
            (7, 2556, 9),
            (8, 2556, 9),
            (7, 131076, 7),
            (9, 0, 9),
            (9, 641, 9),
            (9, 0x4000_0001, 9),
            (10, 0, 10),
            (10, u32::MAX, 10),
            (3, 0x1ffff, 10),
            (5, 2, 10),
            (11, 0x8385_80c0, 11),
        ] {
            let mut words = XRGB;
            words[i] = value;
            assert_eq!(decode(&words), Err(at), "word {i} value {value}");
        }
        assert_eq!(decode(&XRGB[2..]), Err(0));
    }

    #[test]
    fn bound_image_expansion_across_a_push() {
        let mut words = XRGB;
        // A 16 MiB image at the limit of one push.
        words[7..11].copy_from_slice(&[16384, 16384, 4096, 1024]);
        assert_eq!(decode(&words).unwrap().len(), 128);
        assert_eq!(decode(&words.repeat(2)), Err(12 + 10));
        // A tall padded image hits the ioctl limit before the byte limit.
        words[7..11].copy_from_slice(&[8, 4, 1, 4096]);
        assert_eq!(decode(&words).unwrap().len(), 4096);
        assert_eq!(decode(&words.repeat(2)), Err(12 + 10));
    }

    #[test]
    fn ordered_copies_and_transfer_waits() {
        let mut words = SINGLE.to_vec();
        words.extend(BARRIER);
        words.extend([0x8000_8014, 0, 0x8000_8002, 0x8000_8040]);
        words.extend([
            0x2004_8100,
            0xa2,
            0xffc,
            0x1ffff,
            0xffff_fffc,
            0x2002_8106,
            4,
            1,
            0x2001_80c0,
            0x385,
        ]);
        words.extend([0x2002_8106, 0, 0, 0x2001_80c0, 0x586]);
        assert_eq!(
            decode(&words),
            Ok(vec![
                Copy {
                    src: 0x43_0010_0004,
                    dst: 0xa2_0000_0ffc,
                    bytes: 131072
                },
                Copy {
                    src: 0xa2_0000_0ffc,
                    dst: VA_END - 4,
                    bytes: 4
                },
            ])
        );
        assert_eq!(decode(&[]), Ok(vec![]));
        assert_eq!(decode(&BARRIER), Ok(vec![]));
    }

    #[test]
    fn no_partial_results_or_implicit_launch_state() {
        for packet in [&SINGLE[..], &BARRIER[..], &XRGB[..], &SHADER[..]] {
            for n in 1..packet.len() {
                let mut words = SINGLE.to_vec();
                words.extend(&packet[..n]);
                assert_eq!(decode(&words), Err(SINGLE.len()));
            }
        }
        let mut words = SINGLE[..8].to_vec();
        words.push(0x2001_80c0);
        assert_eq!(decode(&words), Err(8));
        words.push(0x385 | 8); // semaphore release
        assert_eq!(decode(&words), Err(9));
        assert_eq!(decode(&[SINGLE[8]]), Err(0));
        assert_eq!(decode(&[0x8000_8014, 0x8001_8014]), Err(1));
    }

    #[test]
    fn exact_methods_flags_and_barrier_payloads() {
        for (packet, fields) in [
            (&SINGLE[..], &[0, 5, 7, 8][..]),
            (&SHADER[..], &[0, 8, 9][..]),
            (&BARRIER[..], &[0, 1, 2, 3][..]),
            (&XRGB[..], &[0, 1, 2, 11][..]),
        ] {
            for &i in fields {
                for bit in 0..32 {
                    let mut words = packet.to_vec();
                    words[i] ^= 1 << bit;
                    assert_eq!(decode(&words), Err(i), "word {i} bit {bit}");
                }
            }
        }
        for bad in [
            0x8001_8002,
            0x8001_8040,
            0x2008_8100,
            0x8000_801e,
            0x2001_8000,
        ] {
            assert_eq!(decode(&[bad]), Err(0));
        }
    }

    #[test]
    fn aligned_bounded_distinct_ranges() {
        for (i, value) in [
            (1, 0x20000),
            (2, 1),
            (3, 0x20000),
            (4, 2),
            (6, 0),
            (6, 2),
            (6, 6),
            (6, 131076),
            (6, u32::MAX),
        ] {
            let mut words = SINGLE;
            words[i] = value;
            assert_eq!(decode(&words), Err(i));
        }
        for i in [1, 3] {
            let mut words = SINGLE;
            words[i..i + 2].copy_from_slice(&[0, 0]);
            assert_eq!(decode(&words), Err(i + 1));
            words[i..i + 2].copy_from_slice(&[0x1ffff, 0xffff_fffc]);
            assert_eq!(decode(&words), Err(6));
        }
        let mut words = SINGLE;
        words[3..5].copy_from_slice(&[SINGLE[1], SINGLE[2] + 4]);
        assert_eq!(decode(&words), Err(6));
    }
}
