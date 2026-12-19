//! A private, contiguous guest window at an address reserved by the host.
//! Guest RAM, guest page tables and EPT occupy disjoint parts of one lease.
//! VMX control pages are outside that lease.
use crate::ept::{EptError, EptPointer, check_status};
use crate::hv_ffi::{HvSpace, hv_install, hv_plan};
use alloc::vec::Vec;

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
    layout: HvSpace,
}

pub struct Roots {
    pub cr3: u64,
    pub ept: EptPointer,
}

impl PrivateSpace {
    pub fn new(va: u64, pages: usize) -> Result<Self, EptError> {
        let plan = hv_plan(va, pages as u64);
        check_status(plan.status)?;
        Ok(Self {
            va,
            pages,
            layout: plan,
        })
    }
    pub fn pages(&self) -> usize {
        self.layout.pages as usize
    }
    pub fn install(
        &self,
        hpa: u64,
        lease: &mut [u8],
        access: &[Access],
    ) -> Result<Roots, EptError> {
        if access.len() != self.pages {
            return Err(EptError::Address);
        }
        let modes: Vec<_> = access.iter().map(|&mode| mode as u8).collect();
        let roots = hv_install(self.va, hpa, lease, &modes);
        check_status(roots.status)?;
        Ok(Roots {
            cr3: roots.cr3,
            ept: EptPointer(roots.ept),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ept::indices;
    use alloc::vec;
    const PAGE: usize = 4096;
    const MASK: u64 = 0x000f_ffff_ffff_f000;
    const NX: u64 = 1 << 63;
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
            let guest_end = plan.layout.guest_end as usize;
            for n in 3..guest_end {
                let gpa = (n * PAGE) as u64;
                assert_eq!(ept(gpa), Some(hpa + gpa | 0x31));
            }
            assert_eq!(ept((guest_end * PAGE) as u64), None);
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
