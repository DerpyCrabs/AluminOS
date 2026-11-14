use std::{fs, path::PathBuf};
use xtask::x86_inputs::Selection;

fn inputs(label: &str) -> (PathBuf, PathBuf) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
        .join("target/x86-input-tests").join(format!("{}-{label}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let bridge = root.join("allocator bridge.o");
    fs::write(&bridge, b"test object; freezer authenticates payload").unwrap();
    (root, bridge)
}

#[test]
fn explicit_pair_admits_existing_regular_inputs() {
    let (root, bridge) = inputs("admit");
    assert!(Selection::select(true, Some(root), Some(bridge)).unwrap().is_some());
    assert!(Selection::select(false, None, None).unwrap().is_none());
}

#[test]
fn partial_wrong_target_relative_missing_and_wrong_kind_are_rejected() {
    let (root, bridge) = inputs("reject");
    assert!(Selection::select(true, Some(root.clone()), None).is_err());
    assert!(Selection::select(true, None, Some(bridge.clone())).is_err());
    assert!(Selection::select(false, Some(root.clone()), Some(bridge.clone())).is_err());
    assert!(Selection::select(true, Some(PathBuf::from("relative")), Some(bridge.clone())).is_err());
    assert!(Selection::select(true, Some(root.join("missing")), Some(bridge.clone())).is_err());
    assert!(Selection::select(true, Some(bridge), Some(root)).is_err());
}

#[test]
#[cfg(unix)]
fn symlinked_payload_and_directory_are_rejected() {
    use std::os::unix::fs::symlink;
    let (root, bridge) = inputs("symlink");
    let alias = root.join("bridge-alias");
    if !alias.exists() { symlink(&bridge, &alias).unwrap(); }
    assert!(Selection::select(true, Some(root.clone()), Some(alias)).is_err());
    let alias = root.join("directory-alias");
    if !alias.exists() { symlink(&root, &alias).unwrap(); }
    assert!(Selection::select(true, Some(alias), Some(bridge)).is_err());
}
