use WaitPoll::{Invalid, Pending, Ready};
use aluminos_win64::{abi::Win32Api, objects::HandleTable, sync::*};

#[test]
fn shared_handles() {
    let mut t = HandleTable::new();
    let a = t.insert(1).unwrap();
    let b = t.duplicate(a).unwrap();
    assert_eq!((a, b), (0x100, 0x104));
    *t.get_mut(b).unwrap() = 2;
    assert_eq!(t.get(a), Some(&2));
    assert_eq!(t.remove(a), None);
    for invalid in [0, u64::MAX, a, b + 1] {
        assert!(t.get(invalid).is_none());
    }
    assert_eq!(t.remove(b), Some(2));
    let mut s = NtSyncEngine::new();
    let f = s.open_file("x".into(), true, false, 10).unwrap();
    let copy = s.duplicate_handle(f).unwrap();
    s.file_mut(f).unwrap().offset = 7;
    assert!(s.close_handle(f));
    assert!(!s.close_handle(f));
    assert_eq!(s.file_mut(copy).unwrap().offset, 7);
}

#[test]
fn events_and_atomic_waits() {
    let mut s = NtSyncEngine::new();
    let a = s.create_event(false, true).unwrap();
    let b = s.create_event(true, false).unwrap();
    let alias = s.duplicate_handle(a).unwrap();
    for invalid in [&[][..], &[a, a], &[a, alias], &[a, u64::MAX], &[a; 65]] {
        assert_eq!(s.try_wait_multiple(invalid, true, 3), Invalid);
    }
    assert_eq!(s.try_wait_multiple(&[a, b], true, 3), Pending);
    assert_eq!(s.try_wait_multiple(&[b, a], false, 4), Ready(1));
    assert_eq!(s.try_wait_single(a, 4), Pending);
    assert_eq!(s.try_wait_multiple(&[a, b], true, 3), Pending);
    s.register_waiter(&[a, b], 3);
    s.register_waiter(&[b], 5);
    assert_eq!(s.pulse_event(b).unwrap(), [5]);
    assert_eq!(s.try_wait_single(b, 5), Ready(0));
    assert_eq!(s.try_wait_single(b, 5), Pending);
    assert!(s.set_event(a).unwrap().is_empty());
    assert_eq!(s.set_event(b).unwrap(), [3]);
    assert_eq!(s.try_wait_multiple(&[a, b], true, 3), Ready(0));
    assert_eq!(s.try_wait_single(a, 4), Pending);
    assert_eq!(s.try_wait_single(b, 4), Ready(0));
    s.reset_event(b).unwrap();
    for t in [10, 11] {
        s.register_waiter(&[b], t);
    }
    assert_eq!(s.set_event(b).unwrap(), [10, 11]);
    for t in [20, 21] {
        s.register_waiter(&[a], t);
    }
    assert_eq!(s.set_event(a).unwrap(), [20]);
    assert_eq!(s.try_wait_single(a, 22), Pending);
    assert_eq!(s.try_wait_single(a, 20), Ready(0));
}

#[test]
fn thread_exit_mutex_and_semaphore() {
    let mut s = NtSyncEngine::new();
    let m = s.create_mutex(Some(1)).unwrap();
    let t = s.create_thread_object(1).unwrap();
    assert_eq!(s.get_thread_exit_code(t), Ok(STILL_ACTIVE));
    assert_eq!(s.try_wait_single(m, 1), Ready(0));
    assert_eq!(s.release_mutex(m, 2), Err(NtError::NotOwner));
    assert!(s.release_mutex(m, 1).unwrap().is_empty());
    assert_eq!(s.try_wait_multiple(&[t, m], true, 2), Pending);
    s.register_waiter(&[t, m], 2);
    assert_eq!(s.complete_thread(1, 19), [2]);
    assert_eq!(
        s.try_wait_multiple(&[t, m], true, 2),
        Ready(WAIT_ABANDONED_0 + 1)
    );
    assert_eq!(s.get_thread_exit_code(t), Ok(19));
    assert!(s.release_mutex(m, 2).is_ok());
    assert_eq!(s.create_semaphore(2, 1), Err(NtError::InvalidParameter));
    let sem = s.create_semaphore(0, 2).unwrap();
    for tid in [3, 4, 5] {
        s.register_waiter(&[sem], tid);
    }
    assert_eq!(s.release_semaphore(sem, 3), Err(NtError::LimitExceeded));
    assert_eq!(s.release_semaphore(sem, 2).unwrap(), (0, vec![3, 4]));
    assert_eq!(s.try_wait_single(sem, 6), Pending);
}

#[test]
fn locks_and_address_queues() {
    let mut s = NtSyncEngine::new();
    for _ in 0..2 {
        assert!(s.srw_try_acquire_shared(1));
    }
    assert!(!s.srw_try_acquire_exclusive(1, 3));
    s.srw_register_waiter(1, 3, true);
    assert!(s.srw_release_shared(1).is_empty());
    assert_eq!(s.srw_release_shared(1), [3]);
    assert!(s.srw_try_acquire_exclusive(1, 3));
    assert!(!s.srw_try_acquire_shared(1));
    for tid in [4, 5, 6] {
        s.srw_register_waiter(1, tid, false);
    }
    s.srw_unregister_waiter(1, 5);
    assert_eq!(s.srw_release_exclusive(1), [4, 6]);
    for tid in [1, 2, 2, 3] {
        s.cv_register_waiter(1, tid);
        s.addr_register_waiter(1, tid);
    }
    s.cv_unregister_waiter(1, 2);
    s.addr_unregister_waiter(1, 1);
    assert_eq!(s.cv_wake_one(1), [1]);
    assert_eq!(s.addr_wake_single(1), [2]);
    assert_eq!(s.cv_wake_all(1), [3]);
    assert_eq!(s.addr_wake_all(1), [3]);
    assert!(s.addr_wake_single(1).is_empty());
}

#[test]
fn import_libraries() {
    for dll in [
        "KERNEL32.DLL",
        "KernelBase.dll",
        "API-MS-WIN-CORE-SYNCH-L1-2-0.DLL",
    ] {
        assert_eq!(
            Win32Api::lookup(dll, "WaitOnAddress"),
            Some(Win32Api::WaitOnAddress)
        );
    }
    assert_eq!(
        Win32Api::lookup("BCRYPT.DLL", "BCryptGenRandom"),
        Some(Win32Api::BCryptGenRandom)
    );
    assert_eq!(
        Win32Api::lookup("ntdll.dll", "RtlVirtualUnwind"),
        Some(Win32Api::RtlVirtualUnwind)
    );
    assert_eq!(Win32Api::lookup("ntdll.dll", "CreateThread"), None);
}

#[test]
fn probes_consume_available_objects_without_enqueuing_waiters() {
    let mut s = NtSyncEngine::new();
    let auto = s.create_event(false, false).unwrap();
    let manual = s.create_event(true, false).unwrap();
    let sem = s.create_semaphore(0, 1).unwrap();
    let handles = [auto, manual, sem];

    assert_eq!(s.probe_wait_multiple(&handles, true, 1), Pending);
    assert!(s.set_event(auto).unwrap().is_empty());
    assert_eq!(s.probe_wait_multiple(&handles, true, 1), Pending);
    assert!(s.set_event(manual).unwrap().is_empty());
    assert_eq!(s.release_semaphore(sem, 1).unwrap(), (0, vec![]));
    assert_eq!(s.probe_wait_multiple(&handles, true, 1), Ready(0));
    assert_eq!(s.probe_wait_one(auto, 2), Pending);
    assert_eq!(s.probe_wait_one(sem, 2), Pending);
    assert_eq!(s.probe_wait_multiple(&handles, false, 2), Ready(1));
    assert_eq!(s.probe_wait_one(manual, 3), Ready(0));
}

#[test]
fn pending_probe_does_not_save_a_wait_all_request() {
    let mut s = NtSyncEngine::new();
    let a = s.create_event(false, false).unwrap();
    let b = s.create_event(false, false).unwrap();
    let handles = [a, b];
    assert_eq!(s.probe_wait_multiple(&handles, true, 7), Pending);
    // Standalone registration defaults to WaitAny. A saved WaitAll request
    // would instead prevent dispatch when only b is signaled.
    s.register_waiter(&handles, 7);
    assert_eq!(s.set_event(b).unwrap(), [7]);
    assert_eq!(s.probe_wait_multiple(&handles, false, 7), Ready(1));
    assert_eq!(s.probe_wait_multiple(&handles, false, 7), Pending);
}

#[test]
fn probes_validate_before_consuming_and_discard_mismatched_grants() {
    let mut s = NtSyncEngine::new();
    let a = s.create_event(false, true).unwrap();
    let alias = s.duplicate_handle(a).unwrap();
    assert_eq!(s.probe_wait_multiple(&[a, u64::MAX], false, 1), Invalid);
    assert_eq!(s.probe_wait_multiple(&[a, alias], true, 1), Invalid);
    assert_eq!(s.probe_wait_one(a, 1), Ready(0));
    s.register_waiter(&[a], 1);
    assert_eq!(s.set_event(a).unwrap(), [1]);
    assert_eq!(s.probe_wait_multiple(&[a], true, 1), Pending);
    assert_eq!(s.probe_wait_one(a, 1), Pending);
}

#[test]
fn probes_observe_recursive_mutex_release_and_thread_exit() {
    let mut s = NtSyncEngine::new();
    let mutex = s.create_mutex(Some(1)).unwrap();
    let thread = s.create_thread_object(2).unwrap();
    assert_eq!(s.probe_wait_one(mutex, 1), Ready(0));
    assert!(s.release_mutex(mutex, 1).unwrap().is_empty());
    assert_eq!(s.probe_wait_one(mutex, 2), Pending);
    assert!(s.release_mutex(mutex, 1).unwrap().is_empty());
    assert_eq!(s.probe_wait_one(mutex, 2), Ready(0));
    assert_eq!(s.probe_wait_one(thread, 3), Pending);
    s.unregister_waiter(&[thread], 3);
    assert!(s.complete_thread(2, 42).is_empty());
    assert_eq!(
        s.probe_wait_multiple(&[thread, mutex], true, 3),
        Ready(WAIT_ABANDONED_0 + 1)
    );
    assert_eq!(s.probe_wait_one(thread, 4), Ready(0));
    assert_eq!(s.release_mutex(mutex, 3).unwrap(), vec![]);
}
