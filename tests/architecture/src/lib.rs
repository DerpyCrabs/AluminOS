//! Host-only integration of production architectural predicates and boot contracts.
#[cfg(test)]
#[path = "../../../arch/aarch64/host_tests.rs"]
mod arm;
#[cfg(test)]
#[path = "../../../kernel/src/boot_memory.rs"]
mod boot_memory;
#[cfg(test)]
#[path = "../../../kernel/src/boot_store.rs"]
mod boot_store;
#[cfg(test)]
#[path = "../../../arch/x86_64/host_tests.rs"]
mod x86;
