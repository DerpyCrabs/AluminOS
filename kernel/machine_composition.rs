//! Admission for the complete deployed kernel, independent of archive discovery.
//! Included by build.rs only; source-inclusion component tests keep their own features.
use std::collections::BTreeSet;

pub const MIND_FEATURES: &[&str] = &[
    "MACHINE_MIND",
    "NATIVE_BROWSER_STORAGE",
    "NATIVE_EXT4",
    "NATIVE_HDA",
    "NATIVE_MESA",
    "NATIVE_SMP",
    "NATIVE_X86_KVM_WALL_CLOCK",
    "TEST_BLOCK",
    "TEST_BROWSER",
    "TEST_BROWSER_GOOGLE",
    "TEST_BROWSER_GPU",
    "TEST_BROWSER_GPU_SMP",
    "TEST_BROWSER_MESA",
    "TEST_BROWSER_NVIDIA",
    "TEST_BROWSER_SCANOUT",
    "TEST_BROWSER_SHELL",
    "TEST_BROWSER_SKIA",
    "TEST_BROWSER_SMP",
    "TEST_CXX",
    "TEST_CXX_EXT4",
    "TEST_CXX_THREADS",
    "TEST_DISPLAY",
    "TEST_GPU",
    "TEST_INPUT",
    "TEST_NETWORK",
    "TEST_NVIDIA",
    "TEST_NVIDIA_RETAINED",
    "TEST_SMP",
    "TEST_SMP_HOST",
    "TEST_VKQUAKE",
];

pub fn validate(target: &str, features: impl IntoIterator<Item = String>) -> Result<(), String> {
    if target != "x86_64-unknown-none" {
        return Err("only the complete Mind machine is deployed; other machines require runtime migration".into());
    }
    let actual: BTreeSet<_> = features.into_iter().collect();
    let expected: BTreeSet<_> = MIND_FEATURES.iter().map(|name| (*name).to_owned()).collect();
    if actual != expected {
        let missing: Vec<_> = expected.difference(&actual).collect();
        let extra: Vec<_> = actual.difference(&expected).collect();
        return Err(format!("kernel requires the exact machine-mind composition; missing {missing:?}, extra {extra:?}; use scripts/remote.sh build --machine mind; choose applications and diagnostics at runtime"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn complete() -> Vec<String> { MIND_FEATURES.iter().map(|value| (*value).into()).collect() }
    #[test]
    fn admits_complete_mind() { assert!(validate("x86_64-unknown-none", complete()).is_ok()); }
    #[test]
    fn rejects_every_missing_component() {
        for missing in MIND_FEATURES {
            let features = complete().into_iter().filter(|feature| feature.as_str() != *missing);
            assert!(validate("x86_64-unknown-none", features).is_err(), "{missing}");
        }
    }
    #[test]
    fn rejects_diagnostic_additions() {
        for diagnostic in ["TEST_FAIL", "TEST_EXT4_NAMESPACE", "TEST_BROWSER_SPEEDOMETER", "TEST_MEMORY_WRITE_TEXT", "UNKNOWN_FUTURE_FEATURE"] {
            let mut features = complete();
            features.push(diagnostic.into());
            assert!(validate("x86_64-unknown-none", features).is_err(), "{diagnostic}");
        }
    }
    #[test]
    fn rejects_bare_and_legacy_images() {
        for features in [vec![], vec!["TEST_EXT4_NAMESPACE".into()], vec!["TEST_BROWSER_NVIDIA".into()]] {
            assert!(validate("x86_64-unknown-none", features).is_err());
        }
    }
    #[test]
    fn does_not_admit_unmigrated_machines_or_host_kernels() {
        for target in ["aarch64-unknown-none", "x86_64-unknown-linux-gnu"] {
            assert!(validate(target, complete()).is_err());
        }
    }
}
