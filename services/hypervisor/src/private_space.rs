//! A private, contiguous guest window at an address reserved by the host.
//! Guest RAM, guest page tables and EPT occupy disjoint parts of one lease.
//! VMX control pages are outside that lease.
use crate::ept::{EptEntry, EptError, EptMemoryType, EptPermissions, EptPointer, indices};

const PAGE: usize = 4096;
const MASK: u64 = 0x000f_ffff_ffff_f000;
const NX: u64 = 1 << 63;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    Absent,
    Read,
    Data,
    Code,
}

#[derive(Debug)]
pub struct PrivateSpace {
    va: u64,
    pages: usize,
    guest_end: usize,
    total: usize,
}

pub struct Roots {
    pub cr3: u64,
    pub ept: EptPointer,
}

// One root and one child table for each distinct prefix. Including holes
// here gives a strict upper bound even at a 512 GiB boundary.
fn tables(first: u64, last: u64) -> usize {
    1 + [39, 30, 21]
        .into_iter()
        .map(|shift| ((last >> shift) - (first >> shift) + 1) as usize)
        .sum::<usize>()
}

struct Writer<'a> {
    bytes: &'a mut [u8],
    base: u64,
    used: usize,
    link_flags: u64,
}

impl Writer<'_> {
    fn insert(&mut self, address: u64, leaf: u64) -> Result<(), EptError> {
        let mut table = 0;
        for (depth, index) in indices(address).into_iter().enumerate() {
            let at = table + 8 * index;
            let slot: &mut [u8; 8] = self
                .bytes
                .get_mut(at..at + 8)
                .ok_or(EptError::OutOfFrames)?
                .try_into()
                .unwrap();
            let entry = u64::from_le_bytes(*slot);
            if depth == 3 {
                if entry != 0 {
                    return Err(EptError::Conflict);
                }
                *slot = leaf.to_le_bytes();
            } else if entry == 0 {
                table = self.used;
                self.used += PAGE;
                *slot = (self.base + table as u64 | self.link_flags).to_le_bytes();
            } else {
                table = ((entry & MASK) - self.base) as usize;
            }
        }
        Ok(())
    }
}

impl PrivateSpace {
    pub fn new(va: u64, pages: usize) -> Result<Self, EptError> {
        let bytes = pages.checked_mul(PAGE).ok_or(EptError::Address)?;
        if pages == 0
            || va < 65536
            || va % PAGE as u64 != 0
            || va.checked_add(bytes as u64).is_none_or(|end| end > 1 << 47)
        {
            return Err(EptError::Address);
        }
        let guest_end = pages + tables(va, va + bytes as u64 - 1);
        let total = guest_end + tables(0, (guest_end * PAGE - 1) as u64);
        Ok(Self {
            va,
            pages,
            guest_end,
            total,
        })
    }
    pub fn pages(&self) -> usize {
        self.total
    }
    pub fn install(
        &self,
        hpa: u64,
        lease: &mut [u8],
        access: &[Access],
    ) -> Result<Roots, EptError> {
        if access.len() != self.pages
            || lease.len() != self.total * PAGE
            || hpa
                .checked_add(lease.len() as u64)
                .is_none_or(|end| end > 1 << 52)
        {
            return Err(EptError::Address);
        }
        let cr3 = (self.pages * PAGE) as u64;
        let ept = EptPointer::new(hpa + (self.guest_end * PAGE) as u64)?;
        let (_, tables) = lease.split_at_mut(self.pages * PAGE);
        tables.fill(0);
        let (guest, nested) = tables.split_at_mut((self.guest_end - self.pages) * PAGE);
        // Pre-set accessed/dirty so the processor never writes guest paging structures.
        let mut guest = Writer {
            bytes: guest,
            base: cr3,
            used: PAGE,
            link_flags: 0x27,
        };
        let mut nested = Writer {
            bytes: nested,
            base: ept.0 & MASK,
            used: PAGE,
            link_flags: 7,
        };
        for n in 0..self.guest_end {
            let mode = access.get(n).copied().unwrap_or(Access::Read);
            if mode == Access::Absent {
                continue;
            }
            let gpa = (n * PAGE) as u64;
            let write = mode == Access::Data;
            let execute = mode == Access::Code;
            if n < self.pages {
                let pte = gpa | 0x25 | if write { 0x42 } else { 0 } | if execute { 0 } else { NX };
                guest.insert(self.va + gpa, pte)?;
            }
            nested.insert(
                gpa,
                EptEntry::leaf(
                    hpa + gpa,
                    false,
                    EptPermissions {
                        read: true,
                        write,
                        execute,
                    },
                    EptMemoryType::WriteBack,
                )?
                .0,
            )?;
        }
        Ok(Roots { cr3, ept })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    fn walk(lease: &[u8], base: u64, root: u64, va: u64) -> Option<u64> {
        let mut entry = root;
        for index in indices(va) {
            let pos = ((entry & MASK) - base) as usize + 8 * index;
            entry = u64::from_le_bytes(lease.get(pos..pos + 8)?.try_into().ok()?);
            if entry & 1 == 0 {
                return None;
            }
        }
        Some(entry)
    }
    #[test]
    fn guest_boundaries_tables_and_ept_permissions() {
        for va in [
            65536,
            (1 << 21) - 4096,
            (1 << 30) - 4096,
            (1 << 39) - 4096,
            (1 << 47) - 16384,
        ] {
            let hpa = 0x1_0000_0000;
            let plan = PrivateSpace::new(va, 4).unwrap();
            let mut lease = vec![0xab; plan.pages() * PAGE];
            let roots = plan
                .install(
                    hpa,
                    &mut lease,
                    &[Access::Code, Access::Absent, Access::Data, Access::Read],
                )
                .unwrap();
            assert!(lease[..4 * PAGE].iter().all(|&b| b == 0xab));
            let cpu = |va| walk(&lease, 0, roots.cr3, va);
            let ept = |gpa| walk(&lease, hpa, roots.ept.0, gpa);
            assert_eq!(cpu(va - 4096), None);
            assert_eq!(cpu(va), Some(0x25));
            assert_eq!(cpu(va + 4096), None);
            assert_eq!(cpu(va + 8192), Some(NX | 8192 | 0x67));
            assert_eq!(cpu(va + 12288), Some(NX | 12288 | 0x25));
            assert_eq!(cpu(va + 16384), None);
            assert_eq!(ept(0), Some(hpa | 0x35));
            assert_eq!(ept(4096), None);
            assert_eq!(ept(8192), Some(hpa | 8192 | 0x33));
            for n in 3..plan.guest_end {
                let gpa = (n * PAGE) as u64;
                assert_eq!(ept(gpa), Some(hpa + gpa | 0x31));
            }
            assert_eq!(ept((plan.guest_end * PAGE) as u64), None);
        }
    }
    #[test]
    fn rejects_invalid_leases_before_writing() {
        assert!(PrivateSpace::new(0, 1).is_err());
        assert!(PrivateSpace::new(65536, usize::MAX).is_err());
        assert!(PrivateSpace::new((1 << 47) - 4096, 2).is_err());
        let plan = PrivateSpace::new(65536, 1).unwrap();
        let mut lease = vec![7; plan.pages() * PAGE];
        assert!(plan.install(3, &mut lease, &[Access::Read]).is_err());
        assert!(plan.install(0, &mut lease, &[]).is_err());
        assert!(plan.install(0, &mut lease[1..], &[Access::Data]).is_err());
        assert!(lease.iter().all(|&b| b == 7));
    }
}
