use std::{fs, path::PathBuf, process::Command};

#[test]
fn pinned_rom_schema_and_bytes_survive_source_snapshot_policy_updates() {
    let root=PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
        .join(format!("target/rom-snapshot-tests/{}",std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let source=root.join("source"); fs::create_dir(&source).unwrap();
    fs::write(source.join("rom.bin"),b"rom").unwrap();
    let run=|name:&str| Command::new("python3").args(["-B","-c",xtask::launch::X86_ROM_SNAPSHOT])
        .arg(&source).arg(root.join(name)).arg(root.join(format!("{name}.json"))).output().unwrap();
    assert!(run("first").status.success());
    let first:serde_json::Value=serde_json::from_slice(&fs::read(root.join("first.json")).unwrap()).unwrap();
    assert_eq!(first["excluded_root_directories"],serde_json::json!([".git",".venv","__pycache__","target"]));
    assert!(first.get("excluded_directory_names").is_none());
    assert_eq!(first["files"].as_object().unwrap().len(),1);
    fs::write(source.join("rom.bin"),b"changed").unwrap();
    assert!(run("changed").status.success());
    let changed:serde_json::Value=serde_json::from_slice(&fs::read(root.join("changed.json")).unwrap()).unwrap();
    assert_ne!(first["files"],changed["files"]);
    std::os::unix::fs::symlink(source.join("rom.bin"),source.join("escape")).unwrap();
    assert!(!run("symlink").status.success());
}
