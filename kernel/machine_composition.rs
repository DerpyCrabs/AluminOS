//! Validate system capabilities, independently of machine names and CPU ABI.
use std::collections::BTreeSet;

pub const SYSTEM_FEATURES: &[&str] = &[
    "SYSTEM", "TEST_BROWSER", "TEST_BROWSER_SHELL", "TEST_BROWSER_SMP",
    "TEST_CXX_THREADS", "NATIVE_BROWSER_STORAGE", "NATIVE_EXT4", "NATIVE_SMP", "NATIVE_HDA",
];

pub fn validate(target: &str, features: impl IntoIterator<Item = String>) -> Result<(), String> {
    if !["x86_64-unknown-none", "aarch64-unknown-none"].contains(&target) {
        return Err(format!("unsupported bare-metal target {target}"));
    }
    let actual: BTreeSet<_> = features.into_iter().collect();
    for feature in SYSTEM_FEATURES {
        if !actual.contains(*feature) { return Err(format!("system is missing capability {feature}")); }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn complete() -> Vec<String> {
        SYSTEM_FEATURES.iter().copied().map(str::to_owned).collect()
    }
    #[test]
    fn capabilities_do_not_depend_on_cpu_or_host() {
        for target in ["x86_64-unknown-none", "aarch64-unknown-none"] {
            assert!(validate(target, complete()).is_ok());
        }
    }
    #[test]
    fn rejects_missing_system_services() {
        for missing in SYSTEM_FEATURES {
            assert!(validate("aarch64-unknown-none", complete()
                .into_iter().filter(|name| name != missing)).is_err());
        }
    }
    #[test]
    fn rejects_host_target() {
        assert!(validate("x86_64-unknown-linux-gnu", complete()).is_err());
    }
}
