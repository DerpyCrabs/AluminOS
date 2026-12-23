// SPDX-License-Identifier: GPL-2.0
//! GA106 PF channel controls for Nova-owned restricted C56F channels.
//! R615 ctrla06fgpfifo.h, ctrlc36f.h, ctrl906f.h and kernel_channel.c.
//! Keep one State per live channel, serialized with child and notifier teardown.
#![forbid(unsafe_code)]

const INVALID_ARGUMENT: u32 = 0x1f;
const INVALID_DATA: u32 = 0x25;
const INVALID_PARAM_STRUCT: u32 = 0x3a;
const INVALID_STATE: u32 = 0x40;
const NOT_SUPPORTED: u32 = 0x56;
const OBJECT_NOT_FOUND: u32 = 0x57;
const OUT_OF_RANGE: u32 = 0x5b;

const BIND: u32 = 0xa06f0104;
const SCHEDULE: u32 = 0xa06f0103;
const GROUP_SCHEDULE: u32 = 0xa06c0101;
const GROUP_SET_TIMESLICE: u32 = 0xa06c0103;
const GROUP_PREEMPT: u32 = 0xa06c0105;
const GROUP_SET_INTERLEAVE_LEVEL: u32 = 0xa06c0107;
const GROUP_GET_INTERLEAVE_LEVEL: u32 = 0xa06c0108;
const SET_INDEX: u32 = 0xc36f010a;
const GET_TOKEN: u32 = 0xc36f0108;
const GET_CLASS: u32 = 0x906f0101;
pub(crate) const RESET_CHANNEL: u32 = 0x906f0102;
const GR0: u32 = 1;
const NVDEC0: u32 = 0x13;
const NVENC0: u32 = 0x1b;
const OFA0: u32 = 0x33;
const SLOT_BYTES: u64 = 16;

fn word(p: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(p[offset..offset + 4].try_into().unwrap())
}

pub(crate) const GET_CHANNELLIST: u32 = 0x80170d;

/// ctrl0080fifo.h, NV0080_CTRL_FIFO_GET_CHANNELLIST_PARAMS on x86-64.
/// Both arrays hold numChannels NvU32 values. Limit each nested copy
/// to the same 16 KiB as a Nova RM control payload.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ChannelList {
    pub(crate) handles: u64,
    pub(crate) ids: u64,
    pub(crate) bytes: usize,
}

impl ChannelList {
    pub(crate) fn parse(p: &[u8]) -> Result<Self, u32> {
        if p.len() != 24 {
            return Err(INVALID_PARAM_STRUCT);
        }
        let count = word(p, 0) as usize;
        if !(1..=4096).contains(&count) {
            return Err(INVALID_ARGUMENT);
        }
        let bytes = count * 4;
        let handles = u64::from_le_bytes(p[8..16].try_into().unwrap());
        let ids = u64::from_le_bytes(p[16..24].try_into().unwrap());
        for addr in [handles, ids] {
            if addr == 0 || addr.checked_add(bytes as u64).is_none() {
                return Err(0x3d); // NV_ERR_INVALID_POINTER
            }
        }
        Ok(Self { handles, ids, bytes })
    }
}

// NVOS30 uses rpcIdleChannels_v03_00, not the separate DEVICE control.
// One page per direct RPC, including the transport and RM envelopes.
// Firmware must idle the engines even if GP_GET already equals GP_PUT.
pub(crate) const IDLE_RPC: u32 = 22;
const IDLE_HEADER: usize = 12;
const IDLE_ENTRY: usize = 12;
const MAX_IDLE: usize = (4096 - 56 - IDLE_HEADER) / IDLE_ENTRY;

fn idle_flags(flags: u32, timeout: u32) -> bool {
    // NVOS30: SPIN/SLEEP/QUERY/FORCE_BUSY_CHECK, LIST/SINGLE. Support
    // PUSH_BUFFER, CACHE1, GRAPHICS and CE0..3. Never request ELPG or
    // GPU-wide idling. Bound firmware waits to the driver's RPC timeout.
    const ENGINES: u32 = 0x0000_0700 | 0x003c_0000;
    flags & !(ENGINES | 0x13) == 0
        && flags & ENGINES != 0
        && timeout <= 5_000_000
        && (timeout != 0 || flags & 0xf == 2)
}

/// Decoded NVOS30_PARAMETERS. Nested pointers are copied once by the
/// caller, before taking the registry lock. SINGLE ignores all three.
pub(crate) struct Idle {
    pub(crate) client: u32,
    pub(crate) count: usize,
    inline: [u32; 2],
    pub(crate) arrays: Option<[u64; 3]>,
    flags: u32,
    timeout: u32,
}

impl Idle {
    pub(crate) fn parse(p: &[u8]) -> Result<Self, u32> {
        if p.len() != 56 {
            return Err(INVALID_PARAM_STRUCT);
        }
        let flags = word(p, 40);
        let timeout = word(p, 44);
        if !idle_flags(flags, timeout) {
            return Err(0x29);
        }
        let (count, arrays) = if flags & 0x10 != 0 {
            (1, None)
        } else {
            let count = word(p, 12) as usize;
            if count > MAX_IDLE {
                return Err(INVALID_ARGUMENT);
            }
            let arrays = [16, 24, 32].map(|i| u64::from_le_bytes(p[i..i + 8].try_into().unwrap()));
            if count != 0
                && arrays
                    .iter()
                    .any(|&a| a == 0 || a.checked_add(count as u64 * 4).is_none())
            {
                return Err(INVALID_ARGUMENT);
            }
            (count, Some(arrays))
        };
        Ok(Self {
            client: word(p, 0),
            count,
            inline: [word(p, 4), word(p, 8)],
            arrays,
            flags,
            timeout,
        })
    }

    pub(crate) fn rpc_bytes(&self) -> usize {
        IDLE_HEADER + self.count * IDLE_ENTRY
    }

    /// Resolve every tuple before sending one atomic list to the device.
    /// Core owns the physical client/device handles. Leave their slots empty.
    pub(crate) fn execute(
        &self,
        lists: &[u8],
        wire: &mut [u8],
        mut resolve: impl FnMut(u32, u32) -> Result<u32, u32>,
        send: impl FnOnce(u32, &mut [u8]) -> u32,
    ) -> u32 {
        let bytes = self.count * 4;
        let expected = if self.arrays.is_some() { bytes * 3 } else { 0 };
        if lists.len() != expected || wire.len() != self.rpc_bytes() {
            return INVALID_PARAM_STRUCT;
        }
        if self.count == 0 {
            return 0; // R615 RmIdleChannels: an empty LIST has no work.
        }
        wire.fill(0);
        wire[..4].copy_from_slice(&self.flags.to_le_bytes());
        wire[4..8].copy_from_slice(&self.timeout.to_le_bytes());
        wire[8..12].copy_from_slice(&(self.count as u32).to_le_bytes());
        for (index, entry) in wire[IDLE_HEADER..].chunks_exact_mut(IDLE_ENTRY).enumerate() {
            let i = index * 4;
            let [device, channel] = if self.arrays.is_some() {
                if word(lists, i) != self.client {
                    return 0x1b;
                }
                [word(lists, bytes + i), word(lists, 2 * bytes + i)]
            } else {
                self.inline
            };
            let handle = match resolve(device, channel) {
                Ok(h) if h >> 24 == 0xd1 => h,
                Ok(_) | Err(0) => return INVALID_DATA,
                Err(status) => return status,
            };
            entry[8..12].copy_from_slice(&handle.to_le_bytes());
        }
        send(word(wire, IDLE_HEADER + 8), wire)
    }
}

/// R615 g_rpc-structures.h and g_sdk-structures.h. Each entry is
/// (phClient, phDevice, phChannel), including for SINGLE requests.
pub(crate) fn physical_idle(first: u32, wire: &mut [u8], client: u32, device: u32) -> bool {
    if wire.len() < IDLE_HEADER + IDLE_ENTRY || word(wire, IDLE_HEADER + 8) != first {
        return false;
    }
    let count = word(wire, 8) as usize;
    let flags = word(wire, 0);
    if !(1..=MAX_IDLE).contains(&count)
        || wire.len() != IDLE_HEADER + count * IDLE_ENTRY
        || !idle_flags(flags, word(wire, 4))
        || (flags & 0x10 != 0 && count != 1)
        || wire[IDLE_HEADER..]
            .chunks_exact(IDLE_ENTRY)
            .any(|e| e[..8] != [0; 8] || word(e, 8) >> 24 != 0xd1)
    {
        return false;
    }
    for entry in wire[IDLE_HEADER..].chunks_exact_mut(IDLE_ENTRY) {
        entry[..4].copy_from_slice(&client.to_le_bytes());
        entry[4..8].copy_from_slice(&device.to_le_bytes());
    }
    true
}

/// Encode NV906F_CTRL_CMD_RESET_CHANNEL_PARAMS (0x906f0102, 16 bytes) for GSP RC recovery.
pub(crate) fn reset_channel_params(engine: u32, reason: u32) -> [u8; 16] {
    let mut p = [0u8; 16];
    p[0..4].copy_from_slice(&engine.to_le_bytes());
    p[8..12].copy_from_slice(&reason.to_le_bytes());
    p
}

/// Only full transitions on a restricted, bound channel. The registry
/// pins its GPFIFO, USERD, notifier and PDB through physical channel FREE.
/// Do not split enable and runlist submission across requests.
pub(crate) fn physical_request(cmd: u32, p: &[u8]) -> bool {
    match cmd {
        BIND => p.len() == 4 && matches!(word(p, 0), GR0 | 11 | 12 | NVDEC0 | NVENC0 | OFA0),
        SCHEDULE => matches!(p, [0 | 1, 0, 0]),
        0xa06f0112 => p == [0], // UVM STOP_CHANNEL only, bImmediate=false
        RESET_CHANNEL => {
            p.len() == 16
                && matches!(word(p, 0), GR0 | 11 | 12 | NVDEC0 | NVENC0 | OFA0)
                && word(p, 4) == 0
                && word(p, 8) <= 3
                && p[12] <= 1
                && p[13..16] == [0; 3]
        }
        _ => false,
    }
}

/// R615 ctrla06c.h and kernel_channel_group_api.c. The GSP owns the
/// runlist. Send one control to the physical TSG, never a sequence of
/// per-channel toggles. All three commands are input-only.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct GroupControl {
    wire: [u8; 8],
    len: usize,
    pub(crate) enable: bool,
}

impl GroupControl {
    pub(crate) fn parse(cmd: u32, p: &[u8]) -> Result<Self, u32> {
        let mut wire = [0; 8];
        match (cmd, p.len()) {
            (GROUP_SCHEDULE, 3) => {
                // bEnable, bSkipSubmit, bSkipEnable. R615 disallows
                // skipping both steps when enabling a TSG.
                if p.iter().any(|&v| v > 1) || p == [1, 1, 1] {
                    return Err(INVALID_ARGUMENT);
                }
                wire[..3].copy_from_slice(p);
            }
            // NvU64 timesliceUs. Hardware rounding belongs to the GSP.
            (GROUP_SET_TIMESLICE, 8) => wire.copy_from_slice(p),
            (GROUP_PREEMPT, 8) => {
                if p[0] > 1 || p[1] > 1 {
                    return Err(INVALID_ARGUMENT);
                }
                wire[..2].copy_from_slice(&p[..2]);
                // Ignore ABI padding and the unused timeout argument.
                if p[0] == 1 && p[1] == 1 {
                    if word(p, 4) > 1_000_000 {
                        return Err(INVALID_ARGUMENT);
                    }
                    wire[4..].copy_from_slice(&p[4..]);
                }
            }
            (GROUP_SET_INTERLEAVE_LEVEL, 4) => {
                // R615 ctrla06c.h: LOW=0, MEDIUM=1, HIGH=2.
                if word(p, 0) > 2 {
                    return Err(INVALID_ARGUMENT);
                }
                wire[..4].copy_from_slice(p);
            }
            (GROUP_GET_INTERLEAVE_LEVEL, 4) => {
                wire[..4].copy_from_slice(p);
            }
            (
                GROUP_SCHEDULE
                | GROUP_SET_TIMESLICE
                | GROUP_PREEMPT
                | GROUP_SET_INTERLEAVE_LEVEL
                | GROUP_GET_INTERLEAVE_LEVEL,
                _,
            ) => {
                return Err(INVALID_PARAM_STRUCT);
            }
            _ => return Err(NOT_SUPPORTED),
        }
        Ok(Self {
            wire,
            len: p.len(),
            enable: cmd == GROUP_SCHEDULE && wire[0] == 1,
        })
    }

    pub(crate) fn params(&mut self) -> &mut [u8] {
        &mut self.wire[..self.len]
    }

    pub(crate) fn physical(cmd: u32, p: &[u8]) -> bool {
        Self::parse(cmd, p).is_ok_and(|r| &r.wire[..r.len] == p)
    }
}

/// Captured during allocation of a real hardware engine child. The
/// SET_OBJECT operand includes a selector distinct from the NV2080 engine.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Child {
    pub(crate) class: u32,
    pub(crate) engine: u32,
    pub(crate) operand: u32,
}

impl Child {
    pub(crate) fn valid(self) -> bool {
        if self.class == 0x9072 {
            // ENG_SW returns a per-channel software object ID.
            return self.engine == 0x22 && (1..=0xffff).contains(&self.operand);
        }
        self.operand & 0xffff == self.class
            && self.operand >> 16 < 31
            && match self.class {
                0x902d | 0xa140 | 0xc797 | 0xc7c0 => self.engine == GR0,
                0xc7b5 => matches!(self.engine, 9..=18 | 52..=61),
                0xc7b0 => self.engine == NVDEC0,
                0xc7b7 => self.engine == NVENC0,
                0xc7fa => self.engine == OFA0,
                _ => false,
            }
    }

    /// Internal allocation path only. Supply the newly allocated physical
    /// handle, its class and selected physical engine, never an ICD handle.
    pub(crate) fn query(
        handle: u32,
        class: u32,
        engine: u32,
        physical: impl FnOnce(u32, &mut [u8]) -> u32,
    ) -> Result<Self, u32> {
        if handle == 0 {
            return Err(INVALID_ARGUMENT);
        }
        let mut p = [0; 16];
        p[..4].copy_from_slice(&handle.to_le_bytes());
        let status = physical(GET_CLASS, &mut p);
        if status != 0 {
            return Err(status);
        }
        let child = Self {
            class,
            engine,
            operand: word(&p, 4),
        };
        if word(&p, 0) != handle || word(&p, 8) != class || word(&p, 12) != engine || !child.valid()
        {
            return Err(INVALID_DATA);
        }
        Ok(child)
    }
}

/// R615 method_notification.c writes the high timestamp dword first.
/// Store the final status halfword last, after info16, info32 and time.
pub(crate) fn notification(token: u32, nanoseconds: u64) -> [u8; 16] {
    let mut record = [0; 16];
    record[..4].copy_from_slice(&((nanoseconds >> 32) as u32).to_le_bytes());
    record[4..8].copy_from_slice(&(nanoseconds as u32).to_le_bytes());
    record[8..12].copy_from_slice(&token.to_le_bytes());
    record[14..].copy_from_slice(&u16::MAX.to_le_bytes());
    record
}

pub(crate) trait Backend {
    fn physical(&mut self, cmd: u32, p: &mut [u8]) -> u32;
    /// gr_channel::doorbell with subdevice 0x20800179 and the physical
    /// fixed ChID of this channel. GSP's internal token is not a PF token.
    fn token(&mut self) -> Result<u32, u32>;
    /// Minimum of the pinned error context's logical and backed lengths.
    /// Zero means no notifier was provided at allocation.
    fn notifier_bytes(&self) -> u64;
    /// Write one NvNotification at a byte offset within that pin.
    fn notify(&mut self, offset: u64, token: u32) -> u32;
    /// Resolve within this client and channel only. Reject the client
    /// itself with INVALID_ARGUMENT and absent children with OBJECT_NOT_FOUND.
    fn child(&mut self, object: u32) -> Result<Child, u32>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct State {
    bound: bool,
    index: u32,
}

impl State {
    pub(crate) const fn new() -> Self {
        Self {
            bound: false,
            index: 1,
        }
    }

    pub(crate) fn control(&mut self, cmd: u32, p: &mut [u8], backend: &mut impl Backend) -> u32 {
        let len = match cmd {
            BIND | SET_INDEX | GET_TOKEN => 4,
            SCHEDULE => 3,
            GET_CLASS | RESET_CHANNEL => 16,
            _ => return NOT_SUPPORTED,
        };
        if p.len() != len {
            return INVALID_PARAM_STRUCT;
        }
        match cmd {
            BIND | SCHEDULE => {
                if cmd == SCHEDULE && (p.iter().any(|&v| v > 1) || p == [1, 1, 1]) {
                    return INVALID_ARGUMENT;
                }
                if !physical_request(cmd, p) {
                    return NOT_SUPPORTED;
                }
                if cmd == SCHEDULE && !self.bound {
                    return INVALID_STATE;
                }
                let mut wire = [0; 4];
                wire[..len].copy_from_slice(p);
                let status = backend.physical(cmd, &mut wire[..len]);
                if status == 0 && cmd == BIND {
                    self.bound = true;
                }
                status
            }
            RESET_CHANNEL => {
                if !physical_request(cmd, p) {
                    return INVALID_ARGUMENT;
                }
                let mut wire = [0u8; 16];
                wire.copy_from_slice(p);
                let status = backend.physical(cmd, &mut wire);
                if status == 0 {
                    p.copy_from_slice(&wire);
                }
                status
            }
            SET_INDEX => {
                let index = word(p, 0);
                if index == 0 {
                    return INVALID_ARGUMENT; // slot zero belongs to RC errors
                }
                let Some(count) = index.checked_add(1) else {
                    return OUT_OF_RANGE;
                };
                let bytes = backend.notifier_bytes();
                if bytes == 0 {
                    return OBJECT_NOT_FOUND;
                }
                if u64::from(count) * SLOT_BYTES > bytes {
                    return OUT_OF_RANGE;
                }
                self.index = index;
                0
            }
            GET_TOKEN => {
                // CUDA queries the PF token after creating its engines and
                // before scheduling the group. The fixed ChID is already
                // assigned by Core, independent of the later explicit bind.
                let token = match backend.token() {
                    Ok(t) if t & !0x007f_0fff == 0 => t,
                    Ok(_) | Err(0) => return INVALID_DATA,
                    Err(status) => return status,
                };
                let offset = u64::from(self.index) * SLOT_BYTES;
                // R615 tolerates legacy channels with no token slot.
                if offset + SLOT_BYTES <= backend.notifier_bytes() {
                    let status = backend.notify(offset, token);
                    if status != 0 {
                        return status;
                    }
                }
                p.copy_from_slice(&token.to_le_bytes());
                0
            }
            GET_CLASS => {
                let handle = word(p, 0);
                if handle == 0 {
                    return OBJECT_NOT_FOUND;
                }
                let child = match backend.child(handle) {
                    Ok(child) if child.valid() => child,
                    Ok(_) | Err(0) => return INVALID_DATA,
                    Err(status) => return status,
                };
                p[4..8].copy_from_slice(&child.operand.to_le_bytes());
                p[8..12].copy_from_slice(&child.class.to_le_bytes());
                p[12..].copy_from_slice(&child.engine.to_le_bytes());
                0
            }
            _ => NOT_SUPPORTED,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_list_validates_both_nested_u32_arrays_and_allows_aliases() {
        let mut p = [0; 24];
        let addr = 0x7fff_1234_5678u64;
        p[8..16].copy_from_slice(&addr.to_le_bytes());
        p[16..].copy_from_slice(&addr.to_le_bytes());
        assert_eq!(ChannelList::parse(&p[..23]), Err(INVALID_PARAM_STRUCT));
        assert_eq!(ChannelList::parse(&[0; 25]), Err(INVALID_PARAM_STRUCT));
        for n in [0u32, 4097, u32::MAX] {
            p[..4].copy_from_slice(&n.to_le_bytes());
            assert_eq!(ChannelList::parse(&p), Err(INVALID_ARGUMENT));
        }
        p[..4].copy_from_slice(&4096u32.to_le_bytes());
        p[4..8].fill(0xff); // ABI padding
        let list = ChannelList::parse(&p).unwrap();
        assert_eq!((list.handles, list.ids, list.bytes), (addr, addr, 16384));
        for off in [8, 16] {
            for ptr in [0, u64::MAX - 16383] {
                let mut bad = p;
                bad[off..off + 8].copy_from_slice(&ptr.to_le_bytes());
                assert_eq!(ChannelList::parse(&bad), Err(0x3d));
            }
        }
        p[..4].copy_from_slice(&1u32.to_le_bytes());
        p[16..].copy_from_slice(&(addr + 8).to_le_bytes());
        let list = ChannelList::parse(&p).unwrap();
        assert_eq!((list.handles, list.ids, list.bytes), (addr, addr + 8, 4));
    }

    fn idle_params(count: u32, flags: u32) -> [u8; 56] {
        let mut p = [0; 56];
        for (i, v) in [
            CLIENT, 1, 2, count, 0x1000, 0, 0x100c, 0, 0x1018, 0, flags, 5_000_000,
        ]
        .into_iter()
        .enumerate()
        {
            p[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes());
        }
        p
    }

    #[test]
    fn nvos30_list_translates_every_handle_and_propagates_real_idle_status() {
        let req = Idle::parse(&idle_params(3, 0x600)).unwrap();
        assert_eq!(req.arrays, Some([0x1000, 0x100c, 0x1018]));
        let mut lists = [CLIENT, CLIENT, CLIENT, 1, 2, 1, 15, 16, 17]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        let mut wire = vec![0xbe; req.rpc_bytes()];
        let translate = |_: u32, ch: u32| Ok(0xd1000000 | ch);
        for status in [0x65u32, 0x57, 0x1b, 0] {
            let mut sent = false;
            let result = req.execute(&lists, &mut wire, translate, |first, p| {
                sent = true;
                use crate::outputs::{CLIENT, DEVICE};
                use crate::r615_wire::{Error, Request, PAGE};
                assert_eq!(IDLE_RPC, 22);
                assert_eq!(first, 0xd100000f);
                assert_eq!(p.len(), 48);
                assert!(!physical_idle(first + 1, p, CLIENT, DEVICE));
                assert!(!physical_idle(first, &mut p[..47], CLIENT, DEVICE));
                p[16] = 1;
                assert!(!physical_idle(first, p, CLIENT, DEVICE));
                p[16] = 0;
                p[35] = 0xbe;
                assert!(!physical_idle(first, p, CLIENT, DEVICE));
                p[35] = 0xd1;
                assert!(physical_idle(first, p, CLIENT, DEVICE));
                let expected = [
                    0x600u32, 5_000_000, 3, CLIENT, DEVICE, 0xd100000f, CLIENT, DEVICE, 0xd1000010,
                    CLIENT, DEVICE, 0xd1000011,
                ]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>();
                assert_eq!(p, expected.as_slice());
                let rpc = Request::new(IDLE_RPC, 89, p).unwrap();
                let mut packet = vec![0; PAGE];
                assert_eq!(rpc.encode(0, &mut packet), Ok(PAGE));
                assert_eq!(word(&packet, 4), 104);
                assert_eq!(word(&packet, 36), 22);
                assert_eq!(&packet[56..104], expected.as_slice());
                packet[40..44].copy_from_slice(&status.to_le_bytes());
                match rpc.reply(0, &packet) {
                    Ok(_) => 0,
                    Err(Error::Status(s)) => s,
                    other => panic!("unexpected IDLE reply {other:?}"),
                }
            });
            assert!(sent);
            assert_eq!(result, status);
        }
        assert_eq!(
            req.execute(
                &lists,
                &mut wire,
                |_, ch| {
                    if ch == 17 {
                        Err(0x33)
                    } else {
                        translate(1, ch)
                    }
                },
                |_, _| panic!()
            ),
            0x33
        );
        assert_eq!(
            req.execute(&lists, &mut wire, |_, ch| Ok(ch), |_, _| panic!()),
            INVALID_DATA
        );
        lists[8] ^= 1;
        assert_eq!(
            req.execute(&lists, &mut wire, translate, |_, _| panic!()),
            0x1b
        );
    }

    #[test]
    fn nvos30_single_ignores_nested_arrays_and_list_validation_is_bounded() {
        let mut p = idle_params(u32::MAX, 0x610);
        p[16..40].fill(0xff);
        let req = Idle::parse(&p).unwrap();
        assert_eq!(req.arrays, None);
        let mut wire = vec![0; req.rpc_bytes()];
        assert_eq!(
            req.execute(
                &[],
                &mut wire,
                |dev, ch| {
                    assert_eq!((dev, ch), (1, 2));
                    Ok(0xd1000042)
                },
                |first, p| {
                    assert!(physical_idle(
                        first,
                        p,
                        crate::outputs::CLIENT,
                        crate::outputs::DEVICE
                    ));
                    assert_eq!(word(p, 8), 1);
                    assert_eq!(word(p, 20), 0xd1000042);
                    0x65
                }
            ),
            0x65
        );
        assert!(Idle::parse(&p[..55]).is_err());
        let max = Idle::parse(&idle_params(335, 0x600)).unwrap();
        let payload = vec![0; max.rpc_bytes()];
        assert_eq!(
            crate::r615_wire::Request::new(IDLE_RPC, 1, &payload)
                .unwrap()
                .pages(),
            1
        );
        assert!(Idle::parse(&idle_params(336, 0x600)).is_err());
        assert!(Idle::parse(&idle_params(1, 0x620)).is_err());
        assert!(Idle::parse(&idle_params(1, 0x80000600)).is_err());
        let mut bad = idle_params(3, 0x600);
        bad[16..24].fill(0xff);
        assert!(Idle::parse(&bad).is_err());
        let req = Idle::parse(&idle_params(0, 0x600)).unwrap();
        assert_eq!(
            req.execute(
                &[],
                &mut wire[..req.rpc_bytes()],
                |_, _| panic!(),
                |_, _| panic!()
            ),
            0
        );
    }

    const CLIENT: u32 = 0xc1d00014;
    const COPY: u32 = 0xbeefa0b5;
    const CE: Child = Child {
        class: 0xc7b5,
        engine: 11,
        operand: 0x3c7b5,
    };

    struct Mock {
        rpc: Vec<u32>,
        status: u32,
        token: Result<u32, u32>,
        bytes: u64,
        writes: Vec<(u64, u32)>,
    }

    impl Mock {
        fn new() -> Self {
            Self {
                rpc: Vec::new(),
                status: 0,
                token: Ok(0x70008),
                bytes: 64,
                writes: Vec::new(),
            }
        }
    }

    impl Backend for Mock {
        fn physical(&mut self, cmd: u32, p: &mut [u8]) -> u32 {
            assert!(physical_request(cmd, p));
            self.rpc.push(cmd);
            p.fill(0xcc); // transport scratch must never reach caller
            self.status
        }
        fn token(&mut self) -> Result<u32, u32> {
            self.token
        }
        fn notifier_bytes(&self) -> u64 {
            self.bytes
        }
        fn notify(&mut self, offset: u64, token: u32) -> u32 {
            assert!(offset + 16 <= self.bytes);
            self.writes.push((offset, token));
            self.status
        }
        fn child(&mut self, object: u32) -> Result<Child, u32> {
            match object {
                CLIENT => Err(INVALID_ARGUMENT),
                COPY => Ok(CE),
                _ => Err(OBJECT_NOT_FOUND),
            }
        }
    }

    fn bound(hw: &mut Mock) -> State {
        let mut state = State::new();
        let mut p = GR0.to_le_bytes();
        assert_eq!(state.control(BIND, &mut p, hw), 0);
        assert_eq!(p, GR0.to_le_bytes());
        state
    }

    #[test]
    fn tsg_schedule_timeslice_and_preempt_have_distinct_canonical_wires() {
        for (cmd, size) in [(GROUP_SCHEDULE, 3), (GROUP_SET_TIMESLICE, 8), (GROUP_PREEMPT, 8)] {
            for n in [0, size - 1, size + 1] {
                assert_eq!(GroupControl::parse(cmd, &vec![0; n]), Err(INVALID_PARAM_STRUCT));
                assert!(!GroupControl::physical(cmd, &vec![0; n]));
            }
            assert!(!physical_request(cmd, &vec![0; size]));
        }
        for flags in 0..7 {
            let p = [flags & 1, (flags >> 1) & 1, flags >> 2];
            let mut r = GroupControl::parse(GROUP_SCHEDULE, &p).unwrap();
            assert_eq!(r.enable, p[0] != 0);
            assert_eq!(r.params(), p);
            assert!(GroupControl::physical(GROUP_SCHEDULE, &p));
        }
        for p in [[2, 0, 0], [1, 1, 1], [1, 2, 0], [0, 0, 2]] {
            assert_eq!(GroupControl::parse(GROUP_SCHEDULE, &p), Err(INVALID_ARGUMENT));
        }
        let us = 0x1234_5678_9abc_def0u64.to_le_bytes();
        let mut ts = GroupControl::parse(GROUP_SET_TIMESLICE, &us).unwrap();
        assert_eq!(ts.params(), us);
        assert!(!ts.enable);
        let mut p = [1, 1, 0x55, 0xaa, 0, 0, 0, 0];
        p[4..].copy_from_slice(&1_000_000u32.to_le_bytes());
        let mut wait = GroupControl::parse(GROUP_PREEMPT, &p).unwrap();
        assert!(!wait.enable);
        assert!(!GroupControl::physical(GROUP_PREEMPT, &p));
        p[2..4].fill(0);
        assert_eq!(wait.params(), p);
        assert!(GroupControl::physical(GROUP_PREEMPT, &p));
        p[4] += 1;
        assert_eq!(GroupControl::parse(GROUP_PREEMPT, &p), Err(INVALID_ARGUMENT));
        p[1] = 0;
        assert_eq!(GroupControl::parse(GROUP_PREEMPT, &p).unwrap().params(), [1,0,0,0,0,0,0,0]);
        p[0] = 2;
        assert_eq!(GroupControl::parse(GROUP_PREEMPT, &p), Err(INVALID_ARGUMENT));
        assert!(!GroupControl::physical(SCHEDULE, &[1, 0, 0]));
        assert!(!GroupControl::physical(0xa06c0102, &[1, 0, 0, 0]));
    }

    #[test]
    fn exact_r615_envelopes_and_no_group_or_internal_controls() {
        let mut hw = Mock::new();
        let mut state = State::new();
        for (cmd, size) in [
            (BIND, 4),
            (SCHEDULE, 3),
            (SET_INDEX, 4),
            (GET_TOKEN, 4),
            (GET_CLASS, 16),
        ] {
            for n in [0, size - 1, size + 1] {
                assert_eq!(
                    state.control(cmd, &mut [0; 17][..n], &mut hw),
                    INVALID_PARAM_STRUCT
                );
            }
        }
        for cmd in [0xa06c0101, 0xc36f0301, 0x20800179] {
            assert_eq!(state.control(cmd, &mut [0; 3], &mut hw), NOT_SUPPORTED);
        }
        for cmd in [GET_CLASS, GET_TOKEN, SET_INDEX, 0xa06c0101] {
            assert!(!physical_request(cmd, &[0; 3]));
            assert!(!physical_request(cmd, &GR0.to_le_bytes()));
        }
        assert!(physical_request(0xa06f0112, &[0]));
        assert!(!physical_request(0xa06f0112, &[1]));
        let mut rst = reset_channel_params(GR0, 3);
        assert!(physical_request(RESET_CHANNEL, &rst));
        assert_eq!(state.control(RESET_CHANNEL, &mut rst, &mut hw), 0);
        assert_eq!(hw.rpc.pop(), Some(RESET_CHANNEL));
        assert!(!physical_request(RESET_CHANNEL, &reset_channel_params(GR0, 9)));
        assert_eq!(state.control(0xa06f0112, &mut [0], &mut hw), NOT_SUPPORTED);
        assert!(hw.rpc.is_empty());
        assert_eq!(state, State::new());
    }

    #[test]
    fn cuda_token_precedes_group_scheduling() {
        let mut state = State::new();
        let mut hw = Mock::new();
        let mut token = [0; 4];
        assert_eq!(state.control(GET_TOKEN, &mut token, &mut hw), 0);
        assert_eq!(u32::from_le_bytes(token), 0x70008);
        assert_eq!(state.control(SCHEDULE, &mut [1, 0, 0], &mut hw), INVALID_STATE);
        assert_eq!(hw.writes, [(16, 0x70008)]);
        assert!(hw.rpc.is_empty());
    }

    #[test]
    fn bind_failure_and_all_partial_schedule_modes_fail_closed() {
        let mut hw = Mock::new();
        let mut state = State::new();
        assert_eq!(
            state.control(BIND, &mut 13u32.to_le_bytes(), &mut hw),
            NOT_SUPPORTED
        );
        hw.status = 0x65;
        assert_eq!(state.control(BIND, &mut GR0.to_le_bytes(), &mut hw), 0x65);
        assert_eq!(state.control(SCHEDULE, &mut [0; 3], &mut hw), INVALID_STATE);
        assert_eq!(
            state.control(SCHEDULE, &mut [1, 0, 0], &mut hw),
            INVALID_STATE
        );
        hw.status = 0;
        assert_eq!(state.control(BIND, &mut GR0.to_le_bytes(), &mut hw), 0);
        assert_eq!(state.control(SCHEDULE, &mut [1, 0, 0], &mut hw), 0);
        for i in 2u8..8 {
            let mut p = [i & 1, i >> 1 & 1, i >> 2];
            assert!(!physical_request(SCHEDULE, &p));
            assert_ne!(state.control(SCHEDULE, &mut p, &mut hw), 0);
        }
        for mut p in [[2, 0, 0], [0, 2, 0], [0, 0, 0xff]] {
            assert_eq!(state.control(SCHEDULE, &mut p, &mut hw), INVALID_ARGUMENT);
        }
        assert_eq!(state.control(SCHEDULE, &mut [0; 3], &mut hw), 0);
        assert_eq!(hw.rpc, [BIND, BIND, SCHEDULE, SCHEDULE]);
        assert!(hw.writes.is_empty());
    }

    #[test]
    fn notifier_slot_is_per_channel_and_out_of_bounds_never_replaces_it() {
        let mut hw = Mock::new();
        let mut a = bound(&mut hw);
        let mut b = bound(&mut hw);
        assert_eq!(a.control(SET_INDEX, &mut 3u32.to_le_bytes(), &mut hw), 0);
        for (bad, status) in [
            (0, INVALID_ARGUMENT),
            (4, OUT_OF_RANGE),
            (u32::MAX, OUT_OF_RANGE),
        ] {
            assert_eq!(
                a.control(SET_INDEX, &mut bad.to_le_bytes(), &mut hw),
                status
            );
        }
        let mut p = [0xff; 4];
        assert_eq!(a.control(GET_TOKEN, &mut p, &mut hw), 0);
        assert_eq!(word(&p, 0), 0x70008);
        hw.token = Ok(0);
        assert_eq!(b.control(GET_TOKEN, &mut p, &mut hw), 0);
        assert_eq!(p, [0; 4]);
        assert_eq!(hw.writes, [(48, 0x70008), (16, 0)]);
        assert_eq!(hw.rpc, [BIND, BIND]);
        assert_eq!(
            notification(0x70008, 0x0102030405060708),
            [4, 3, 2, 1, 8, 7, 6, 5, 8, 0, 7, 0, 0, 0, 0xff, 0xff]
        );
    }

    #[test]
    fn token_errors_are_not_published_and_short_legacy_pins_are_untouched() {
        let mut hw = Mock::new();
        let mut state = bound(&mut hw);
        let mut p = [0xdd; 4];
        for token in [Ok(0x1000), Ok(0x800000), Err(0x65)] {
            hw.token = token;
            assert_ne!(state.control(GET_TOKEN, &mut p, &mut hw), 0);
            assert_eq!(p, [0xdd; 4]);
        }
        assert!(hw.writes.is_empty());
        hw.token = Ok(0x7f0fff);
        hw.status = 0x40;
        assert_eq!(state.control(GET_TOKEN, &mut p, &mut hw), 0x40);
        assert_eq!(p, [0xdd; 4]);
        for (bytes, status) in [(0, OBJECT_NOT_FOUND), (31, OUT_OF_RANGE)] {
            hw.bytes = bytes;
            assert_eq!(
                state.control(SET_INDEX, &mut 1u32.to_le_bytes(), &mut hw),
                status
            );
            assert_eq!(state.control(GET_TOKEN, &mut p, &mut hw), 0);
            assert_eq!(word(&p, 0), 0x7f0fff);
        }
        assert_eq!(hw.writes, [(16, 0x7f0fff)]);
    }

    #[test]
    fn class_control_keeps_guest_handle_and_uses_owned_child_operand() {
        let mut hw = Mock::new();
        let mut state = bound(&mut hw);
        let mut p = [0xff; 16];
        for (key, status) in [
            (0, OBJECT_NOT_FOUND),
            (CLIENT, INVALID_ARGUMENT),
            (COPY + 1, OBJECT_NOT_FOUND),
        ] {
            p[..4].copy_from_slice(&key.to_le_bytes());
            let old = p;
            assert_eq!(state.control(GET_CLASS, &mut p, &mut hw), status);
            assert_eq!(p, old);
        }
        p[..4].copy_from_slice(&COPY.to_le_bytes());
        assert_eq!(state.control(GET_CLASS, &mut p, &mut hw), 0);
        assert_eq!(
            [0, 4, 8, 12].map(|i| word(&p, i)),
            [COPY, CE.operand, CE.class, CE.engine]
        );
        assert_eq!(hw.rpc, [BIND]);
    }

    #[test]
    fn display_software_id_is_not_a_hardware_class_selector() {
        let child = Child {
            class: 0x9072,
            engine: 0x22,
            operand: 1,
        };
        assert!(child.valid());
        assert!(Child {
            operand: 4,
            ..child
        }
        .valid());
        assert!(!Child {
            operand: 0,
            ..child
        }
        .valid());
        assert!(!Child {
            operand: 0x10000,
            ..child
        }
        .valid());
        assert!(!Child {
            engine: GR0,
            ..child
        }
        .valid());
    }

    #[test]
    fn ofa_bind_and_class_are_limited_to_ga106_instance_zero() {
        assert!(physical_request(BIND, &51u32.to_le_bytes()));
        assert!(!physical_request(BIND, &62u32.to_le_bytes()));
        for engine in [1, 11, 12, 62] {
            let child = Child {
                class: 0xc7fa,
                engine,
                operand: 0xc7fa,
            };
            assert!(!child.valid());
        }
    }

    #[test]
    fn allocation_query_rejects_bad_echoes_classes_selectors_and_engines() {
        for child in [
            CE,
            Child {
                class: 0xc7fa,
                engine: 51,
                operand: 0xc7fa,
            },
            Child {
                class: 0xc797,
                engine: 1,
                operand: 0xc797,
            },
        ] {
            let good = [43, child.operand, child.class, child.engine];
            let query = |values: [u32; 4]| {
                Child::query(43, child.class, child.engine, |cmd, p| {
                    assert_eq!(cmd, GET_CLASS);
                    assert_eq!(word(p, 0), 43);
                    assert_eq!(p[4..], [0; 12]);
                    for (dst, v) in p.chunks_exact_mut(4).zip(values) {
                        dst.copy_from_slice(&v.to_le_bytes());
                    }
                    0
                })
            };
            assert_eq!(query(good), Ok(child));
            for i in 0..4 {
                let mut bad = good;
                bad[i] ^= 1;
                assert_eq!(query(bad), Err(INVALID_DATA));
            }
            let mut bad = good;
            bad[1] |= 31 << 16;
            assert_eq!(query(bad), Err(INVALID_DATA));
        }
    }
}
