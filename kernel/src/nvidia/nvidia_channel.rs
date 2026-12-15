//! The retained device owner serializes these operations with USERD and display
//! publication. No DerpL lock spans a hardware access or a second ABI call.
#![forbid(unsafe_code)]
use super::Error;
use crate::derpl_bridge as core_queue;
use alloc::vec::Vec;
use aluminos_acpi::host::HostError;
use core::sync::atomic::{AtomicU64, Ordering};

pub(super) const GR: usize = 0;
pub(super) const COPY: usize = 1;
pub(super) const VIDEO: usize = 2;
const LIMIT: usize = 128;
static GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Key {
    Bo(u64),      // VM identity, shared by every view of the allocation
    Pitch(u64),   // physical address, survives client VA renewal
    Scratch(u64), // physical address, handed from CE to GR
    Input,
    Readback,
}

struct Import {
    key: Key,
    tag: u64,
    cookie: u64,
    current: u32,
    pending: u32,
}

pub(super) struct Ledger {
    pub epoch: u64,
    occupied: u128,
    imports: Vec<Import>,
}

impl Ledger {
    pub fn open() -> Result<Self, Error> {
        let mut imports = Vec::new();
        imports.try_reserve_exact(LIMIT).map_err(|_| HostError::NoMemory)?;
        let epoch = core_queue::nvc_open(512);
        if epoch == 0 { return Err(HostError::Denied.into()); }
        Ok(Self { epoch, occupied: 0, imports })
    }

    // The exclusive device owner holds admission through the allocation/RM RPC.
    pub fn admit(&self, count: usize) -> Result<(), Error> {
        if count > LIMIT - self.imports.len() { return Err(HostError::NoMemory.into()); }
        if core_queue::nvc_snapshot(self.epoch, GR).mode != 1 { return Err(HostError::Denied.into()); }
        Ok(())
    }

    pub fn import(&mut self, key: Key) -> Result<(), Error> {
        self.admit(1)?;
        if self.imports.iter().any(|i| i.key == key) { return Err(HostError::Invalid.into()); }
        let slot = self.occupied.trailing_ones();
        let generation = GENERATION.try_update(Ordering::Relaxed, Ordering::Relaxed,
            |n| (n <= u64::MAX >> 7).then_some(n + 1)).map_err(|_| HostError::NoMemory)?;
        let tag = (generation << 7) | u64::from(slot);
        if !core_queue::nvc_import(self.epoch, tag) { return Err(HostError::Denied.into()); }
        self.occupied |= 1u128 << slot;
        self.imports.push(Import { key, tag, cookie: 0, current: 0, pending: 0 });
        Ok(())
    }

    pub fn unpin(&mut self, key: Key) -> Result<(), Error> {
        let index = self.imports.iter().position(|i| i.key == key).ok_or(HostError::Invalid)?;
        if self.imports[index].pending != 0 { return Err(HostError::Denied.into()); }
        let tag = self.imports[index].tag;
        if !core_queue::nvc_unpin(self.epoch, tag) { return Err(HostError::Denied.into()); }
        self.occupied &= !(1u128 << (tag & 127));
        self.imports.swap_remove(index);
        Ok(())
    }

    pub fn reserve(&self, queue: usize, first: u32, count: usize, sequence: u32,
                   offset: usize, bytes: usize) -> Result<Batch, Error> {
        let r = core_queue::nvc_reserve(self.epoch, queue, count as u32);
        if r.ticket == 0 { return Err(HostError::Denied.into()); }
        let batch = Batch { epoch: self.epoch, queue, ticket: r.ticket, sequence, next: r.next };
        if r.first != first || r.next != (first + count as u32) % 512 ||
            r.sequence != sequence || r.push_offset as usize != offset || bytes > r.push_bytes as usize {
            fault(self.epoch, queue);
            return Err(HostError::Invalid.into());
        }
        Ok(batch)
    }

    pub fn attach(&self, batch: &Batch, key: Key) -> Result<(), Error> {
        let import = self.imports.iter().find(|i| i.key == key).ok_or(HostError::Invalid)?;
        batch.attach(import.tag)
    }

    // The trusted SDK supplies push ranges, not a relocation list. Include all
    // mutable VM backing so indirect targets, aliases and video references are
    // covered. Display-owned images are excluded by the producer contract.
    pub fn attach_vm(&self, batch: &Batch, mut pitch_mapped: impl FnMut(u64) -> bool) -> Result<(), Error> {
        for import in &self.imports {
            if import.cookie != 0 || import.pending != 0 { continue; }
            match import.key {
                Key::Input | Key::Readback => continue,
                Key::Pitch(physical) if !pitch_mapped(physical) => continue,
                _ => batch.attach(import.tag)?,
            }
        }
        Ok(())
    }

    pub fn displayed(&self, key: Key) -> bool {
        self.imports.iter().any(|i| i.key == key && (i.cookie != 0 || i.pending != 0))
    }

    // Keep a single cookie across cloned heads and both generations of a flip.
    pub fn pin(&mut self, window: u32, key: Key) -> Result<(), Error> {
        let bit = 1u32.checked_shl(window).ok_or(HostError::Invalid)?;
        if self.imports.iter().any(|i| i.pending & bit != 0 && i.key != key) {
            return Err(HostError::Denied.into());
        }
        let import = self.imports.iter_mut().find(|i| i.key == key).ok_or(HostError::Invalid)?;
        if import.cookie != 0 && core_queue::nvc_snapshot(self.epoch, GR).mode != 1 {
            return Err(HostError::Denied.into());
        }
        if import.cookie == 0 {
            import.cookie = core_queue::nvc_scanout_pin(self.epoch, import.tag);
            if import.cookie == 0 { return Err(HostError::Denied.into()); }
        }
        import.pending |= bit;
        Ok(())
    }

    // A producer can be engine-ready before its FIFO retires. Exclude its
    // image from later streams while the display owner waits for the cookie.
    pub fn defer(&mut self, window: u32, key: Key) -> Result<(), Error> {
        self.admit(0)?;
        let bit = 1u32.checked_shl(window).ok_or(HostError::Invalid)?;
        if self.imports.iter().any(|i| i.pending & bit != 0) { return Err(HostError::Denied.into()); }
        let import = self.imports.iter_mut().find(|i| i.key == key && i.cookie == 0).ok_or(HostError::Invalid)?;
        import.pending |= bit;
        Ok(())
    }

    // Only the owner calls this after notifier + fresh stamp, or verified blank.
    pub fn acknowledge(&mut self, window: u32) -> Result<(), Error> {
        let bit = 1u32.checked_shl(window).ok_or(HostError::Invalid)?;
        if !self.imports.iter().any(|i| i.pending & bit != 0 && i.cookie != 0) { return Err(HostError::Invalid.into()); }
        for import in &mut self.imports {
            import.current = (import.current & !bit) | (import.pending & bit);
            import.pending &= !bit;
            if import.current | import.pending == 0 { import.release(self.epoch)?; }
        }
        Ok(())
    }

    pub fn stop(&self) -> Result<(), Error> {
        if !core_queue::nvc_stop(self.epoch) && core_queue::nvc_snapshot(self.epoch, GR).mode != 2 {
            return Err(HostError::Denied.into());
        }
        Ok(())
    }

    pub fn retire_blanked(&mut self) -> Result<(), Error> {
        for import in &mut self.imports {
            import.release(self.epoch)?;
            import.current = 0;
            import.pending = 0;
        }
        if !core_queue::nvc_begin_retirement(self.epoch) { return Err(HostError::Denied.into()); }
        Ok(())
    }

    pub fn finish_fenced(&mut self) -> Result<(), Error> {
        if !core_queue::nvc_finish_reset(self.epoch, true) { return Err(HostError::Denied.into()); }
        while let Some(import) = self.imports.last() { self.unpin(import.key)?; }
        Ok(())
    }
}

impl Import {
    fn release(&mut self, epoch: u64) -> Result<(), Error> {
        if self.cookie != 0 && !core_queue::nvc_scanout_release(epoch, self.tag, self.cookie, true) {
            return Err(HostError::Denied.into());
        }
        self.cookie = 0;
        Ok(())
    }
}

pub(super) fn fault(epoch: u64, queue: usize) {
    core_queue::nvc_fault(epoch, queue);
}

pub(super) fn complete(epoch: u64, queue: usize, sequence: u32, get: u32) -> Result<(), Error> {
    if !core_queue::nvc_complete(epoch, queue, sequence, get) {
        fault(epoch, queue);
        return Err(HostError::Denied.into());
    }
    Ok(())
}

// An unpublished ticket is aborted on every early return. Once committed, any
// exit before PUT readback, doorbell and receipt publication is a queue fault.
pub(super) struct Batch {
    epoch: u64,
    queue: usize,
    ticket: u64,
    sequence: u32,
    pub next: u32,
}

impl Batch {
    fn attach(&self, tag: u64) -> Result<(), Error> {
        if !core_queue::nvc_attach(self.epoch, self.queue, self.ticket, tag) {
            return Err(HostError::Denied.into());
        }
        Ok(())
    }
    pub fn commit(&mut self) -> Result<(), Error> {
        let sequence = core_queue::nvc_commit(self.epoch, self.queue, self.ticket);
        if sequence == 0 { return Err(HostError::Denied.into()); }
        self.ticket = 0;
        if sequence != self.sequence { return Err(HostError::Invalid.into()); }
        Ok(())
    }
    pub fn published(mut self) { self.sequence = 0; }
}

impl Drop for Batch {
    fn drop(&mut self) {
        let failed = if self.ticket != 0 {
            !core_queue::nvc_abort(self.epoch, self.queue, self.ticket)
        } else { self.sequence != 0 };
        if failed { fault(self.epoch, self.queue); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // One fixture owns the process-wide device through reset and reopen.
    #[test]
    fn retained_channel_lifetime() {
        let mut ledger = Ledger::open().unwrap();
        let epoch = ledger.epoch;
        let pitch = Key::Pitch(65536);
        let image = Key::Bo(1);
        for key in [pitch, image, Key::Input, Key::Readback, Key::Scratch(131072)] {
            ledger.import(key).unwrap();
        }
        for i in 5..LIMIT { ledger.import(Key::Bo(i as u64)).unwrap(); }
        assert!(ledger.import(Key::Bo(128)).is_err());
        ledger.unpin(Key::Bo(7)).unwrap();
        ledger.import(Key::Bo(128)).unwrap();
        assert_eq!(core_queue::nvc_snapshot(epoch, GR).objects, LIMIT);

        let mut copy = ledger.reserve(COPY, 0, 1, 1, 0, 128).unwrap();
        assert_eq!(copy.next, 1);
        ledger.attach(&copy, pitch).unwrap();
        ledger.attach(&copy, Key::Input).unwrap();
        copy.commit().unwrap();
        copy.published();
        assert!(ledger.pin(0, pitch).is_err());
        ledger.defer(0, pitch).unwrap();
        assert!(ledger.acknowledge(0).is_err());
        assert!(ledger.displayed(pitch));
        complete(epoch, COPY, 1, 1).unwrap();
        ledger.pin(0, pitch).unwrap();
        ledger.acknowledge(0).unwrap();
        {
            let mut denied = ledger.reserve(GR, 0, 2, 1, 0, 128).unwrap();
            ledger.attach(&denied, image).unwrap();
            assert!(ledger.attach(&denied, pitch).is_err());
            assert!(denied.commit().is_err());
        }
        assert!(!core_queue::nvc_snapshot(epoch, GR).building);
        // Two full GR ring wraps, with GET crossing multiple boundaries.
        for group in 0..16 {
            for slot in 0..32 {
                let prior = group * 32 + slot;
                let mut batch = ledger.reserve(GR, prior * 2 % 512, 2, prior + 1,
                                               slot as usize * 256, 168).unwrap();
                ledger.attach_vm(&batch, |_| true).unwrap();
                batch.commit().unwrap();
                batch.published();
            }
            assert!(ledger.pin(0, image).is_err());
            for seq in 1..=32 { complete(epoch, GR, group * 32 + seq, (group + 1) * 64 % 512).unwrap(); }
        }
        ledger.pin(0, image).unwrap();
        ledger.pin(1, image).unwrap();
        assert!(ledger.displayed(pitch));
        ledger.acknowledge(0).unwrap();
        assert!(!ledger.displayed(pitch));
        ledger.pin(0, pitch).unwrap();
        ledger.acknowledge(0).unwrap();
        assert!(ledger.unpin(image).is_err()); // clone still pending
        ledger.acknowledge(1).unwrap();
        assert!(ledger.unpin(image).is_err());

        let mut video = ledger.reserve(VIDEO, 0, 2, 1, 0, 64).unwrap();
        ledger.attach_vm(&video, |_| false).unwrap();
        video.commit().unwrap();
        video.published();
        assert!(ledger.unpin(Key::Bo(128)).is_err());
        complete(epoch, VIDEO, 1, 2).unwrap();
        ledger.unpin(Key::Bo(128)).unwrap();
        let mut uncertain = ledger.reserve(VIDEO, 2, 2, 2, 0, 64).unwrap();
        ledger.attach(&uncertain, Key::Bo(8)).unwrap();
        uncertain.commit().unwrap();
        drop(uncertain); // failed PUT readback or doorbell
        let state = core_queue::nvc_snapshot(epoch, VIDEO);
        assert!(state.fault);
        assert_eq!((state.submitted, state.retired), (2, 1));
        assert!(ledger.reserve(GR, 0, 1, 513, 0, 64).is_err());
        assert!(ledger.pin(2, image).is_err());
        assert!(ledger.unpin(Key::Bo(8)).is_err());
        ledger.stop().unwrap();
        ledger.retire_blanked().unwrap();
        assert!(!core_queue::nvc_finish_reset(epoch, false));
        ledger.finish_fenced().unwrap();
        assert_eq!(core_queue::nvc_snapshot(epoch, VIDEO).objects, 0);
        let mut fresh = Ledger::open().unwrap();
        assert_ne!(fresh.epoch, epoch);
        fresh.import(pitch).unwrap();
        assert!(!core_queue::nvc_stop(epoch));
        fresh.stop().unwrap();
        fresh.retire_blanked().unwrap();
        fresh.finish_fenced().unwrap();
    }
}
