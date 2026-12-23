// SPDX-License-Identifier: GPL-2.0
//! Read-only R615 GA106 non-replayable MMU fault diagnostics. Firmware
//! owns GET and all BAR2 mappings. Never inspect a neighboring ring slot.
#![forbid(unsafe_code)]

#[cfg(not(test))]
use super::display::gpu_vm as vm;
#[cfg(test)]
#[allow(dead_code)]
#[rustfmt::skip]
#[path = "../../kernel/src/nvidia/nvidia_gpu_vm.rs"]
mod vm;

const PAGE: u64 = 4096;
const ENTRY: u64 = 32; // NVC369_BUF_SIZE
const MASK: u64 = 0x1_ffff_ff00; // VER2 VID bits 32:8
const PTR: u32 = 0x000f_ffff;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Error {
    Register,
    Ring,
    Changed,
    Bounds(u8),
    Directory(u8),
    Leaf,
    Read,
    Occupied,
    Cleared,
    Instance,
    Packet,
}
type Check<T> = core::result::Result<T, Error>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Ring {
    base: u64,
    count: u32,
    get: u32,
}

impl Ring {
    // dev_vm.h, NV_VIRTUAL_FUNCTION_PRIV_MMU_FAULT_BUFFER_* (index 0).
    // Only the empty, enabled, non-overflowed ring is unambiguous. GSP
    // uses PDE3[1] for its CPU-invisible BAR2 mappings (kern_bus.c).
    fn parse([lo, hi, get, put, size]: [u32; 5]) -> Check<Self> {
        let base = (u64::from(hi) << 32) | u64::from(lo);
        let count = size & PTR;
        if size >> 31 == 0
            || size & !(0xe000_0000 | PTR) != 0
            || count < 2
            || get != put
            || get >= count
            || base & (PAGE - 1) != 0
            || base >> 47 != 1
            || base + u64::from(count) * ENTRY > 1 << 48
        {
            return Err(Error::Ring);
        }
        Ok(Self { base, count, get })
    }

    fn advanced_once(self, after: Self) -> bool {
        self.base == after.base
            && self.count == after.count
            && after.get == (self.get + 1) % self.count
    }
}

#[derive(Clone, Copy)]
struct Space {
    root: u64,
    start: u64,
    end: u64,
}

impl Space {
    // Only the specific BAR2 translation for this slot, in unprotected
    // firmware FB. Reject large pages, system/peer memory, aliases with
    // table storage and unsupported encodings instead of guessing.
    fn translate(self, ring: Ring, mut read: impl FnMut(u64) -> Check<u64>) -> Check<u64> {
        let va = ring.base + u64::from(ring.get) * ENTRY;
        let mut table = self.root;
        let mut seen = [0; 5];
        for (i, shift) in [47, 38, 29, 21, 12].into_iter().enumerate() {
            if table < self.start
                || table & (PAGE - 1) != 0
                || table.checked_add(PAGE).is_none_or(|v| v > self.end)
                || seen[..i].contains(&table)
            {
                return Err(Error::Bounds(shift));
            }
            seen[i] = table;
            let index = (va >> shift) & 511;
            let at = if shift == 21 {
                let dual = table + (index & 255) * 16;
                if read(dual)? != 0 {
                    return Err(Error::Directory(shift));
                }
                dual + 8
            } else {
                table + index * 8
            };
            let raw = read(at)?;
            if shift == 12 {
                // A writable, uncompressed FB leaf. Allow VOL, PRIVILEGE,
                // ATOMIC_DISABLE. Reject encrypted and peer mappings.
                if raw & !(MASK | 0xa8) != 1 {
                    return Err(Error::Leaf);
                }
                let page = (raw & MASK) << 4;
                if page < self.start || page + PAGE > self.end || seen.contains(&page) {
                    return Err(Error::Bounds(0));
                }
                return Ok(page + va % PAGE);
            }
            table = vm::vram_directory(raw, self.end)
                .map_err(|_| Error::Directory(shift))?
                .ok_or(Error::Directory(shift))?;
        }
        Err(Error::Directory(0))
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Fault {
    address: u64,
    stamp: u64,
    engine: u32,
    info: u32,
}

impl Fault {
    // C369: the VA is page-aligned. A cleared VALID bit can leave only
    // circumstantial evidence, even when the channel and timestamp match.
    fn decode([inst, addr, stamp, status]: [u64; 4], expected: u64) -> Check<Self> {
        if [inst, addr, stamp, status] == [0; 4] {
            return Err(Error::Cleared);
        }
        if inst & 0x300 != 0 || inst & !(PAGE - 1) != expected || expected == 0 {
            return Err(Error::Instance);
        }
        let info = (status >> 32) as u32;
        // No physical accesses, replayable or protected faults.
        if stamp == 0 || stamp == u64::MAX || info & ((1 << 7) | (1 << 19) | (1 << 29)) != 0 {
            return Err(Error::Packet);
        }
        Ok(Self {
            address: addr & !(PAGE - 1),
            stamp,
            engine: status as u32 & 511,
            info,
        })
    }
}

// Read the next empty slot once during channel setup. After a timeout
// require a one-slot cursor advance, the same translation and stable
// cursors. No polling, mapping changes, or extra work per successful EXEC.
struct Snapshot {
    space: Space,
    ring: Ring,
    physical: u64,
}

impl Snapshot {
    fn begin(
        space: Space,
        mut ring: impl FnMut() -> Check<Ring>,
        mut read: impl FnMut(u64) -> Check<u64>,
    ) -> Check<Self> {
        let before = ring()?;
        let physical = space.translate(before, &mut read)?;
        let snap = Self {
            space,
            ring: before,
            physical,
        };
        if snap.sample(before, &mut ring, &mut read)? != [0; 4] {
            return Err(Error::Occupied);
        }
        Ok(snap)
    }

    fn sample(
        &self,
        current: Ring,
        mut ring: impl FnMut() -> Check<Ring>,
        mut read: impl FnMut(u64) -> Check<u64>,
    ) -> Check<[u64; 4]> {
        if self.space.translate(self.ring, &mut read)? != self.physical || ring()? != current {
            return Err(Error::Changed);
        }
        let mut data = [0; 4];
        for (i, word) in data.iter_mut().enumerate() {
            *word = read(self.physical + i as u64 * 8)?;
        }
        if self.space.translate(self.ring, read)? != self.physical || ring()? != current {
            return Err(Error::Changed);
        }
        Ok(data)
    }

    fn fault(
        &self,
        instance: u64,
        mut ring: impl FnMut() -> Check<Ring>,
        read: impl FnMut(u64) -> Check<u64>,
    ) -> Check<Fault> {
        let current = ring()?;
        if !self.ring.advanced_once(current) {
            return Err(Error::Changed);
        }
        Fault::decode(self.sample(current, ring, read)?, instance)
    }
}

#[cfg(not(test))]
pub(super) use linux::{probe, Probe};

#[cfg(not(test))]
mod linux {
    use super::{Check, Error, Ring, Snapshot, Space};
    use crate::{api::ExecRange, driver::Bar0, gsp::cmdq::Cmdq, mm::GpuMm};
    use kernel::{io::Io, pr_err, pr_info};

    pub(in super::super) struct Probe(Snapshot);

    fn ring(bar: Bar0<'_>) -> Check<Ring> {
        let mut words = [0; 5];
        for (i, w) in words.iter_mut().enumerate() {
            *w = bar
                .try_read32(0xb83000 + 4 * i)
                .map_err(|_| Error::Register)?;
        }
        Ring::parse(words)
    }

    #[inline(never)]
    pub(in super::super) fn probe(
        q: &Cmdq<'_>,
        bar: Bar0<'_>,
        mm: &mut GpuMm<'_>,
    ) -> Option<Probe> {
        let (root, start, end) = q.fault_space_615()?;
        let space = Space { root, start, end };
        match Snapshot::begin(
            space,
            || ring(bar),
            |a| mm.sample_vram(a).map_err(|_| Error::Read),
        ) {
            Ok(s) => {
                pr_info!(
                    "GA106 R615 BAR2 fault probe armed slot={} count={}\n",
                    s.ring.get,
                    s.ring.count
                );
                Some(Probe(s))
            }
            Err(e) => {
                pr_info!(
                    "GA106 R615 BAR2 fault probe unavailable {:?} reserved={:#x}..{:#x}\n",
                    e,
                    start,
                    end
                );
                None
            }
        }
    }

    impl Probe {
        #[inline(never)]
        pub(in super::super) fn report(
            &self,
            bar: Bar0<'_>,
            mm: &mut GpuMm<'_>,
            instance: u64,
            ranges: &[ExecRange],
        ) {
            match self.0.fault(
                instance,
                || ring(bar),
                |a| mm.sample_vram(a).map_err(|_| Error::Read),
            ) {
                Ok(f) => {
                    let i = ranges.partition_point(|r| r.va.saturating_add(r.bytes) <= f.address);
                    let hit = ranges
                        .get(i)
                        .filter(|r| r.va <= f.address)
                        .map(|r| (r.va, r.bytes, r.offset, r.kind));
                    pr_err!("GA106 R615 BAR2 fault slot={} valid={} candidate_va={:#x} stamp={} engine={:#x} info={:#x} insertion={} range={:x?}\n",
                        self.0.ring.get, f.info >> 31, f.address, f.stamp, f.engine, f.info, i, hit);
                }
                Err(e) => pr_err!(
                    "GA106 R615 BAR2 fault slot={} unavailable {:?}\n",
                    self.0.ring.get,
                    e
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SPACE: Space = Space {
        root: 0x1000,
        start: 0x1000,
        end: 0x8000,
    };
    const CH: u64 = 0x1_2214_6000;
    const FAULT: [u64; 4] = [CH, 0x2_0123_4000, 0xdead_beef, 0x0112_0402_0000_0004];

    fn ring(get: u32) -> Ring {
        Ring::parse([0x1000, 0x8000, get, get, 0xe000_9061]).unwrap()
    }

    fn tables(a: u64) -> u64 {
        // Every other address, including other root/PTE entries, is forbidden.
        match a {
            0x1008 => 0x202,
            0x2000 => 0x302,
            0x3000 => 0x402,
            0x4000 => 0,
            0x4008 => 0x50a,
            0x5008 => 0x629,
            _ => panic!("read outside the fault's BAR2 translation: {a:#x}"),
        }
    }

    fn view(packet: [u64; 4]) -> impl Fn(u64) -> Check<u64> {
        move |a| {
            assert_eq!(a % 8, 0);
            Ok(if (0x6000..0x6020).contains(&a) {
                packet[(a - 0x6000) as usize / 8]
            } else {
                tables(a)
            })
        }
    }

    #[test]
    fn only_a_single_consumed_slot_can_yield_a_candidate() {
        let s = Snapshot::begin(SPACE, || Ok(ring(0)), view([0; 4])).unwrap();
        let f = s.fault(CH, || Ok(ring(1)), view(FAULT)).unwrap();
        assert_eq!(
            f,
            Fault {
                address: FAULT[1],
                stamp: FAULT[2],
                engine: 4,
                info: 0x0112_0402
            }
        );
        assert_eq!(
            s.fault(CH, || Ok(ring(1)), view([0; 4])),
            Err(Error::Cleared)
        );
        assert_eq!(
            s.fault(CH + PAGE, || Ok(ring(1)), view(FAULT)),
            Err(Error::Instance)
        );
        for next in [0, 2] {
            assert_eq!(
                s.fault(CH, || Ok(ring(next)), |_| panic!()),
                Err(Error::Changed)
            );
        }
        assert!(ring(0x9060).advanced_once(ring(0)));
        assert!(matches!(
            Snapshot::begin(SPACE, || Ok(ring(0)), view(FAULT)),
            Err(Error::Occupied)
        ));
    }

    #[test]
    fn skip_ambiguous_registers() {
        assert!(matches!(
            Snapshot::begin(SPACE, || Err(Error::Register), |_| panic!()),
            Err(Error::Register)
        ));
        assert!(matches!(
            Snapshot::begin(SPACE, || Ok(ring(0)), |_| Err(Error::Read)),
            Err(Error::Read)
        ));
        let regs = [0x1000, 0x8000, 0, 0, 0xe000_9061];
        for (i, v) in [
            (0, 1),
            (1, 0),
            (1, 0x10000),
            (2, 1),
            (3, 1),
            (4, 0),
            (4, 0x8000_0001),
            (4, u32::MAX),
        ] {
            let mut r = regs;
            r[i] = v;
            assert_eq!(Ring::parse(r), Err(Error::Ring));
        }
        assert!(Ring::parse([0xffff_f000, 0xffff, 0, 0, 0xe000_9061]).is_err());
    }

    #[test]
    fn reject_other_apertures_and_out_of_bounds_before_slot_access() {
        for (at, v) in [
            (0x1008, 0x206),
            (0x1008, 0x102),
            (0x4000, 0x702),
            (0x4008, 0x802),
            (0x5008, 0x605),
            (0x5008, 0x621 | (1 << 33)),
            (0x5008, 0x401),
            (0x5008, 0x801),
            (0x5008, 0),
            (0x5008, 0x611),
        ] {
            assert!(SPACE
                .translate(ring(0), |a| Ok(if a == at { v } else { tables(a) }))
                .is_err());
        }
        let space = Space {
            start: 0x2000,
            ..SPACE
        };
        assert_eq!(
            space.translate(ring(0), |_| panic!()),
            Err(Error::Bounds(47))
        );
        assert_eq!(SPACE.translate(ring(127), |a| Ok(tables(a))), Ok(0x6fe0));
    }

    #[test]
    fn detect_rebinding_and_cursor_changes_before_trusting_data() {
        let s = Snapshot::begin(SPACE, || Ok(ring(0)), view([0; 4])).unwrap();
        assert_eq!(
            s.fault(
                CH,
                || Ok(ring(1)),
                |a| Ok(if a == 0x5008 { 0x701 } else { tables(a) })
            ),
            Err(Error::Changed)
        );
        let mut cursor = [1, 1, 2].into_iter();
        assert_eq!(
            s.fault(CH, || Ok(ring(cursor.next().unwrap())), view(FAULT)),
            Err(Error::Changed)
        );
        for bit in [7, 19, 29] {
            let mut p = FAULT;
            p[3] |= 1 << (32 + bit);
            assert_eq!(Fault::decode(p, CH), Err(Error::Packet));
        }
    }
}
