// SPDX-License-Identifier: GPL-2.0
//! R615 bus and NVLink discovery for a single discrete GA106 PCIe endpoint.
//! The caller verifies the subdevice, pins its registration and owns uaccess.
#![forbid(unsafe_code)]

const OK: u32 = 0;
const INVALID_ARGUMENT: u32 = 0x1f;
const INVALID_DATA: u32 = 0x25;
const INVALID_PARAM_STRUCT: u32 = 0x3a;
const NOT_SUPPORTED: u32 = 0x56;
const CAPACITY: usize = 52;
const BYTES: usize = 4 + CAPACITY * 8;
const GEN2: u32 = 0x14;
const GEN: u32 = 0x2d;

fn word(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

fn put(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

/// No PCIe atomic routing is enabled on the guest bridge. Never advertise
/// native GPU atomics to system memory or a peer without a negotiated path.
pub(crate) fn atomics(data: &mut [u8]) -> u32 {
    if data.len() != 112 { return INVALID_PARAM_STRUCT; }
    if word(data, 0) > 1 { return NOT_SUPPORTED; }
    data[8..].fill(0);
    OK
}

/// 0x2080182b BUS_GET_C2C_INFO is output-only and routed to physical RM.
/// Only bIsLinkUp is valid when the link is down (ctrl2080bus.h).
pub(crate) fn c2c_info(data: &mut [u8], query: impl FnOnce(&mut [u8]) -> bool) -> u32 {
    let mut reply = [0u8; 28];
    if data.len() != reply.len() {
        return INVALID_PARAM_STRUCT;
    }
    if !query(&mut reply) {
        return NOT_SUPPORTED;
    }
    match reply[0] {
        0 => data.fill(0),
        1 => {
            reply[3] = 0; // alignment padding after three NvBool fields
            data.copy_from_slice(&reply);
        }
        _ => return INVALID_DATA,
    }
    OK
}

/// 0x20803002 NVLINK_GET_NVLINK_STATUS. R615 common_nvlinkapi.c clears
/// enabledLinkMask and enabledLinks, then returns NV_OK without a KernelNvlink
/// object. GA106 has no NVLink. Preserve the sublink selector and unused slots.
pub(crate) fn nvlink_status(data: &mut [u8]) -> u32 {
    // Aligned header, 64 linkInfo entries and enabledNvlpwMask.
    if data.len() != 32 + 64 * 216 + 8 {
        return INVALID_PARAM_STRUCT;
    }
    put(data, 0, 0);
    data[8..24].fill(0); // lenMasks and one aligned u64 mask
    OK
}

/// 0x20801803. GA106 memory BARs occupy PCI resources 0, 1 and 3.
/// The ABI lists each aperture once, omitting upper halves of 64-bit BARs.
pub(crate) fn bars(data: &mut [u8], bars: [(u64, u64); 3]) -> u32 {
    if data.len() != 200 { return INVALID_PARAM_STRUCT; }
    if bars.iter().any(|&(base, len)| len == 0 || base.checked_add(len).is_none()) {
        return INVALID_DATA;
    }
    data.fill(0);
    put(data, 0, bars.len() as u32);
    for (bar, (base, size)) in data[8..].chunks_exact_mut(24).zip(bars) {
        put(bar, 4, (size >> 20) as u32);
        bar[8..16].copy_from_slice(&size.to_le_bytes());
        bar[16..24].copy_from_slice(&base.to_le_bytes());
    }
    OK
}

/// 0x20801801. Pass PCI config dwords at 0x00 and 0x2c, and byte 0x08.
pub(crate) fn pci_info(data: &mut [u8], device: u32, subsystem: u32, revision: u8) -> u32 {
    if data.len() != 16 {
        return INVALID_PARAM_STRUCT;
    }
    if device != 0x2531_10de || subsystem == u32::MAX {
        return INVALID_DATA;
    }
    put(data, 0, device);
    put(data, 4, subsystem);
    put(data, 8, u32::from(revision));
    put(data, 12, device >> 16);
    OK
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Link {
    pub(crate) caps: u32,
    pub(crate) control_status: u32,
}

/// Both fields come from PCI config space. The root is the guest's root
/// port, which can have different limits from the physical GPU endpoint.
#[derive(Default)]
pub(crate) struct Links {
    pub(crate) gpu: Option<Link>,
    pub(crate) root: Option<Link>,
}

/// A bounded standard PCI capability walk for type 0 and type 1 headers.
/// The callback only reads aligned dwords of the first 256 config bytes.
pub(crate) fn read_link(mut config: impl FnMut(usize) -> Option<u32>) -> Option<Link> {
    let mut pos = (config(0x34)? & 0xff) as usize;
    let mut visited = 0u64;
    while (0x40..=0xfc).contains(&pos) && pos & 3 == 0 {
        let bit = 1u64 << (pos / 4);
        if visited & bit != 0 {
            return None;
        }
        visited |= bit;
        let header = config(pos)?;
        if header & 0xff == 0x10 {
            if pos > 0xec {
                return None;
            }
            let caps = config(pos + 0x0c)?;
            let control_status = config(pos + 0x10)?;
            return (caps != u32::MAX && control_status != u32::MAX).then_some(Link {
                caps,
                control_status,
            });
        }
        pos = ((header >> 8) & 0xff) as usize;
    }
    None
}

/// kbusSendBusInfo uses one direct index and no GPU_INFO forwarding bit.
/// The GSP boundary must apply this check too. No clear-on-request counters,
/// caller-supplied values, unused slots or nested pointers are admitted.
pub(crate) fn physical_request(data: &[u8]) -> bool {
    data.len() == BYTES
        && word(data, 0) == 1
        && matches!(word(data, 4), GEN | GEN2)
        && data[8..].iter().all(|&b| b == 0)
}

fn generation(index: u32, query: &mut impl FnMut(&mut [u8]) -> bool) -> Result<u32, u32> {
    let mut request = [0; BYTES];
    put(&mut request, 0, 1);
    put(&mut request, 4, index);
    if !physical_request(&request) || !query(&mut request) {
        return Err(NOT_SUPPORTED);
    }
    if word(&request, 0) != 1 || word(&request, 4) != index {
        return Err(INVALID_DATA);
    }
    Ok(word(&request, 8))
}

/// 0x20801823. gpu_id is the registered PCI domain:bus:slot encoding.
/// Obtain link status once per list, only if needed. R615 getBusInfos and
/// kbifControlGetPCIEInfo route generation queries to the physical RM.
#[inline(never)]
pub(crate) fn info(
    data: &mut [u8],
    gpu_id: u32,
    interrupt_line: u16,
    links: impl FnOnce() -> Links,
    mut query: impl FnMut(&mut [u8]) -> bool,
) -> u32 {
    if data.len() != BYTES {
        return INVALID_PARAM_STRUCT;
    }
    let count = word(data, 0) as usize;
    if !(1..=CAPACITY).contains(&count) {
        return INVALID_ARGUMENT;
    }
    let mut values = [0u32; CAPACITY];
    let mut need_links = false;
    let mut need_gen = false;
    let mut need_gen2 = false;
    // Validate the entire list before any PCI or GSP access.
    for (i, value) in values[..count].iter_mut().enumerate() {
        *value = match word(data, 4 + 8 * i) {
            0 | 0x13 | 0x2e => 3, // PCI Express, no protocol bridge
            1 => u32::from(interrupt_line),
            2 => 0, // discrete GPU, local framebuffer
            3..=10 | 0x16 | 0x17 => {
                need_links = true;
                continue;
            }
            0x0b | 0x0c => 5, // CTXDMA + GPUGART on this IO-coherent PCIe platform
            0x0d => 1 << (49 - 20), // GA106 maximum GMMU VA size in MiB
            0x0e => 2,        // unified GART
            0x0f => (gpu_id >> 8) & 0xff,
            0x10 => gpu_id & 0xff,
            GEN2 => {
                need_gen2 = true;
                continue;
            }
            0x2c => gpu_id >> 16,
            GEN | 0x2f | 0x30 => {
                need_gen = true;
                continue;
            }
            0x32 => 0, // GART size high word
            0x33 => 0, // sysmem connection is PCIe
            n if n >= CAPACITY as u32 => return INVALID_ARGUMENT,
            _ => return NOT_SUPPORTED,
        };
    }
    if need_links {
        let links = links();
        for (i, value) in values[..count].iter_mut().enumerate() {
            // A2000 has one GPU and no onboard switch or BR03/BR04.
            let answer = match word(data, 4 + 8 * i) {
                3 | 5 | 0x16 => links.gpu.map(|l| l.caps),
                4 | 6 => links.root.map(|l| l.caps),
                7 | 9 | 0x17 => links.gpu.map(|l| l.control_status),
                8 | 10 => links.root.map(|l| l.control_status),
                _ => continue,
            };
            let Some(answer) = answer else {
                return NOT_SUPPORTED;
            };
            *value = answer;
        }
    }
    // Collapse duplicate selectors, including the board/upstream aliases.
    for (needed, selector) in [(need_gen, GEN), (need_gen2, GEN2)] {
        if needed {
            let answer = match generation(selector, &mut query) {
                Ok(value) => value,
                Err(status) => return status,
            };
            for (i, value) in values[..count].iter_mut().enumerate() {
                let index = word(data, 4 + 8 * i);
                if index == selector || (selector == GEN && matches!(index, 0x2f | 0x30)) {
                    *value = answer;
                }
            }
        }
    }
    // Commit only active data words after all sources have succeeded.
    for (i, &value) in values[..count].iter().enumerate() {
        put(data, 8 + 8 * i, value);
    }
    OK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c2c_only_publishes_valid_physical_results() {
        let mut data = [0xcc; 28];
        for len in [0, 27, 29] {
            assert_eq!(
                c2c_info(&mut [0; 29][..len], |_| panic!()),
                INVALID_PARAM_STRUCT
            );
        }
        for (ok, expected) in [(false, NOT_SUPPORTED), (true, INVALID_DATA)] {
            assert_eq!(
                c2c_info(&mut data, |request| {
                    assert_eq!(request, &[0; 28]);
                    request.fill(0xff);
                    ok
                }),
                expected
            );
            assert_eq!(data, [0xcc; 28]);
        }
        assert_eq!(
            c2c_info(&mut data, |request| {
                request[1..].fill(0xff);
                true
            }),
            OK
        );
        assert_eq!(data, [0; 28]);
        assert_eq!(
            c2c_info(&mut data, |request| {
                request[0] = 1;
                request[3] = 0xff;
                put(request, 4, 2);
                put(request, 24, 1);
                true
            }),
            OK
        );
        assert_eq!(word(&data, 0), 1);
        assert_eq!(word(&data, 4), 2);
        assert_eq!(word(&data, 24), 1);
    }

    #[test]
    fn nvlink_without_hardware_returns_empty_masks_and_preserves_input() {
        let mut data = vec![0xcc; 13_865];
        for len in [0, 24, 13_863, 13_865] {
            assert_eq!(nvlink_status(&mut data[..len]), INVALID_PARAM_STRUCT);
            assert!(data.iter().all(|&b| b == 0xcc));
        }
        data[24] = 1;
        assert_eq!(nvlink_status(&mut data[..13_864]), OK);
        assert_eq!(word(&data, 0), 0);
        assert_eq!(word(&data, 4), 0xcccccccc);
        assert_eq!(&data[8..24], &[0; 16]);
        assert_eq!(data[24], 1);
        assert!(data[25..].iter().all(|&b| b == 0xcc));
    }

    fn list(indices: &[u32]) -> [u8; BYTES] {
        let mut data = [0xcc; BYTES];
        put(&mut data, 0, indices.len() as u32);
        for (i, &index) in indices.iter().enumerate() {
            put(&mut data, 4 + 8 * i, index);
        }
        data
    }

    fn answers(data: &[u8], expected: &[u32]) {
        assert_eq!(word(data, 0), expected.len() as u32);
        for (i, &value) in expected.iter().enumerate() {
            assert_eq!(word(data, 8 + 8 * i), value, "slot {i}");
        }
        assert!(data[4 + 8 * expected.len()..].iter().all(|&b| b == 0xcc));
    }

    #[test]
    fn bars_preserve_high_addresses_and_clear_unused_entries() {
        let mut data = [0xff; 200];
        let entries = [(0x80000000, 16 << 20), (0x38000000000, 256 << 20), (0x38010000000, 32 << 20)];
        assert_eq!(bars(&mut data[..199], entries), INVALID_PARAM_STRUCT);
        assert_eq!(bars(&mut data, entries), OK);
        assert_eq!(word(&data, 0), 3);
        assert_eq!(word(&data, 36), 256);
        assert_eq!(word(&data, 52), 0x380);
        assert_eq!(&data[80..], &[0; 120]);
    }

    #[test]
    fn pci_ids_are_real_config_values_and_external_id_excludes_vendor() {
        let mut data = [0xcc; 16];
        for (id, subsystem) in [(0xffff_ffff, 0), (0x2531_10de, u32::MAX)] {
            assert_eq!(pci_info(&mut data, id, subsystem, 1), INVALID_DATA);
            assert_eq!(data, [0xcc; 16]);
        }
        assert_eq!(pci_info(&mut data, 0x2531_10de, 0x9876_1234, 0xa1), OK);
        assert_eq!(word(&data, 0), 0x2531_10de);
        assert_eq!(word(&data, 4), 0x9876_1234);
        assert_eq!(word(&data, 8), 0xa1);
        assert_eq!(word(&data, 12), 0x2531);
        for len in [0, 15, 17, 28] {
            assert_eq!(pci_info(&mut [0; 28][..len], 0, 0, 0), INVALID_PARAM_STRUCT);
        }
    }

    #[test]
    fn host_indices_need_no_pci_or_firmware_access() {
        let indices = [
            0, 1, 2, 0xb, 0xc, 0xd, 0xe, 0xf, 0x10, 0x13, 0x2c, 0x2e, 0x32, 0x33,
        ];
        let mut data = list(&indices);
        assert_eq!(
            info(&mut data, 0x1234_ab1d, 19, || panic!(), |_| panic!()),
            OK
        );
        answers(
            &data,
            &[
                3, 19, 0, 5, 5, 0x20000000, 2, 0xab, 0x1d, 3, 0x1234, 3, 0, 0,
            ],
        );
        for (i, index) in indices.into_iter().enumerate() {
            assert_eq!(word(&data, 4 + 8 * i), index);
        }
        let mut full = list(&[0x0d; 52]);
        assert_eq!(info(&mut full, 0, 0, || panic!(), |_| panic!()), OK);
        answers(&full, &[0x20000000; 52]);
    }

    #[test]
    fn standard_pcie_caps_walk_is_bounded_and_propagates_read_errors() {
        let mut config = [0u32; 64];
        config[0x34 / 4] = 0x60;
        config[0x60 / 4] = 0x8001;
        config[0x80 / 4] = 0x10;
        config[0x8c / 4] = 0x0411_4104;
        config[0x90 / 4] = 0x1043_0100;
        assert_eq!(
            read_link(|pos| Some(config[pos / 4])),
            Some(Link {
                caps: 0x0411_4104,
                control_status: 0x1043_0100,
            })
        );
        assert_eq!(
            read_link(|pos| (pos != 0x90).then_some(config[pos / 4])),
            None
        );
        for bad in [0x6001, 0x6101, 0xfc01, 0x2001, u32::MAX] {
            config[0x80 / 4] = bad;
            config[0xfc / 4] = 0x10;
            let mut reads = 0;
            assert_eq!(
                read_link(|pos| {
                    reads += 1;
                    assert!(reads <= 4 && pos % 4 == 0 && pos <= 0xfc);
                    Some(config[pos / 4])
                }),
                None
            );
        }
    }

    #[test]
    fn links_and_firmware_are_independent_and_aliases_preserve_order() {
        let indices = [
            3, 4, 5, 6, 7, 8, 9, 10, 0x16, 0x17, 0x30, 0x14, 0x2f, 0x2d, 0x14,
        ];
        let mut data = list(&indices);
        let mut calls = 0;
        let links = || Links {
            gpu: Some(Link {
                caps: 1,
                control_status: 2,
            }),
            root: Some(Link {
                caps: 3,
                control_status: 4,
            }),
        };
        let status = info(&mut data, 0, 0, links, |request| {
            assert!(physical_request(request));
            let index = word(request, 4);
            assert_eq!(index, [GEN, GEN2][calls]);
            calls += 1;
            put(request, 8, if index == GEN { 0x323000 } else { 3 });
            request[12..].fill(0xff);
            true
        });
        assert_eq!(status, OK);
        assert_eq!(calls, 2);
        answers(
            &data,
            &[
                1, 3, 1, 3, 2, 4, 2, 4, 1, 2, 0x323000, 3, 0x323000, 0x323000, 3,
            ],
        );
        for (i, index) in indices.into_iter().enumerate() {
            assert_eq!(word(&data, 4 + i * 8), index);
        }
    }

    #[test]
    fn bad_lists_fail_before_hardware_access() {
        for len in [0, 16, BYTES - 1, BYTES + 1] {
            assert_eq!(
                info(&mut [0; BYTES + 1][..len], 0, 0, || panic!(), |_| panic!()),
                INVALID_PARAM_STRUCT
            );
        }
        for (count, index, error) in [
            (0, 3, INVALID_ARGUMENT),
            (53, 3, INVALID_ARGUMENT),
            (3, 52, INVALID_ARGUMENT),
            (3, 0x8000002d, INVALID_ARGUMENT),
            (3, 0x20, NOT_SUPPORTED),
            (3, 0x2b, NOT_SUPPORTED),
        ] {
            let mut data = list(&[3, GEN, index]);
            put(&mut data, 0, count);
            let before = data;
            assert_eq!(info(&mut data, 0, 0, || panic!(), |_| panic!()), error);
            assert_eq!(data, before);
        }
    }

    #[test]
    fn bad_physical_requests_and_replies_cannot_publish_partial_results() {
        let mut packet = [0; BYTES];
        put(&mut packet, 0, 1);
        put(&mut packet, 4, GEN);
        assert!(physical_request(&packet));
        assert!(!physical_request(&packet[..BYTES - 1]));
        for (offset, value) in [
            (0, 2),
            (4, 0x20),
            (4, 0x2f),
            (4, 0x8000002d),
            (8, 1),
            (416, 1),
        ] {
            let mut malformed = packet;
            put(&mut malformed, offset, value);
            assert!(!physical_request(&malformed));
        }
        let mut data = list(&[1, 4, GEN]);
        let original = data;
        assert_eq!(
            info(&mut data, 0, 0, Links::default, |_| panic!()),
            NOT_SUPPORTED
        );
        assert_eq!(data, original);
        for (offset, value, status) in [
            (0, 0, INVALID_DATA),
            (4, GEN2, INVALID_DATA),
            (8, 0, NOT_SUPPORTED),
        ] {
            let mut data = list(&[1, GEN]);
            let original = data;
            assert_eq!(
                info(
                    &mut data,
                    0,
                    0,
                    || panic!(),
                    |r| {
                        put(r, offset, value);
                        offset != 8
                    }
                ),
                status
            );
            assert_eq!(data, original);
        }
    }
}
