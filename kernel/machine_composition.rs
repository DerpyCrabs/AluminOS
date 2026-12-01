//! The production kernel accepts only a native bare-metal target and zero feature selectors.
pub fn validate(target: &str, features: impl IntoIterator<Item = String>) -> Result<(), String> {
    if !["x86_64-unknown-none", "aarch64-unknown-none"].contains(&target) {
        return Err(format!("unsupported bare-metal target {target}"));
    }
    if let Some(feature) = features.into_iter().next() {
        return Err(format!("kernel build feature {feature} would change the system image"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_targets_require_no_kernel_features() {
        for target in ["x86_64-unknown-none", "aarch64-unknown-none"] {
            assert!(validate(target, []).is_ok());
            for feature in ["SYSTEM", "TEST_BROWSER", "TEST_SMP_HOST"] {
                assert!(validate(target, [feature.to_owned()]).is_err());
            }
        }
        assert!(validate("x86_64-unknown-linux-gnu", []).is_err());
    }
}
