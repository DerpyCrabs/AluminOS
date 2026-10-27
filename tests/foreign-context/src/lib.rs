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
