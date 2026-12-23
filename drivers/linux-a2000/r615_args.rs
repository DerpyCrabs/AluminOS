// SPDX-License-Identifier: GPL-2.0
//! GA106 R615.78.08 boot inputs. The caller owns all buffers until it
//! publishes them to GSP. Addresses here are GPU-visible DMA addresses.
//! Wire contract: AluminOS nvidia_gpu_ctrl/boot.derp and nvidia_probe.rs.
#![forbid(unsafe_code)]

// The Linux build stages only the parsers, without the AluminOS embedded
// firmware entry points. Host tests use the same source files directly.
#[cfg(not(test))]
use super::{booter_image, gsp_image};
#[cfg(test)]
#[path = "../../kernel/src/nvidia/nvidia_firmware.rs"]
mod booter_image;
#[cfg(test)]
#[path = "../../kernel/src/nvidia/nvidia_gsp.rs"]
mod gsp_image;

pub use booter_image::Booter;
pub use gsp_image::{Bootloader, Error, Firmware, Layout, Radix};

pub const PAGE: usize = 4096;
pub const LOG_BYTES: usize = 65536;
pub const LOG_COUNT: usize = 8;
const SHARED_BYTES: usize = PAGE + 2 * 0x40000;
const DMA_END: u64 = 1 << 40;
type Result<T> = core::result::Result<T, Error>;

fn dma(base: u64, bytes: usize) -> Result<()> {
    if base == 0 || base & 4095 != 0 || base >= DMA_END || bytes as u64 > DMA_END - base {
        return Err(Error::Bounds);
    }
    Ok(())
}

fn clear(out: &mut [u8], size: usize) -> Result<()> {
    if out.len() != size {
        return Err(Error::Bounds);
    }
    out.fill(0);
    Ok(())
}

fn word(out: &mut [u8], at: usize, value: u32) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn put(out: &mut [u8], at: usize, value: u64) {
    out[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

/// LibOS3 writes the producer position at offset zero. The next word is
/// the address of this contiguous 64 KiB log.
pub fn initialize_log(out: &mut [u8], base: u64) -> Result<()> {
    dma(base, LOG_BYTES)?;
    clear(out, LOG_BYTES)?;
    put(out, 8, base);
    Ok(())
}

pub fn initialize_monitor(out: &mut [u8]) -> Result<()> {
    clear(out, PAGE)
}

/// Eight logs followed by RMARGS and a zero terminator. The names are
/// big-endian integers stored in little-endian records.
pub fn libos_arguments(out: &mut [u8], rm: u64, logs: [u64; LOG_COUNT]) -> Result<()> {
    const NAMES: [[u8; 8]; LOG_COUNT] = [
        *b"\0LOGINIT",
        *b"\0LOGINTR",
        *b"\0\0\0LOGRM",
        *b"\0LOGMNOC",
        *b"\0\0LOGDBG",
        *b"\0LOGROOT",
        *b"\0LOGRMON",
        *b"\0LOGKRNL",
    ];
    dma(rm, PAGE)?;
    for base in logs {
        dma(base, LOG_BYTES)?;
    }
    clear(out, PAGE)?;
    let mut record = |i: usize, name, addr, bytes| {
        let at = i * 32;
        put(out, at, u64::from_be_bytes(name));
        put(out, at + 8, addr);
        put(out, at + 16, bytes);
        word(out, at + 24, 0x101);
    };
    for i in 0..LOG_COUNT {
        record(i, NAMES[i], logs[i], LOG_BYTES as u64);
    }
    record(LOG_COUNT, *b"\0\0RMARGS", rm, PAGE as u64);
    Ok(())
}

/// GSP initialization structure v2. Both message queues share one table
/// of 129 pages. The monitor page and the ucode radix are independent.
pub fn rm_arguments(
    out: &mut [u8],
    shared: u64,
    monitor: u64,
    ucodes_radix: u64,
    ucodes_size: usize,
) -> Result<()> {
    dma(shared, SHARED_BYTES)?;
    dma(monitor, PAGE)?;
    dma(ucodes_radix, PAGE)?;
    Radix::new(ucodes_size)?;
    clear(out, PAGE)?;
    out[..4].copy_from_slice(b"GSP ");
    word(out, 4, 184);
    put(out, 8, 2);
    put(out, 24, shared);
    put(out, 32, PAGE as u64);
    put(out, 40, (PAGE + 0x40000) as u64);
    word(out, 48, 24);
    word(out, 52, PAGE as u32);
    word(out, 56, LOG_BYTES as u32);
    word(out, 60, 4);
    word(out, 64, 12);
    word(out, 68, (SHARED_BYTES / PAGE) as u32);
    put(out, 136, monitor);
    put(out, 144, PAGE as u64);
    put(out, 152, ucodes_radix);
    put(out, 160, ucodes_size as u64);
    Ok(())
}

/// Only the three levels of tables are contiguous. Allocate exactly
/// Radix::new(image_bytes)?.data_offset bytes for them. The caller supplies
/// mapped pages in image order, zeroing padding in the final data page.
pub fn radix_table(
    out: &mut [u8],
    base: u64,
    image_bytes: usize,
    mut pages: impl ExactSizeIterator<Item = u64>,
) -> Result<()> {
    let table_bytes = Radix::new(image_bytes)?.data_offset;
    let count = image_bytes.div_ceil(PAGE);
    if pages.len() != count {
        return Err(Error::Bounds);
    }
    dma(base, table_bytes)?;
    clear(out, table_bytes)?;
    // Keep the root invalid until every leaf has a valid DMA address.
    for i in 0..count {
        let addr = pages.next().ok_or(Error::Bounds)?;
        dma(addr, PAGE)?;
        if (base..base + table_bytes as u64).contains(&addr) {
            return Err(Error::Layout);
        }
        put(out, 2 * PAGE + 8 * i, addr);
    }
    if pages.next().is_some() {
        return Err(Error::Bounds);
    }
    for i in 0..count.div_ceil(PAGE / 8) {
        put(out, PAGE + 8 * i, base + ((2 + i) * PAGE) as u64);
    }
    put(out, 0, base + PAGE as u64);
    Ok(())
}

/// The metadata occupies 256 bytes at the start of a fresh DMA page.
pub fn wpr(
    out: &mut [u8],
    layout: &Layout,
    radix: u64,
    image_bytes: usize,
    boot_dma: u64,
    loader: &Bootloader<'_>,
    signature_dma: u64,
) -> Result<()> {
    let plan = Radix::new(image_bytes)?;
    dma(radix, plan.data_offset)?;
    if layout.fb < layout.vga
        || layout.frts.checked_add(0x100000) != Some(layout.vga)
        || layout
            .frts
            .checked_sub(loader.image.len() as u64)
            .map(|a| a & !4095)
            != Some(layout.boot)
        || layout
            .boot
            .checked_sub(image_bytes as u64)
            .map(|a| a & !65535)
            != Some(layout.firmware)
    {
        return Err(Error::Layout);
    }
    let metadata = layout.metadata(radix, image_bytes, boot_dma, loader, signature_dma)?;
    clear(out, PAGE)?;
    out[..metadata.len()].copy_from_slice(&metadata);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(b: &[u8], offset: usize) -> u64 {
        u64::from_le_bytes(b[offset..offset + 8].try_into().unwrap())
    }

    #[test]
    fn libos3_logs_and_rm_region() {
        let mut log = vec![0xcc; LOG_BYTES];
        let logs = core::array::from_fn(|i| 0x1_0000_0000 + (i * LOG_BYTES) as u64);
        initialize_log(&mut log, logs[7]).unwrap();
        assert_eq!((get(&log, 0), get(&log, 8)), (0, logs[7]));
        assert!(log[16..].iter().all(|v| *v == 0));
        let mut out = vec![0xcc; PAGE];
        libos_arguments(&mut out, 0x200000, logs).unwrap();
        let names = [
            0x4c4f47494e4954,
            0x4c4f47494e5452,
            0x4c4f47524d,
            0x4c4f474d4e4f43,
            0x4c4f47444247,
            0x4c4f47524f4f54,
            0x4c4f47524d4f4e,
            0x4c4f474b524e4c,
            0x524d41524753,
        ];
        for (i, name) in names.into_iter().enumerate() {
            let at = i * 32;
            let (addr, size) = if i == 8 {
                (0x200000, 4096)
            } else {
                (logs[i], 65536)
            };
            assert_eq!(get(&out, at), name);
            assert_eq!(get(&out, at + 8), addr);
            assert_eq!(get(&out, at + 16), size);
            assert_eq!(get(&out, at + 24), 0x101);
        }
        assert!(out[288..].iter().all(|v| *v == 0));
        let mut bad = logs;
        bad[7] = DMA_END - 4096;
        out.fill(0xbb);
        assert!(libos_arguments(&mut out, 0x200000, bad).is_err());
        assert!(out.iter().all(|v| *v == 0xbb));
        assert!(initialize_log(&mut log, bad[7]).is_err());
        assert!(initialize_log(&mut out, logs[0]).is_err());
    }

    #[test]
    fn monitor_and_v2_message_geometry() {
        let mut out = vec![0xaa; PAGE];
        initialize_monitor(&mut out).unwrap();
        assert!(out.iter().all(|v| *v == 0));
        assert!(initialize_monitor(&mut out[1..]).is_err());
        out.fill(0xaa);
        rm_arguments(&mut out, 0x100000, 0x200000, 0x3_0000_0000, 58215936).unwrap();
        let mut expected = vec![0; PAGE];
        for (index, value) in [
            0x20505347, 184, 2, 0, 0, 0, 0x100000, 0, 4096, 0, 266240, 0, 24, 4096, 65536, 4, 12,
            129,
        ]
        .into_iter()
        .enumerate()
        {
            word(&mut expected, index * 4, value);
        }
        for (offset, value) in [
            (136, 0x200000),
            (144, 4096),
            (152, 0x3_0000_0000),
            (160, 58215936),
        ] {
            put(&mut expected, offset, value);
        }
        assert_eq!(out, expected);
        for (q, m, u, n) in [
            (DMA_END - 4096, 8192, 4096, 1),
            (4096, 0, 8192, 1),
            (4096, 8192, 3, 1),
            (4096, 8192, 12288, 0),
            (4096, 8192, 12288, usize::MAX),
        ] {
            assert!(rm_arguments(&mut out, q, m, u, n).is_err());
            assert_eq!(out, expected);
        }
    }

    #[test]
    fn scattered_pages_cross_leaf_and_match_contiguous_encoder() {
        let base = 0x1234_0000;
        for bytes in [1, PAGE, 512 * PAGE, 512 * PAGE + 1] {
            let plan = Radix::new(bytes).unwrap();
            let count = bytes.div_ceil(PAGE);
            let mut out = vec![0x55; plan.data_offset];
            let page = |i: usize| DMA_END - (i as u64 * 2 + 1) * 4096;
            radix_table(&mut out, base, bytes, (0..count).map(page)).unwrap();
            for i in 0..count {
                let mid = (get(&out, 0) - base) as usize;
                let leaf = (get(&out, mid + (i / 512) * 8) - base) as usize;
                assert_eq!(get(&out, leaf + (i % 512) * 8), page(i));
            }
            assert!(out[8192 + count * 8..].iter().all(|v| *v == 0));
            let mut whole = vec![0; plan.total_bytes];
            plan.encode(&mut whole, base, &vec![0xab; bytes]).unwrap();
            let contiguous = (0..count).map(|i| base + (plan.data_offset + i * PAGE) as u64);
            radix_table(&mut out, base, bytes, contiguous).unwrap();
            assert_eq!(out, whole[..plan.data_offset]);
        }
    }

    #[test]
    fn invalid_scatter_list_never_publishes_a_root() {
        let mut out = vec![0xaa; 3 * PAGE];
        for bad in [0, 1, 0x10000, 0x12000, DMA_END, u64::MAX - 4095] {
            let pages = [0x80000, bad].into_iter();
            assert!(radix_table(&mut out, 0x10000, PAGE + 1, pages).is_err());
            assert_eq!(get(&out, 0), 0);
        }
        for n in [0, 2] {
            assert!(radix_table(&mut out, 0x10000, 1, (0..n).map(|_| 0x80000)).is_err());
        }
        assert!(radix_table(&mut out, DMA_END - 4096, 1, [0x80000].into_iter()).is_err());
        assert!(radix_table(&mut out[1..], 0x10000, 1, [0x80000].into_iter()).is_err());
    }
    #[test]
    fn metadata_page_and_loader_size() {
        let loader = Bootloader {
            image: &vec![0; 24576],
            code: 6144,
            data: 2048,
            manifest: 0,
            app_version: 0,
        };
        let frts = (6138u64 << 20) - 0x200000;
        let layout = Layout::ga106(6138, frts, loader.image.len(), 0x19be000).unwrap();
        let mut out = vec![0xff; PAGE];
        wpr(
            &mut out, &layout, 0x100000, 0x19be000, 0x200000, &loader, 0x300000,
        )
        .unwrap();
        assert_eq!(get(&out, 0), 0xdc3aae21371a60b3);
        assert_eq!((get(&out, 16), get(&out, 24)), (0x100000, 0x19be000));
        assert_eq!((get(&out, 32), get(&out, 40)), (0x200000, 24576));
        assert_eq!(get(&out, 72), 0x300000);
        assert_eq!(get(&out, 152), frts);
        assert_eq!(out[241], 1);
        assert!(out[242..].iter().all(|v| *v == 0));
        assert!(wpr(&mut out, &layout, 0x100000, 4096, 0x200000, &loader, 0x300000).is_err());
        assert!(wpr(&mut out, &layout, 0x100000, 0x19be000, 0x200001, &loader, 0x300000).is_err());
    }

    #[test]
    #[ignore = "set NOVA_R615_INPUTS to the directory of the five pinned firmware files"]
    fn pinned_firmware_inputs() {
        let dir = std::path::PathBuf::from(std::env::var_os("NOVA_R615_INPUTS").unwrap());
        let read = |name| std::fs::read(dir.join(format!("{name}-615.78.08.bin"))).unwrap();
        let firmware = read("gsp");
        let gsp = Firmware::parse(&firmware).unwrap();
        assert_eq!((gsp.image.len(), gsp.signature.len()), (0x19be000, 4096));
        let boot = read("bootloader");
        let loader = Bootloader::parse(&boot).unwrap();
        assert_eq!(
            (
                loader.image.len(),
                loader.code,
                loader.data,
                loader.manifest
            ),
            (24576, 6144, 2048, 0)
        );
        for (name, code, data) in [
            ("booter_load", 35584, 25088),
            ("booter_unload", 21760, 19712),
        ] {
            let blob = read(name);
            let booter = Booter::parse(&blob).unwrap();
            assert_eq!((booter.code_bytes, booter.data_bytes), (code, data));
            assert_eq!((booter.ucode_id, booter.engine_mask), (3, 1));
            let mut out = vec![0; booter.image.len().next_multiple_of(PAGE)];
            for fuse in [0, 1] {
                booter.prepare(&mut out, fuse).unwrap();
                let off = booter.signature_offset;
                assert_eq!(&out[off..off + 384], booter.signature(fuse).unwrap());
                assert_eq!(
                    &out[booter.code_offset..booter.data_offset],
                    &booter.image[booter.code_offset..booter.data_offset]
                );
            }
        }
        let ucodes = read("ucodes");
        assert_eq!(ucodes.len(), 58215936);
        for image in [gsp.image, ucodes.as_slice()] {
            let plan = Radix::new(image.len()).unwrap();
            let mut table = vec![0; plan.data_offset];
            let pages = (0..image.len().div_ceil(PAGE)).map(|i| 0x1_0000_0000 + i as u64 * 8192);
            radix_table(&mut table, 0x200000, image.len(), pages).unwrap();
        }
    }
}
