// SPDX-License-Identifier: GPL-2.0
//! NVIDIA 615.78.08 Linux x86-64 bootstrap ioctl wire format.
//! Sources: kernel-open/common/inc/{nv.h,nv-ioctl*.h}, nvidia/nv.c and
//! src/nvidia/arch/nvalloc/unix/src/{osapi,escape}.c. No user pointer is
//! dereferenced here. The caller owns uaccess, node policy and file lifetimes.
#![forbid(unsafe_code)]

pub(crate) const IDLE_CHANNELS: u8 = 0x41;
pub(crate) const CARD_INFO: u8 = 200;
pub(crate) const REGISTER_FD: u8 = 201;
pub(crate) const CHECK_VERSION_STR: u8 = 210;
pub(crate) const IOCTL_XFER: u8 = 211;
pub(crate) const ATTACH_GPUS: u8 = 212;
pub(crate) const SYS_PARAMS: u8 = 214;

const MAX_BYTES: usize = 16384;
const CARD_BYTES: usize = 72;
const VERSION_BYTES: usize = 8 + 64;
pub(crate) const VERSION: &[u8] = b"615.78.08\0";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    Invalid,
    Fault,
    Busy,
}

/// One bounded user buffer. Other RM commands still require the appropriate
/// command-specific size, handle and access checks in the dispatcher.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Request {
    pub(crate) cmd: u8,
    pub(crate) size: usize,
    pub(crate) ptr: u64,
}

fn check_size(cmd: u8, size: usize) -> Result<(), Error> {
    if !(1..=MAX_BYTES).contains(&size) {
        return Err(Error::Invalid);
    }
    let ok = match cmd {
        IDLE_CHANNELS => size == 56,
        CARD_INFO => size % CARD_BYTES == 0,
        REGISTER_FD => size == 4,
        CHECK_VERSION_STR => size == VERSION_BYTES,
        IOCTL_XFER => size == 16,
        ATTACH_GPUS => size % 4 == 0,
        SYS_PARAMS => size == 8,
        _ => true,
    };
    if !ok {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn request(cmd: u8, size: usize, ptr: u64) -> Result<Request, Error> {
    check_size(cmd, size)?;
    if ptr == 0 || ptr.checked_add(size as u64).is_none() {
        return Err(Error::Fault);
    }
    Ok(Request { cmd, size, ptr })
}

/// Linux _IOWR('F', number, type). This is only the outer envelope.
pub(crate) fn ioctl(code: u32, ptr: u64) -> Result<Request, Error> {
    if code >> 30 != 3 || (code >> 8) as u8 != b'F' {
        return Err(Error::Invalid);
    }
    request(code as u8, ((code >> 16) & 0x3fff) as usize, ptr)
}

/// NV_ESC_IOCTL_XFER_CMD contains a raw escape number, not another _IOWR.
/// Copy the result into the inner buffer only, never recurse into a second XFER.
pub(crate) fn xfer(data: &[u8]) -> Result<Request, Error> {
    check_size(IOCTL_XFER, data.len())?;
    let cmd = u32::from_le_bytes(data[..4].try_into().map_err(|_| Error::Invalid)?);
    let cmd = u8::try_from(cmd).map_err(|_| Error::Invalid)?;
    if cmd == IOCTL_XFER {
        return Err(Error::Invalid);
    }
    let size = u32::from_le_bytes(data[4..8].try_into().map_err(|_| Error::Invalid)?);
    let ptr = u64::from_le_bytes(data[8..].try_into().map_err(|_| Error::Invalid)?);
    request(cmd, size as usize, ptr)
}

/// Control node only. A recognized but mismatched request returns both the
/// driver's version and EINVAL. Preserve copy-out even on this error path.
pub(crate) fn check_version(data: &mut [u8]) -> Result<(), Error> {
    check_size(CHECK_VERSION_STR, data.len())?;
    let cmd = u32::from_le_bytes(data[..4].try_into().map_err(|_| Error::Invalid)?);
    data[4..8].copy_from_slice(&1u32.to_le_bytes());
    let text = &mut data[8..];
    // RmPerformVersionCheck treats every non-query, non-relaxed command
    // as strict. The two special commands are ASCII digits, not 1 and 2.
    let query = cmd == u32::from(b'2');
    let relaxed = cmd == u32::from(b'1');
    if !query && (text.starts_with(VERSION) || (relaxed && text.starts_with(b"615."))) {
        return Ok(());
    }
    text.fill(0);
    text[..VERSION.len()].copy_from_slice(VERSION);
    if query {
        Ok(())
    } else {
        Err(Error::Invalid)
    }
}

/// NV_ESC_ATTACH_GPUS_TO_FD pins the nonzero GPU IDs once per control
/// open. This adapter owns one already-pinned device. Validate all IDs
/// before publishing the association, including padding after the first.
pub(crate) fn attach_gpus(
    data: &[u8],
    gpu_id: u32,
    attached: &mut Option<u32>,
) -> Result<(), Error> {
    check_size(ATTACH_GPUS, data.len())?;
    if attached.is_some() {
        return Err(Error::Invalid);
    }
    let mut id = 0;
    for word in data.chunks_exact(4) {
        let n = u32::from_le_bytes(word.try_into().map_err(|_| Error::Invalid)?);
        if n != 0 {
            if n != gpu_id {
                return Err(Error::Invalid);
            }
            id = n;
        }
    }
    *attached = Some(id);
    Ok(())
}

/// R615 gpuGenerate32BitId for a PCI GPU. The low byte is the device
/// number, not Linux devfn. The PCI function does not participate.
pub(crate) fn pci_gpu_id(domain: u32, bus: u8, slot: u8) -> u32 {
    (domain << 16) | (u32::from(bus) << 8) | u32::from(slot)
}

/// Snapshot from the caller's registry of visible PCI GPUs. Both apertures
/// use CPU resource addresses. fb_size describes BAR1, not physical VRAM.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Card {
    pub(crate) domain: u32,
    pub(crate) bus: u8,
    pub(crate) slot: u8,
    pub(crate) function: u8,
    pub(crate) vendor_id: u16,
    pub(crate) device_id: u16,
    pub(crate) gpu_id: u32,
    pub(crate) interrupt_line: u16,
    pub(crate) reg_address: u64,
    pub(crate) reg_size: u64,
    pub(crate) fb_address: u64,
    pub(crate) fb_size: u64,
    pub(crate) minor_number: u32,
}

/// Control node only. Do not truncate the registry to fit a small buffer.
/// All padding, dev_name and unused array slots are zeroed.
pub(crate) fn card_info(data: &mut [u8], cards: &[Card]) -> Result<(), Error> {
    check_size(CARD_INFO, data.len())?;
    data.fill(0);
    if cards.len() > data.len() / CARD_BYTES {
        return Err(Error::Invalid);
    }
    for (out, c) in data.chunks_exact_mut(CARD_BYTES).zip(cards) {
        out[0] = 1;
        out[4..8].copy_from_slice(&c.domain.to_le_bytes());
        out[8..11].copy_from_slice(&[c.bus, c.slot, c.function]);
        out[12..14].copy_from_slice(&c.vendor_id.to_le_bytes());
        out[14..16].copy_from_slice(&c.device_id.to_le_bytes());
        out[16..20].copy_from_slice(&c.gpu_id.to_le_bytes());
        out[20..22].copy_from_slice(&c.interrupt_line.to_le_bytes());
        out[24..32].copy_from_slice(&c.reg_address.to_le_bytes());
        out[32..40].copy_from_slice(&c.reg_size.to_le_bytes());
        out[40..48].copy_from_slice(&c.fb_address.to_le_bytes());
        out[48..56].copy_from_slice(&c.fb_size.to_le_bytes());
        out[56..60].copy_from_slice(&c.minor_number.to_le_bytes());
    }
    Ok(())
}

/// The caller locks the shared control-device NUMA memblock size, initially
/// zero. A second client cannot change an already established value.
pub(crate) fn sys_params(data: &[u8], current: &mut u64) -> Result<(), Error> {
    let value = u64::from_le_bytes(data.try_into().map_err(|_| Error::Invalid)?);
    if *current != 0 && *current != value {
        return Err(Error::Busy);
    }
    *current = value;
    Ok(())
}

/// Parse only. The caller must acquire the real control file, check both
/// endpoints under the registry lock and hold the reference until close.
/// Both control and GPU files can be the source of the registration.
pub(crate) fn register_fd(data: &[u8]) -> Result<i32, Error> {
    let fd = i32::from_le_bytes(data.try_into().map_err(|_| Error::Invalid)?);
    if fd < 0 {
        return Err(Error::Invalid);
    }
    Ok(fd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x86_64_iowr_and_fixed_sizes() {
        for (code, cmd, size) in [
            (0xc038_4641, IDLE_CHANNELS, 56),
            (0xc048_46d2, CHECK_VERSION_STR, 72),
            (0xc048_46c8, CARD_INFO, 72),
            (0xc090_46c8, CARD_INFO, 144),
            (0xc004_46c9, REGISTER_FD, 4),
            (0xc080_46d4, ATTACH_GPUS, 128),
            (0xc008_46d6, SYS_PARAMS, 8),
            (0xc010_46d3, IOCTL_XFER, 16),
        ] {
            let ptr = 0x7fff_0000_1234;
            assert_eq!(ioctl(code, ptr), Ok(Request { cmd, size, ptr }));
            for mask in [1 << 8, 1 << 16, 1 << 30, 1 << 31] {
                assert_eq!(ioctl(code ^ mask, ptr), Err(Error::Invalid));
            }
            assert_eq!(ioctl(code, 0), Err(Error::Fault));
            assert_eq!(ioctl(code, u64::MAX - 1), Err(Error::Fault));
        }
        assert_eq!(ioctl(0xc000_46c8, 1), Err(Error::Invalid));
    }

    #[test]
    fn attach_rejects_foreign_ids_and_a_second_request_on_the_same_open() {
        let mut ids = [0; 128];
        ids[1] = 1;
        ids[124] = 2;
        let mut attached = None;
        assert_eq!(attach_gpus(&ids, 256, &mut attached), Err(Error::Invalid));
        assert_eq!(attached, None);
        ids[124] = 0;
        assert_eq!(attach_gpus(&ids, 256, &mut attached), Ok(()));
        assert_eq!(attached, Some(256));
        assert_eq!(attach_gpus(&ids, 256, &mut attached), Err(Error::Invalid));
        assert_eq!(attach_gpus(&ids[..3], 256, &mut None), Err(Error::Invalid));
        assert_eq!(attach_gpus(&[], 256, &mut None), Err(Error::Invalid));
    }

    #[test]
    fn transfer_is_single_level_and_preserves_full_pointer() {
        let ptr = 0x1234_5678_9012u64;
        let frame = |cmd: u32, size: u32, addr: u64| {
            let mut b = [0; 16];
            b[..4].copy_from_slice(&cmd.to_le_bytes());
            b[4..8].copy_from_slice(&size.to_le_bytes());
            b[8..].copy_from_slice(&addr.to_le_bytes());
            b
        };
        assert_eq!(
            xfer(&frame(200, 144, ptr)),
            Ok(Request {
                cmd: CARD_INFO,
                size: 144,
                ptr
            })
        );
        assert_eq!(
            xfer(&frame(0x2a, 16384, ptr)),
            Ok(Request {
                cmd: 0x2a,
                size: 16384,
                ptr
            })
        );
        for (cmd, size) in [
            (0xc048_46c8, 72),
            (211, 16),
            (210, 73),
            (200, 0),
            (0x2a, 16385),
        ] {
            assert_eq!(xfer(&frame(cmd, size, ptr)), Err(Error::Invalid));
        }
        assert_eq!(xfer(&frame(201, 4, 0)), Err(Error::Fault));
        assert_eq!(xfer(&frame(201, 4, u64::MAX - 2)), Err(Error::Fault));
        assert_eq!(xfer(&[0; 15]), Err(Error::Invalid));
    }

    #[test]
    fn version_mismatch_still_replies_and_relaxed_needs_the_dot() {
        let request = |command: u32, text: &[u8]| {
            let mut b = [0xff; 72];
            b[..4].copy_from_slice(&command.to_le_bytes());
            b[8..8 + text.len()].copy_from_slice(text);
            b
        };
        for (cmd, text) in [(0, &b"615.78.08\0"[..]), (49, b"615.0\0")] {
            let mut b = request(cmd, text);
            let original = b;
            assert_eq!(check_version(&mut b), Ok(()));
            assert_eq!(&b[4..8], &[1, 0, 0, 0]);
            assert_eq!(b[8..], original[8..]);
        }
        for (cmd, text) in [
            (0, &b"615.78.08"[..]),
            (49, b"615\0"),
            (49, b"614.78.08\0"),
            (1, b"615.0\0"),
            (2, b""),
            (50, b""),
        ] {
            let mut b = request(cmd, text);
            assert_eq!(
                check_version(&mut b),
                if cmd == 50 {
                    Ok(())
                } else {
                    Err(Error::Invalid)
                }
            );
            assert_eq!(&b[4..8], &[1, 0, 0, 0]);
            assert_eq!(&b[8..18], b"615.78.08\0");
        }
        assert_eq!(check_version(&mut [0; 71]), Err(Error::Invalid));
    }

    #[test]
    fn card_array_uses_registry_order_and_scrubs_padding() {
        let card = Card {
            domain: 0x1234,
            bus: 0x15,
            slot: 2,
            function: 0,
            vendor_id: 0x10de,
            device_id: 0x2531,
            gpu_id: pci_gpu_id(0x1234, 0x15, 2),
            interrupt_line: 0x102,
            reg_address: 0x1_8000_0000,
            reg_size: 0x1000000,
            fb_address: 0x2_0000_0000,
            fb_size: 0x10000000,
            minor_number: 4,
        };
        assert_eq!(pci_gpu_id(0, 1, 0), 0x100);
        assert_eq!(pci_gpu_id(0xbeef_1234, 0x15, 2), 0x1234_1502);
        let cards = [
            card,
            Card {
                bus: 0x16,
                gpu_id: 0x1234_1602,
                minor_number: 1,
                ..card
            },
        ];
        let mut b = [0xff; 216];
        assert_eq!(card_info(&mut b, &cards), Ok(()));
        assert_eq!(
            b[..24],
            [
                1, 0, 0, 0, 0x34, 0x12, 0, 0, 0x15, 2, 0, 0, 0xde, 0x10, 0x31, 0x25, 2, 0x15, 0x34,
                0x12, 2, 1, 0, 0
            ]
        );
        assert_eq!(b[24..32], card.reg_address.to_le_bytes());
        assert_eq!(b[32..40], card.reg_size.to_le_bytes());
        assert_eq!(b[40..48], card.fb_address.to_le_bytes());
        assert_eq!(b[48..56], card.fb_size.to_le_bytes());
        assert_eq!(b[56..60], 4u32.to_le_bytes());
        assert_eq!(b[60..72], [0; 12]);
        assert_eq!((b[72], b[80], b[128]), (1, 0x16, 1));
        assert_eq!(b[144..], [0; 72]);
        assert_eq!(card_info(&mut b[..72], &cards), Err(Error::Invalid));
        assert_eq!(b[..72], [0; 72]);
        assert_eq!(card_info(&mut b[..73], &[]), Err(Error::Invalid));
        assert_eq!(card_info(&mut b, &[]), Ok(()));
        assert_eq!(b, [0; 216]);
    }

    #[test]
    fn memblock_size_is_shared_and_fd_is_signed() {
        let mut current = 0;
        let size = 0x2_0000_0000u64;
        assert_eq!(sys_params(&[0; 8], &mut current), Ok(()));
        for _ in 0..2 {
            assert_eq!(sys_params(&size.to_le_bytes(), &mut current), Ok(()));
        }
        assert_eq!(sys_params(&[0; 8], &mut current), Err(Error::Busy));
        assert_eq!(sys_params(&[1; 7], &mut current), Err(Error::Invalid));
        assert_eq!(current, size);
        assert_eq!(register_fd(&[0; 4]), Ok(0));
        assert_eq!(register_fd(&257i32.to_le_bytes()), Ok(257));
        assert_eq!(register_fd(&(-1i32).to_le_bytes()), Err(Error::Invalid));
        assert_eq!(register_fd(&[0; 8]), Err(Error::Invalid));
    }
}

/// NV_ESC_NUMA_INFO for this discrete PCIe adapter without ATS. The
/// guest has no online/offline CPU NUMA ranges backed by the framebuffer.
pub(crate) fn numa_info(data: &mut [u8], block_size: u64) -> Result<(), Error> {
    if data.len() != 560 {
        return Err(Error::Invalid);
    }
    let entries = u32::from_le_bytes(data[552..556].try_into().map_err(|_| Error::Invalid)?);
    if entries > 64 {
        return Err(Error::Busy);
    }
    data.fill(0);
    data[..4].copy_from_slice(&(-1i32).to_le_bytes());
    data[8..16].copy_from_slice(&block_size.to_le_bytes());
    Ok(())
}

#[test]
fn discrete_numa_has_no_online_memory() {
    let mut bytes = [0; 560];
    numa_info(&mut bytes, 1 << 27).unwrap();
    assert_eq!(&bytes[..4], &[255; 4]);
    assert_eq!(&bytes[8..16], &(1u64 << 27).to_le_bytes());
    assert!(bytes[16..].iter().all(|b| *b == 0));
    bytes[552] = 65;
    assert_eq!(numa_info(&mut bytes, 0), Err(Error::Busy));
    assert_eq!(numa_info(&mut bytes[..559], 0), Err(Error::Invalid));
}
