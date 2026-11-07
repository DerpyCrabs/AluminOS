use super::*;

#[test]
fn browser_case_contract() {
    let case = ImageCase::Browser;
    assert_eq!(case.id(), "browser");
    assert_eq!(case.feature(), Some("test-browser"));
    assert!(case.uses_display() && case.uses_network());
    assert!(!ImageCase::ALL.contains(&case));
    assert_eq!(limine_config(Arch::X86_64, case),
        limine_config(Arch::X86_64, ImageCase::Network).replace(
            "    resolution:",
            "    module_path: boot():/browser-resources.tar\n    module_string: aluminos-browser-resources-v1\n    resolution:"));
    assert_eq!(qemu_args_for_case(Arch::X86_64, Path::new("fat"), Path::new("code"), Path::new("vars"), case),
        qemu_args_for_case(Arch::X86_64, Path::new("fat"), Path::new("code"), Path::new("vars"), ImageCase::Network));
    assert!(!xtask::browser::ready("").unwrap());
}

#[test]
fn browser_resources_are_frozen_authenticated_inputs() {
    let temp = env::temp_dir().join(format!("browser-harness-{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp);
    fs::create_dir_all(temp.join("browser-inputs")).unwrap();
    fs::create_dir_all(temp.join("fat")).unwrap();
    // Even a plausible archive at another location must never be used.
    fs::write(temp.join("resources.tar"), b"substitute").unwrap();
    assert!(copy_browser_resources(&temp, &temp.join("fat")).is_err());
    fs::write(temp.join("browser-inputs/resources.tar"), b"tampered").unwrap();
    let mut permissions = fs::metadata(temp.join("browser-inputs/resources.tar")).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(temp.join("browser-inputs/resources.tar"), permissions).unwrap();
    assert!(copy_browser_resources(&temp, &temp.join("fat")).unwrap_err().to_string().contains("current browser input marker required"));
    fs::write(temp.join("browser-inputs/current-engine-count.txt"), b"1\n").unwrap();
    fs::write(temp.join("browser-inputs/inputs-manifest.json"),serde_json::to_vec(&serde_json::json!({"entry":"browser","resources":{"sha256":"0".repeat(64)}})).unwrap()).unwrap();
    assert!(copy_browser_resources(&temp, &temp.join("fat")).unwrap_err().to_string().contains("SHA256 mismatch"));
    assert!(!temp.join("fat/browser-resources.tar").exists());
    fs::remove_dir_all(temp).unwrap();
}

#[test]
#[ignore = "requires frozen real provisioner output on Spark"]
fn browser_real_resources_are_preserved() {
    // A required explicit fixture avoids silently skipping the positive origin check.
    let frozen = PathBuf::from(env::var_os("BROWSER_HARNESS_FROZEN_INPUTS").expect("set BROWSER_HARNESS_FROZEN_INPUTS to provisioner output on Spark"));
    let temp = env::temp_dir().join(format!("browser-real-harness-{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp);
    fs::create_dir_all(temp.join("browser-inputs")).unwrap();
    fs::create_dir_all(temp.join("fat")).unwrap();
    fs::copy(frozen.join("resources.tar"), temp.join("browser-inputs/resources.tar")).unwrap();
    for name in ["current-engine-count.txt","inputs-manifest.json"] {fs::copy(frozen.join(name),temp.join("browser-inputs").join(name)).unwrap();}
    copy_browser_resources(&temp, &temp.join("fat")).unwrap();
    let resource = temp.join("fat/browser-resources.tar");
    assert!(fs::metadata(&resource).unwrap().permissions().readonly());
    assert_eq!(fs::read(&resource).unwrap(), fs::read(frozen.join("resources.tar")).unwrap());
    verify(&resource, &browser_resource_hash(&temp).unwrap()).unwrap();
    fs::remove_dir_all(temp).unwrap();
}
