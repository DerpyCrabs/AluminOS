//! Test-only inactive-store faults. No table owner or activation API escapes.
use crate::memory_probe::{PreCase, ProbeError, RejectError, RejectStage};
use aluminos_memory::{
    Manifest, PhysAddr,
    tables::{TableEncoder, TableError, TableId, TableStore, build, required_pages},
};
use core::cell::{Cell, RefCell};

#[derive(Default)]
struct Control {
    armed: Cell<bool>,
    injections: Cell<u32>,
    writes: Cell<usize>,
    failed: Cell<bool>,
}
struct ProbeStore<'a, S> {
    inner: RefCell<&'a mut S>,
    control: &'a Control,
    capacity: usize,
}
impl<S: TableStore> TableStore for ProbeStore<'_, S> {
    fn capacity(&self) -> usize {
        self.capacity
    }
    fn physical_address(&self, id: TableId) -> Result<PhysAddr, TableError> {
        if id.0 >= self.capacity {
            return Err(TableError::Storage);
        }
        self.inner.borrow().physical_address(id)
    }
    fn read(&self, id: TableId, slot: usize) -> Result<u64, TableError> {
        if id.0 >= self.capacity || slot >= 512 {
            return Err(TableError::Storage);
        }
        if self.control.armed.get() && id.0 == 0 && slot == 0 {
            self.control.armed.set(false);
            // Armed only after build. This is a real write to the owned inactive
            // backing; readback below is not a fabricated descriptor response.
            if self.inner.borrow_mut().write(id, slot, 2).is_err() {
                self.control.failed.set(true);
                return Err(TableError::Storage);
            }
            self.control
                .injections
                .set(self.control.injections.get() + 1);
        }
        self.inner.borrow().read(id, slot)
    }
    fn write(&mut self, id: TableId, slot: usize, raw: u64) -> Result<(), TableError> {
        if id.0 >= self.capacity || slot >= 512 {
            return Err(TableError::Storage);
        }
        self.control.writes.set(self.control.writes.get() + 1);
        self.inner.get_mut().write(id, slot, raw)
    }
}

/// Borrow a genuine inactive store and exercise production build/verification.
/// Returns only diagnostic scalars. Even unexpected successful verification
/// drops its owner here; no caller can activate the injected table wrapper.
pub fn reject<S: TableStore, E: TableEncoder, const P: usize, const N: usize>(
    case: PreCase,
    store: &mut S,
    encoder: E,
    manifest: Manifest<N>,
) -> Result<(RejectStage, RejectError, u32), ProbeError> {
    let control = Control::default();
    let capacity = match case {
        PreCase::Capacity => {
            let needed = required_pages::<_, _, P, N>(store, &encoder, &manifest)
                .map_err(|_| ProbeError::Setup)?;
            control.injections.set(1);
            needed.checked_sub(1).ok_or(ProbeError::Setup)?
        }
        PreCase::MalformedTable => store.capacity(),
    };
    let wrapped = ProbeStore {
        inner: RefCell::new(store),
        control: &control,
        capacity,
    };
    let built = build::<_, _, P, N>(wrapped, encoder, manifest);
    match case {
        PreCase::Capacity => {
            if control.writes.get() != 0 {
                return Err(ProbeError::Injection);
            }
            match built {
                Err(TableError::Capacity) => Ok((
                    RejectStage::Build,
                    RejectError::Capacity,
                    control.injections.get(),
                )),
                Err(_) => Err(ProbeError::WrongError),
                Ok(_) => Err(ProbeError::UnexpectedSuccess),
            }
        }
        PreCase::MalformedTable => {
            let inactive = built.map_err(|_| ProbeError::Setup)?;
            control.armed.set(true);
            let verified = inactive.verify();
            if control.failed.get() || control.injections.get() != 1 || control.armed.get() {
                return Err(ProbeError::Injection);
            }
            match verified {
                Err(TableError::Descriptor) => Ok((
                    RejectStage::Verify,
                    RejectError::Descriptor,
                    control.injections.get(),
                )),
                Err(_) => Err(ProbeError::WrongError),
                Ok(_) => Err(ProbeError::UnexpectedSuccess),
            }
        }
    }
}
