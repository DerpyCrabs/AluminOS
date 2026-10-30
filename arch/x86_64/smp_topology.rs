//! Numeric Limine/MADT reconciliation. This grants no CPU or MMIO authority.
//! Logical CPU zero always denotes the BSP; APIC IDs need not be contiguous.
use aluminos_acpi::interrupts::Entry;

pub(crate) const CAPACITY: usize = 64;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Processor {
    pub uid: u32,
    pub apic: u32,
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error {
    Capacity,
    Flags,
    Duplicate,
    MissingBootstrap,
    Mismatch,
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Topology {
    cpus: [Processor; CAPACITY],
    count: usize,
}
impl Topology {
    pub(crate) fn reconcile<'a>(
        bootstrap: u32,
        mp: &[Processor],
        madt: impl IntoIterator<Item = Entry<'a>>,
    ) -> Result<Self, Error> {
        if mp.is_empty() || mp.len() > CAPACITY {
            return Err(Error::Capacity);
        }
        let mut result = Self {
            cpus: [Processor { uid: 0, apic: 0 }; CAPACITY],
            count: 0,
        };
        for entry in madt {
            let (cpu, flags) = match entry {
                Entry::LocalApic { uid, id, flags } => (
                    Processor {
                        uid: uid.into(),
                        apic: id.into(),
                    },
                    flags,
                ),
                Entry::LocalX2Apic { uid, id, flags } => (Processor { uid, apic: id }, flags),
                _ => continue,
            };
            if flags & !3 != 0 {
                return Err(Error::Flags);
            }
            // Online-capable but disabled CPUs are not admitted or hotplugged.
            if flags & 1 == 0 {
                continue;
            }
            if result.count == CAPACITY {
                return Err(Error::Capacity);
            }
            if result.cpus[..result.count]
                .iter()
                .any(|old| old.uid == cpu.uid || old.apic == cpu.apic)
            {
                return Err(Error::Duplicate);
            }
            result.cpus[result.count] = cpu;
            result.count += 1;
        }
        if result.count != mp.len() {
            return Err(Error::Mismatch);
        }
        for (i, cpu) in mp.iter().enumerate() {
            if mp[..i]
                .iter()
                .any(|old| old.uid == cpu.uid || old.apic == cpu.apic)
            {
                return Err(Error::Duplicate);
            }
            if !result.cpus[..result.count].contains(cpu) {
                return Err(Error::Mismatch);
            }
        }
        let bsp = result.cpus[..result.count]
            .iter()
            .position(|cpu| cpu.apic == bootstrap)
            .ok_or(Error::MissingBootstrap)?;
        result.cpus.swap(0, bsp);
        Ok(result)
    }
    pub(crate) fn cpus(&self) -> &[Processor] {
        &self.cpus[..self.count]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lapic(uid: u8, id: u8, flags: u32) -> Entry<'static> {
        Entry::LocalApic { uid, id, flags }
    }
    #[test]
    fn sparse_ids_and_reordered_limine_are_reconciled_with_bsp_first() {
        let mp = [
            Processor { uid: 9, apic: 72 },
            Processor { uid: 3, apic: 4 },
        ];
        let topology =
            Topology::reconcile(4, &mp, [lapic(9, 72, 1), lapic(8, 8, 2), lapic(3, 4, 1)]).unwrap();
        assert_eq!(topology.cpus(), &[mp[1], mp[0]]);
    }
    #[test]
    fn x2apic_ids_are_not_truncated() {
        let cpu = Processor {
            uid: 700,
            apic: 0x1234,
        };
        assert_eq!(
            Topology::reconcile(
                cpu.apic,
                &[cpu],
                [Entry::LocalX2Apic {
                    uid: cpu.uid,
                    id: cpu.apic,
                    flags: 1
                }]
            )
            .unwrap()
            .cpus(),
            &[cpu]
        );
    }
    #[test]
    fn mismatches_and_duplicates_never_admit_a_partial_set() {
        let mp = [Processor { uid: 1, apic: 2 }, Processor { uid: 3, apic: 4 }];
        assert_eq!(
            Topology::reconcile(2, &mp, [lapic(1, 2, 1)]),
            Err(Error::Mismatch)
        );
        assert_eq!(
            Topology::reconcile(2, &mp, [lapic(1, 2, 1), lapic(3, 5, 1)]),
            Err(Error::Mismatch)
        );
        assert_eq!(
            Topology::reconcile(2, &mp, [lapic(1, 2, 1), lapic(3, 4, 4)]),
            Err(Error::Flags)
        );
        assert_eq!(
            Topology::reconcile(99, &mp, [lapic(1, 2, 1), lapic(3, 4, 1)]),
            Err(Error::MissingBootstrap)
        );
        for duplicate in [lapic(1, 4, 1), lapic(3, 2, 1), lapic(1, 2, 1)] {
            assert_eq!(
                Topology::reconcile(2, &mp, [lapic(1, 2, 1), duplicate]),
                Err(Error::Duplicate)
            );
        }
        assert_eq!(
            Topology::reconcile(2, &[mp[0], mp[0]], [lapic(1, 2, 1), lapic(3, 4, 1)]),
            Err(Error::Duplicate)
        );
        assert_eq!(Topology::reconcile(0, &[], []), Err(Error::Capacity));
    }
    #[test]
    fn full_capacity_and_overflow_are_checked() {
        let mp: Vec<_> = (0..64).map(|id| Processor { uid: id, apic: id }).collect();
        let entries = || (0..64).map(|id| lapic(id, id, 1));
        assert_eq!(
            Topology::reconcile(63, &mp, entries())
                .unwrap()
                .cpus()
                .len(),
            64
        );
        assert_eq!(
            Topology::reconcile(0, &mp, entries().chain([lapic(64, 64, 1)])),
            Err(Error::Capacity)
        );
    }
}
