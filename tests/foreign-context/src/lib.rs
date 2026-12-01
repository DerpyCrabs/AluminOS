#[cfg(test)]
#[allow(dead_code)]
#[path = "../../../arch/x86_64/interrupt.rs"]
mod interrupt;
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../../kernel/src/acpi_host.rs"]
mod host;

#[test]
fn foreign_context_rejects_host_callbacks_and_poison() {
    assert!(host::foreground_state_allowed(false, 0, 0));
    assert!(!host::foreground_state_allowed(true, 0, 0));
    assert!(!host::foreground_state_allowed(false, 1, 0));
    assert!(!host::foreground_state_allowed(false, 0, 1));
}

#[test]
fn foreign_context_rejects_uninstalled_wrong_cpu_and_irq() {
    assert!(!interrupt::foreground_context_matches(usize::MAX, 0, 0));
    assert!(!interrupt::foreground_context_matches(1, 0, 0));
    assert!(!interrupt::foreground_context_matches(1, 1, 1));
    assert!(!interrupt::foreground_context_matches(1, 1, usize::MAX));
    assert!(interrupt::foreground_context_matches(1, 1, 0));
}

#[cfg(test)]
use host::HostAdmission;

#[test]
fn acpi_host_counter_admission_rejects_reentry_and_sticky_poison() {
    let admission = HostAdmission::new();
    assert!(admission.counter_read_allowed());
    let writer = admission.enter().unwrap();
    assert!(!admission.counter_read_allowed());
    assert!(admission.enter().is_none());
    drop(writer);
    assert!(admission.counter_read_allowed());
    let writer = admission.enter().unwrap();
    writer.poison();
    drop(writer);
    assert!(!admission.counter_read_allowed());
    drop(admission.enter().unwrap());
    assert!(!admission.counter_read_allowed());
}

#[test]
fn acpi_host_counter_admission_unwind_releases_without_clearing_poison() {
    for poisoned in [false, true] {
        let admission = HostAdmission::new();
        let result = std::panic::catch_unwind(|| {
            let writer = admission.enter().unwrap();
            if poisoned { writer.poison(); }
            panic!("transaction failure");
        });
        assert!(result.is_err());
        assert_eq!(admission.counter_read_allowed(), !poisoned);
        assert!(admission.enter().is_some());
    }
}

#[test]
fn foreign_context_publishes_callback_depths_before_release() {
    let admission = HostAdmission::new();
    assert!(admission.foreground_available());
    for (irq, work) in [(1, 0), (2, 0), (0, 0), (0, 1), (0, 2), (0, 0)] {
        let transaction = admission.enter().unwrap();
        assert!(!admission.foreground_available());
        transaction.publish_foreground(host::foreground_state_allowed(false, irq, work));
        assert!(!admission.foreground_available());
        drop(transaction);
        assert_eq!(admission.foreground_available(), irq == 0 && work == 0);
        // Host clocks remain usable inside dispatched callbacks, as before.
        assert!(admission.counter_read_allowed());
    }
    let transaction = admission.enter().unwrap();
    transaction.poison();
    transaction.publish_foreground(true);
    drop(transaction);
    assert!(!admission.foreground_available());
}

#[test]
fn independent_cpu_shared_services_ignore_cpu0_device_busy_but_observe_poison() {
    let admission = HostAdmission::new();
    let device = admission.enter().unwrap();
    assert!(!admission.shared_mapping_allowed(0));
    assert!(!admission.shared_read_allowed(0));
    for cpu in 1..4 {
        assert!(admission.shared_mapping_allowed(cpu));
        assert!(admission.shared_read_allowed(cpu));
    }
    device.publish_foreground(false);
    drop(device);
    assert!(admission.shared_read_allowed(0));
    assert!(!admission.shared_mapping_allowed(0));
    for cpu in 1..4 { assert!(admission.shared_mapping_allowed(cpu)); }
    admission.poison();
    for cpu in 0..4 {
        assert!(!admission.shared_mapping_allowed(cpu));
        assert!(!admission.shared_read_allowed(cpu));
    }
    let device = admission.enter().unwrap();
    device.publish_foreground(true);
    drop(device);
    assert!(!admission.foreground_available());
}

#[test]
fn rdtscp_identity_requires_installed_exact_cpu_and_foreground() {
    for cpu in 0..255 {
        let aux = 0xa110_0000 | cpu as u32;
        assert!(interrupt::foreground_aux_matches(cpu, aux, 0));
        assert!(!interrupt::foreground_aux_matches(cpu, aux ^ 1, 0));
        assert!(!interrupt::foreground_aux_matches(cpu, 0, 0));
        assert!(!interrupt::foreground_aux_matches(cpu, aux, 1));
        assert!(!interrupt::foreground_aux_matches(cpu, aux, usize::MAX));
    }
    assert!(!interrupt::foreground_aux_matches(usize::MAX, 0xa110_0000, 0));
    assert!(!interrupt::foreground_aux_matches(255, 0xa110_00ff, 0));
}

#[cfg(test)]
mod arch {
    pub mod runtime {
        use std::cell::Cell;
        std::thread_local! {static MASKED:Cell<bool>=const{Cell::new(false)};}
        pub fn current_cpu_index() -> Option<usize> {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            std::thread_local! { static CPU: usize = NEXT.fetch_add(1, Ordering::Relaxed); }
            Some(CPU.with(|cpu| *cpu))
        }
        pub fn masked()->bool {MASKED.get()}
        pub fn with_local_interrupts_masked<R>(operation:impl FnOnce()->R)->R {
            struct Restore(bool);
            impl Drop for Restore {fn drop(&mut self){MASKED.set(self.0);}}
            let _restore=Restore(MASKED.replace(true));
            operation()
        }
    }
}
#[cfg(test)]
#[path="../../../kernel/src/local_lock.rs"]
mod local_lock;

#[test]
fn local_lock_masks_before_access_and_releases_before_restoring_interrupts() {
    let state=local_lock::LocalLock::new(0);
    assert!(!arch::runtime::masked());
    state.with(|value| {assert!(arch::runtime::masked());*value+=1;});
    assert!(!arch::runtime::masked());
    arch::runtime::with_local_interrupts_masked(|| {
        state.with(|value| {assert!(arch::runtime::masked());*value+=1;});
        assert!(arch::runtime::masked());
    });
    let failure=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||
        state.with(|_| {assert!(arch::runtime::masked());panic!("owned transaction failure")})));
    assert!(failure.is_err());assert!(!arch::runtime::masked());
    assert_eq!(state.with(|value|*value),2);
    std::thread::scope(|scope| {
        for _ in 0..4 {scope.spawn(||for _ in 0..1000 {state.with(|value| {
            assert!(arch::runtime::masked());*value+=1;
        });});}
    });
    assert_eq!(state.with(|value|*value),4002);
}

#[test]
fn recursive_state_entry_is_diagnosed_before_spinning() {
    let state = local_lock::LocalLock::new(0);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        state.with(|_| state.with(|_| ()));
    }));
    assert!(result.is_err());
    state.with(|value| *value = 1);
}
