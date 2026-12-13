//! Pure production bookkeeping only: no Runtime construction, AML or hardware I/O.
use crate::acpi_host as host;
use aluminos_acpi::host::HostError;
use host::*;
#[test]
fn remote_shared_reads_survive_cpu0_transactions_until_poison() {
    let admission = HostAdmission::new();
    let owner = admission.enter().unwrap();
    assert!(admission.enter().is_none());
    assert!(admission.independent_clock_allowed());
    assert!(!admission.counter_read_allowed());
    assert!(!admission.shared_read_allowed(0));
    assert!(admission.shared_mapping_allowed(1));
    owner.publish_foreground(false);
    drop(owner);
    assert!(admission.counter_read_allowed());
    assert!(!admission.foreground_available());
    assert!(!admission.shared_mapping_allowed(0));
    let owner = admission.enter().unwrap();
    owner.publish_foreground(true);
    owner.poison();
    assert!(!admission.independent_clock_allowed());
    drop(owner);
    assert!(!admission.independent_clock_allowed());
    assert!(!admission.foreground_available());
    assert!(!admission.shared_read_allowed(1));
}
#[test]
fn idle_timer_generation_never_cancels_a_newer_or_active_lease() {
    let mut state=IdleTimerState::default();
    let old=state.begin().unwrap();
    assert!(state.begin().is_err());
    assert!(state.matches(&old));
    state.finish(old).unwrap();
    let next=state.begin().unwrap();
    // Independently constructed state has a distinct current sequence. Its
    // first lease is stale relative to next; no cancellation may follow it.
    let mut stale_source=IdleTimerState::default();
    let stale=stale_source.begin().unwrap();
    assert!(!state.matches(&stale));
    assert!(state.finish(stale).is_err());
    assert!(state.active());
    assert!(state.matches(&next));
    state.finish(next).unwrap();
    assert!(!state.active());
    let foreign=stale_source;
    let mut other=IdleTimerState::default();
    let foreign_lease=other.begin().unwrap();
    assert!(!foreign.matches(&foreign_lease),"equal generations from another owner must reject");
}
#[test]
fn acpi_host_extent_pool() {
    assert!(Span::new(u64::MAX, 2).is_err());
    let a = Span::new(0x1003, 17).unwrap();
    assert_eq!(a.pages().unwrap(), Span::new(0x1000, 4096).unwrap());
    assert!(!a.contains(Span::new(0x1000, 1).unwrap()));
    let mut pool = Pool::<u32, 2>::new();
    let first = pool.insert(7).unwrap();
    assert_eq!(pool.remove(first).unwrap(), 7);
    let second = pool.insert(8).unwrap();
    assert_ne!(first, second);
    assert_eq!(pool.get(first), Err(HostError::Invalid));
    assert!(pool.get_mut(first).is_err());
    *pool.get_mut(second).unwrap() = 12;
    assert_eq!(pool.get(second), Ok(&12));
    pool.insert(9).unwrap();
    assert_eq!(pool.insert(10), Err(HostError::NoMemory));
    // Mask policy moved to the production CPU-local adapter; irq_tokens_tests
    // covers LIFO, capacity, CPU domains and stale generations.

}
#[test]
fn acpi_host_whole_page_exclusions_and_real_units() {
    let whole = Span::new(0x1000, 4096).unwrap();
    let bytes = Span::new(0x1011, 2).unwrap();
    assert_eq!(
        authorize_pages(bytes, [bytes].into_iter(), [].into_iter()),
        Err(HostError::Denied)
    );
    assert_eq!(
        authorize_pages(
            bytes,
            [whole].into_iter(),
            [Span::new(0x1fff, 1).unwrap()].into_iter()
        ),
        Err(HostError::Denied)
    );
    assert_eq!(
        authorize_pages(bytes, [whole].into_iter(), [].into_iter()),
        Ok(whole)
    );
    let mut sem = SemaphoreState::new(1);
    assert!(sem.take());
    assert!(!sem.take());
    sem.enter_wait().unwrap();
    assert_eq!(sem.releasable(), Err(HostError::Denied));
    sem.signal().unwrap();
    assert!(sem.take());
    assert!(!sem.take());
    sem.leave_wait();
    sem.releasable().unwrap();
    assert_eq!(
        SemaphoreState::new(u32::MAX).signal(),
        Err(HostError::NoMemory)
    );
}
fn checksum(bytes: &mut [u8]) {
    bytes[9] = 0;
    bytes[9] = 0u8.wrapping_sub(bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
}
fn table(sig: &[u8; 4], len: usize) -> Vec<u8> {
    let mut b = vec![0; len];
    b[..4].copy_from_slice(sig);
    b[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    b[8] = 6;
    checksum(&mut b);
    b
}
#[test]
fn acpi_host_sci_routes_and_writable_facs_gate() {
    use aluminos_platform::{Polarity, Trigger};
    let mut fadt = table(b"FACP", 276);
    fadt[46] = 9;
    checksum(&mut fadt);
    let mut madt = table(b"APIC", 54);
    madt[44] = 2;
    madt[45] = 10;
    madt[47] = 9;
    madt[48..52].copy_from_slice(&20u32.to_le_bytes());
    madt[52] = 15;
    checksum(&mut madt);
    assert_eq!(
        firmware_policy(&fadt, &madt),
        Ok(Some(Sci {
            request: 9,
            gsi: 20,
            trigger: Trigger::Level,
            polarity: Polarity::Low
        }))
    );
    madt[52] = 2;
    checksum(&mut madt);
    assert_eq!(firmware_policy(&fadt, &madt), Err(InitError::Firmware));
    fadt[132..140].copy_from_slice(&0x10000u64.to_le_bytes());
    checksum(&mut fadt);
    assert_eq!(
        firmware_policy(&fadt, &madt),
        Err(InitError::WritableFacsRequired(0x10000))
    );
    fadt[112..116].copy_from_slice(&(1u32 << 20).to_le_bytes());
    checksum(&mut fadt);
    assert_eq!(firmware_policy(&fadt, &madt), Ok(None));
}
#[test]
fn acpi_host_reserved_work_self_free_and_transitive_fifo() {
    use aluminos_platform::work::WorkQueue;
    let mut q = WorkQueue::<usize, 2>::new();
    let a = q.reserve().unwrap();
    let b = q.reserve().unwrap();
    q.enqueue(a, 1).unwrap();
    assert!(q.release(a).is_err());
    assert_eq!(q.dequeue(), Some(1));
    q.release(a).unwrap();
    q.enqueue(b, 2).unwrap();
    let c = q.reserve().unwrap();
    assert_ne!(a, c);
    q.enqueue(c, 3).unwrap();
    assert!(q.reserve().is_err());
    assert_eq!(q.dequeue(), Some(2));
    assert_eq!(q.dequeue(), Some(3));
    q.release(b).unwrap();
    q.release(c).unwrap();
    assert_eq!(q.pending(), 0);
}
#[test]
fn acpi_host_facs_legacy_wins_like_pinned_uacpi() {
    let mut fadt = table(b"FACP", 276);
    fadt[46] = 9;
    fadt[36..40].copy_from_slice(&0x20000u32.to_le_bytes());
    fadt[132..140].copy_from_slice(&0x10000u64.to_le_bytes());
    checksum(&mut fadt);
    let madt = table(b"APIC", 44);
    assert_eq!(
        firmware_policy(&fadt, &madt),
        Err(InitError::WritableFacsRequired(0x20000))
    );
}

#[test]
fn acpi_host_allocation_ledger_grows_and_checks_exact_frees() {
    let mut ledger = AllocationLedger::new();
    for pointer in 1..=4097 {
        ledger.reserve(1).expect("valid DSDT exceeds former 2048 entries");
        ledger.record(pointer, pointer % 65);
    }
    assert_eq!(ledger.len(), 4097);
    assert!(ledger.capacity() >= ledger.len());
    assert_eq!(ledger.remove(2049, 999), Err(HostError::Invalid));
    assert_eq!(ledger.remove(99999, 0), Err(HostError::Invalid));
    assert_eq!(ledger.len(), 4097);
    let capacity = ledger.capacity();
    assert_eq!(ledger.reserve(usize::MAX), Err(HostError::NoMemory));
    assert_eq!(ledger.len(), 4097);
    assert_eq!(ledger.capacity(), capacity);
    for pointer in (1..=4097).rev() {
        assert_eq!(ledger.remove(pointer, pointer % 65), Ok(()));
        assert_eq!(ledger.remove(pointer, pointer % 65), Err(HostError::Invalid));
    }
    assert_eq!(ledger.len(), 0);
    assert_eq!(ledger.capacity(), capacity);
    ledger.reserve(1).unwrap();
    ledger.record(1, 0);
    assert_eq!(ledger.remove(1, 0), Ok(()));
}

#[test]
fn runtime_home_publication_and_quarantine_are_one_way() {
    let home = RuntimeHome::new();
    assert!(home.boot());
    for cpu in [None, Some(0), Some(1), Some(2), Some(3)] { assert!(!home.allowed(cpu)); }
    assert_eq!(home.publish(2, 4), Ok(()));
    assert!(!home.boot());
    for cpu in [None, Some(0), Some(1), Some(3)] { assert!(!home.allowed(cpu)); }
    assert!(home.allowed(Some(2)));
    assert_eq!(home.publish(2, 4), Err(HostError::Denied));
    home.quarantine();
    assert!(!home.allowed(Some(2)));
    assert_eq!(home.publish(2, 4), Err(HostError::Denied));
    let failed = RuntimeHome::new();
    failed.quarantine();
    assert_eq!(failed.publish(2, 4), Err(HostError::Denied));
    assert!(!failed.boot());
    assert!(!failed.allowed(Some(2)));
}

#[test]
fn runtime_home_binds_any_selected_cpu_without_reopening_boot_authority() {
    for cpus in [1, 2, 3, 4, 8, 64] {
        for selected in 0..cpus {
            let home = RuntimeHome::new();
            assert_eq!(home.publish(selected, cpus), Ok(()));
            assert!(!home.boot());
            for cpu in 0..64 { assert_eq!(home.allowed(Some(cpu)), cpu == selected); }
            assert!(!home.allowed(None));
            assert_eq!(home.publish(selected, cpus), Err(HostError::Denied));
            home.quarantine();
            for cpu in 0..64 { assert!(!home.allowed(Some(cpu))); }
            assert_eq!(home.publish(selected, cpus), Err(HostError::Denied));
        }
    }
    for (selected, cpus) in [(0, 0), (1, 1), (3, 3), (64, 64), (0, 65), (usize::MAX, 4)] {
        let home = RuntimeHome::new();
        assert_eq!(home.publish(selected, cpus), Err(HostError::Denied));
        assert!(home.boot());
    }
}

#[test]
fn nvidia_bar_window_translation_bounds_resource_and_mapping_independently() {
    let resource=Span::new(0x81000000,0x1000000).unwrap();
    let mapped=Span::new(0x81110000,4096).unwrap();
    assert_eq!(bar_window_offset(resource,mapped,0x110040,4),Ok(0x40));
    assert_eq!(bar_window_offset(resource,mapped,0x110ffc,4),Ok(4092));
    for offset in [0,0x10fffc,0x111000] {
        assert_eq!(bar_window_offset(resource,mapped,offset,4),Err(HostError::Denied));
    }
    for (offset,bytes) in [(0x1000000,4),(u64::MAX,4),(0x110000,0)] {
        assert_eq!(bar_window_offset(resource,mapped,offset,bytes),Err(HostError::Invalid));
    }
    assert_eq!(bar_window_offset(resource,Span::new(0x80000000,4096).unwrap(),0,4),Err(HostError::Invalid));
}

#[test]
fn nvidia_bar_window_admission_accounts_for_page_rounding_and_capacity() {
    let resource=Span::new(0x81000000,0x1000000).unwrap();
    assert_eq!(bar_window_span(resource,0x110000,4096,60).unwrap(),Span::new(0x81110000,4096).unwrap());
    assert!(bar_window_span(resource,0,60*4096,60).is_ok());
    assert_eq!(bar_window_span(resource,1,60*4096,60),Err(HostError::Unsupported));
    assert_eq!(bar_window_span(resource,0,0x1000000,60),Err(HostError::Unsupported));
    for (offset,bytes) in [(0,0),(u64::MAX,4096),(0x1000000,1)] {
        assert_eq!(bar_window_span(resource,offset,bytes,60),Err(HostError::Invalid));
    }
}

#[test]
fn mutable_bootstrap_state_rejects_all_foreign_homes() {
    assert!(host::bootstrap_state_allowed(Some(0)));
    assert!(!host::bootstrap_state_allowed(None));
    for cpu in 1..64 { assert!(!host::bootstrap_state_allowed(Some(cpu))); }
    assert!(!host::bootstrap_state_allowed(Some(usize::MAX)));
}

#[test]
fn retained_mapping_metadata_grows_until_aperture_exhaustion() {
    let mut maps=alloc::vec::Vec::new();
    for page in 0..512u64 {
        let va=Span::new(0x1000+page*4096,4096).unwrap();
        let slot=reserve_mapping_slot(&mut maps,va,0x201000).unwrap();
        assert_eq!(slot,page as usize);
        maps[slot]=Some(va);
    }
    let before=maps.clone();
    assert_eq!(reserve_mapping_slot(&mut maps,Span::new(0x201000,4096).unwrap(),0x201000),Err(HostError::NoMemory));
    assert_eq!(maps,before);
    // A failed page publication can reuse its uncommitted metadata slot.
    maps[17]=None;
    assert_eq!(reserve_mapping_slot(&mut maps,Span::new(0x12000,4096).unwrap(),0x201000),Ok(17));
}
