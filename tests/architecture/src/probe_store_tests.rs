use crate::{
    memory_probe::{PreCase, ProbeError, RejectError, RejectStage},
    probe_store::reject,
};
use aluminos_memory::{
    Manifest, Mapping, MemoryKind, Permissions, PhysAddr, PhysRange, VirtAddr, VirtRange, tables::*,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use crate::arm_paging as arm_format;
use crate::x86_paging as x86_format;
struct Store {
    pages: Rc<RefCell<Vec<[u64; 512]>>>,
    writes: Rc<Cell<usize>>,
    deny_injection: bool,
}
impl TableStore for Store {
    fn capacity(&self) -> usize {
        self.pages.borrow().len()
    }
    fn physical_address(&self, id: TableId) -> Result<PhysAddr, TableError> {
        if id.0 >= self.capacity() {
            return Err(TableError::Storage);
        }
        Ok(PhysAddr::new((id.0 as u64 + 1) * 4096))
    }
    fn read(&self, id: TableId, slot: usize) -> Result<u64, TableError> {
        self.pages
            .borrow()
            .get(id.0)
            .and_then(|p| p.get(slot))
            .copied()
            .ok_or(TableError::Storage)
    }
    fn write(&mut self, id: TableId, slot: usize, raw: u64) -> Result<(), TableError> {
        if self.deny_injection && raw == 2 {
            return Err(TableError::Storage);
        }
        let mut pages = self.pages.borrow_mut();
        *pages
            .get_mut(id.0)
            .and_then(|p| p.get_mut(slot))
            .ok_or(TableError::Storage)? = raw;
        self.writes.set(self.writes.get() + 1);
        Ok(())
    }
}
fn manifest() -> Manifest<1> {
    let mut m = Manifest::new();
    m.insert(
        Mapping::new(
            VirtRange::new(VirtAddr::new(0x400000), 4096).unwrap(),
            PhysRange::new(PhysAddr::new(0x100000), 4096).unwrap(),
            Permissions::ReadWrite,
            MemoryKind::Normal,
        )
        .unwrap(),
    )
    .unwrap();
    m
}
fn exercise<E: TableEncoder + Copy>(format: E) {
    for case in [PreCase::Capacity, PreCase::MalformedTable] {
        let pages = Rc::new(RefCell::new(vec![[0u64; 512]; 16]));
        let writes = Rc::new(Cell::new(0));
        let mut store = Store {
            pages: pages.clone(),
            writes: writes.clone(),
            deny_injection: false,
        };
        let result = reject::<_, _, 16, 1>(case, &mut store, format, manifest()).unwrap();
        assert_eq!(result.2, 1);
        match case {
            PreCase::Capacity => {
                assert_eq!(
                    (result.0, result.1),
                    (RejectStage::Build, RejectError::Capacity)
                );
                assert_eq!(writes.get(), 0);
            }
            PreCase::MalformedTable => {
                assert_eq!(
                    (result.0, result.1),
                    (RejectStage::Verify, RejectError::Descriptor)
                );
                assert_eq!(pages.borrow()[0][0], 2);
            }
        }
        // A selected diagnostic borrows the inactive boot arena. The normal
        // builder must reconstruct and verify every reachable page in it.
        build::<_, _, 16, 1>(store, format, manifest())
            .unwrap().verify().unwrap();
    }
    let mut store = Store {
        pages: Rc::new(RefCell::new(vec![[0; 512]; 16])),
        writes: Rc::new(Cell::new(0)),
        deny_injection: true,
    };
    assert!(matches!(
        reject::<_, _, 16, 1>(PreCase::MalformedTable, &mut store, format, manifest()),
        Err(ProbeError::Injection)
    ));
}
#[test]
fn rejects_with_real_arm_format() {
    exercise(
        arm_format::Format::new(arm_format::Snapshot {
            physical_bits: 48,
            mair: 0xff,
            normal_slot: 0,
            device_slot: 1,
            tcr: 0x5_b510_3510,
            sctlr: 1,
        })
        .unwrap(),
    );
}
#[test]
fn rejects_with_real_x86_format() {
    exercise(
        x86_format::Format::new(x86_format::Snapshot {
            physical_bits: 48,
            pat: 6,
            normal_slot: 0,
            device_slot: 1,
            nx: true,
            pat_supported: true,
            cr0: (1 << 31) | (1 << 16) | 1,
            cr4: 1 << 5,
            efer: (1 << 8) | (1 << 10) | (1 << 11),
            uniform_wb_mtrrs: true,
        })
        .unwrap(),
    );
}
