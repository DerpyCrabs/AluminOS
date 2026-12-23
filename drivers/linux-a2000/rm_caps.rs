// SPDX-License-Identifier: GPL-2.0
//! NV0080 legacy GET_CAPS for a single GA106. R615.78.08 ctrl0080fb.h,
//! ctrl0080fifo.h and ctrl0080gr.h define byte tables shared with V2.
//! The caller verifies the DEVICE handle and copies only Reply::bytes()
//! to the nested UserSlice after releasing the registry lock.
#![forbid(unsafe_code)]

const INVALID_ARGUMENT: u32 = 0x1f;
const INVALID_DATA: u32 = 0x25;
const INVALID_PARAM_STRUCT: u32 = 0x3a;
const INVALID_POINTER: u32 = 0x3d;
const NOT_SUPPORTED: u32 = 0x56;

const FB: u32 = 0x801301;
const FIFO: u32 = 0x801701;
const GR: u32 = 0x801102;
const GR_BYTES: usize = 23;
const GR_V2_BYTES: usize = 48;

// Exclude addresses outside even a five-level x86-64 user address space.
// UserSlice performs the actual per-task access check, including LA48.
const USER_END: u64 = (1 << 56) - 4096;

pub(crate) struct Reply {
    pub(crate) ptr: u64,
    table: [u8; GR_BYTES],
    len: usize,
}

impl Reply {
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.table[..self.len]
    }
}

/// Translate the 16-byte legacy descriptor into a fixed, zero-input query.
/// The callback must return true only for a complete matched RM reply.
pub(crate) fn query(
    cmd: u32,
    params: &[u8],
    physical: impl FnOnce(u32, &mut [u8]) -> bool,
) -> Result<Reply, u32> {
    let (v2, len, wire) = match cmd {
        FB => (0x801307, 3, 3),
        FIFO => (0x801713, 2, 2),
        GR => (0x801109, GR_BYTES, GR_V2_BYTES),
        _ => return Err(NOT_SUPPORTED),
    };
    if params.len() != 16 {
        return Err(INVALID_PARAM_STRUCT);
    }
    let size = u32::from_le_bytes(params[..4].try_into().unwrap());
    if size as usize != len {
        return Err(INVALID_ARGUMENT);
    }
    let ptr = u64::from_le_bytes(params[8..].try_into().unwrap());
    if ptr == 0 || ptr > USER_END - len as u64 {
        return Err(INVALID_POINTER);
    }

    // Both R615 entry points call the same per-engine helpers
    // (mem_mgr_ctrl.c, kernel_fifo_ctrl.c and kernel_graphics.c).
    // The user's address and padding are never part of the control payload.
    let mut result = [0; GR_V2_BYTES];
    if !physical(v2, &mut result[..wire]) {
        return Err(NOT_SUPPORTED);
    }
    // GR route starts at 24 and occupies 16 bytes. With no MIG and one
    // GPU, deviceCtrlCmdKGrGetCapsV2 sets bCapsPopulated after filling GR0.
    if cmd == GR && result[40] != 1 {
        return Err(INVALID_DATA);
    }
    let mut table = [0; GR_BYTES];
    table[..len].copy_from_slice(&result[..len]);
    if cmd == FIFO {
        // NV0080_CTRL_FIFO_CAPS_MULTI_VAS_PER_CHANGRP. The physical
        // FIFO has VEIDs, but engine() pins a single PDB per group.
        // Multiple shares of that PDB do not imply multi-VAS support.
        table[1] &= !0x20;
    }
    Ok(Reply { ptr, table, len })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(size: u32, ptr: u64) -> [u8; 16] {
        let mut data = [0xa5; 16];
        data[..4].copy_from_slice(&size.to_le_bytes());
        data[8..].copy_from_slice(&ptr.to_le_bytes());
        data
    }

    #[test]
    fn translates_only_the_table_and_never_forwards_a_pointer() {
        let addr = 0x7fff_1abc_0023;
        for (cmd, v2, len, wire) in [
            (0x801301, 0x801307, 3, 3),
            (0x801701, 0x801713, 2, 2),
            (0x801102, 0x801109, 23, 48),
        ] {
            let p = descriptor(len, addr);
            let reply = query(cmd, &p, |actual, data| {
                assert_eq!((actual, data.len()), (v2, wire));
                assert!(data.iter().all(|&b| b == 0));
                for (i, b) in data.iter_mut().enumerate() {
                    *b = 0xab ^ i as u8;
                }
                if wire == 48 {
                    data[40] = 1;
                }
                true
            })
            .unwrap();
            assert_eq!(reply.ptr, addr);
            assert_eq!(reply.bytes().len(), len as usize);
            for (i, &byte) in reply.bytes().iter().enumerate() {
                let expected = 0xab ^ i as u8;
                let mask = if cmd == FIFO && i == 1 { !0x20 } else { 0xff };
                assert_eq!(byte, expected & mask);
            }
        }
    }

    #[test]
    fn single_pdb_group_does_not_advertise_multi_vas() {
        for (physical, exposed) in [
            ([6, 0x20], [6, 0]),
            ([6, 0], [6, 0]),
            ([0xff, 0xff], [0xff, 0xdf]),
        ] {
            let reply = query(FIFO, &descriptor(2, 0x2000), |_, data| {
                data.copy_from_slice(&physical);
                true
            })
            .unwrap();
            assert_eq!(reply.bytes(), exposed);
        }
    }

    #[test]
    fn invalid_inputs_never_reach_firmware() {
        let reject = |cmd, data: &[u8]| query(cmd, data, |_, _| unreachable!()).err().unwrap();
        for (cmd, len) in [(FB, 3), (FIFO, 2), (GR, 23)] {
            assert_eq!(reject(cmd, &[0; 15]), INVALID_PARAM_STRUCT);
            assert_eq!(reject(cmd, &[0; 17]), INVALID_PARAM_STRUCT);
            for n in [0, len - 1, len + 1, u32::MAX] {
                assert_eq!(reject(cmd, &descriptor(n, 4096)), INVALID_ARGUMENT);
            }
            let last = USER_END - u64::from(len);
            for ptr in [0, last + 1, USER_END, 1 << 63, u64::MAX - 1] {
                assert_eq!(reject(cmd, &descriptor(len, ptr)), INVALID_POINTER);
            }
            assert_eq!(
                query(cmd, &descriptor(len, last), |_, _| false).err(),
                Some(NOT_SUPPORTED)
            );
        }
        assert_eq!(reject(0x801307, &descriptor(3, 4096)), NOT_SUPPORTED);
    }

    #[test]
    fn unsuccessful_or_unpopulated_tables_have_no_user_output() {
        for (cmd, len) in [(FB, 3), (FIFO, 2), (GR, 23)] {
            let result = query(cmd, &descriptor(len, 0x2000), |_, data| {
                data.fill(1);
                false
            });
            assert_eq!(result.err(), Some(NOT_SUPPORTED));
        }
        for flag in [0, 2, 0xff] {
            let result = query(GR, &descriptor(23, 0x2000), |_, data| {
                data[40] = flag;
                true
            });
            assert_eq!(result.err(), Some(INVALID_DATA));
        }
    }
}
