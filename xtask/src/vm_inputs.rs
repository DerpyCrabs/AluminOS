use serde_json::{json, Value};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
};

fn identity(path: &Path) -> io::Result<Value> {
    let m = fs::symlink_metadata(path)?;
    if !m.is_file() {
        return Err(io::Error::other("regular VM input required"));
    }
    Ok(json!([
        m.dev(),
        m.ino(),
        m.size(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
        m.mode()
    ]))
}
fn verify(path: &Path, expected: &str) -> io::Result<()> {
    let result = Command::new("sha256sum").arg(path).output()?;
    if !result.status.success()
        || String::from_utf8_lossy(&result.stdout)
            .split_whitespace()
            .next()
            != Some(expected)
    {
        return Err(io::Error::other(format!(
            "VM input SHA256 mismatch: {}",
            path.display()
        )));
    }
    Ok(())
}

/// One immutable copy per pinned input, shared by normal runs under xtask's lock.
/// Both the original and cached file identities must match the verified receipt.
pub fn prepare(cache: &Path, source: &Path, expected: &str, name: &str) -> io::Result<PathBuf> {
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::Error::other("invalid VM input digest"));
    }
    if name.is_empty() || name.contains('/') || matches!(name, "." | "..") {
        return Err(io::Error::other("VM input name"));
    }
    let directory = cache.join(expected);
    let destination = directory.join(name);
    let receipt_path = directory.join(format!("{}.json", name));
    let source = fs::canonicalize(source)?;
    let before = identity(&source)?;
    if let (Ok(bytes), Ok(cached_identity)) = (fs::read(&receipt_path), identity(&destination)) {
        if let Ok(receipt) = serde_json::from_slice::<Value>(&bytes) {
            if receipt
                == json!({"version":1,"source":source,"source_identity":before,"cached_identity":cached_identity,"sha256":expected})
            {
                return Ok(destination);
            }
        }
    }
    verify(&source, expected)?;
    fs::create_dir_all(&directory)?;
    let temporary = directory.join(format!(".input-{}", std::process::id()));
    let result = (|| {
        fs::copy(&source, &temporary)?;
        verify(&temporary, expected)?;
        if identity(&source)? != before {
            return Err(io::Error::other("VM input changed while copying"));
        }
        let mut permissions = fs::metadata(&temporary)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&temporary, permissions)?;
        fs::rename(&temporary, &destination)?;
        fs::write(
            &receipt_path,
            serde_json::to_vec(
                &json!({"version":1,"source":source,"source_identity":before,
            "cached_identity":identity(&destination)?,"sha256":expected}),
            )?,
        )?;
        Ok(destination)
    })();
    let _ = fs::remove_file(temporary);
    result
}

fn tree_identity(root: &Path) -> io::Result<Value> {
    fn walk(
        root: &Path,
        directory: &Path,
        entries: &mut serde_json::Map<String, Value>,
    ) -> io::Result<()> {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if (directory == root
                && [".git", "target", "__pycache__", ".venv"].contains(&name.as_ref()))
                || name.ends_with(".pyc")
            {
                continue;
            }
            let metadata = fs::symlink_metadata(&path)?;
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if metadata.is_dir() {
                entries.insert(relative, Value::Null);
                walk(root, &path, entries)?;
            } else {
                entries.insert(relative, identity(&path)?);
            }
        }
        Ok(())
    }
    let mut entries = serde_json::Map::new();
    walk(root, root, &mut entries)?;
    Ok(Value::Object(entries))
}

/// Cache the closed ROM tree, retaining the original pinned manifest format.
pub fn prepare_roms(cache: &Path, source: &Path, expected: &str) -> io::Result<(PathBuf, PathBuf)> {
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::Error::other("invalid ROM manifest digest"));
    }
    if source.is_symlink() {
        return Err(io::Error::other("regular ROM directory required"));
    }
    let source = fs::canonicalize(source)?;
    let before = tree_identity(&source)?;
    let directory = cache.join(expected);
    let destination = directory.join("roms");
    let manifest = directory.join("manifest.json");
    let receipt_path = directory.join("receipt.json");
    if let (Ok(bytes), Ok(cached)) = (fs::read(&receipt_path), tree_identity(&destination)) {
        if serde_json::from_slice::<Value>(&bytes).ok()
            == Some(json!({"source":source,"source_identity":before,"cached_identity":cached}))
            && verify(&manifest, expected).is_ok()
        {
            return Ok((destination, manifest));
        }
    }
    fs::create_dir_all(&directory)?;
    let temporary = directory.join(format!(".roms-{}", std::process::id()));
    let temporary_manifest = directory.join(format!(".manifest-{}", std::process::id()));
    let result = (|| {
        let status = Command::new("python3")
            .arg("-c")
            .arg(crate::launch::X86_ROM_SNAPSHOT)
            .arg(&source)
            .arg(&temporary)
            .arg(&temporary_manifest)
            .status()?;
        if !status.success() {
            return Err(io::Error::other("ROM snapshot failed"));
        }
        verify(&temporary_manifest, expected)?;
        if tree_identity(&source)? != before {
            return Err(io::Error::other("ROM source changed while copying"));
        }
        if destination.exists() {
            fs::remove_dir_all(&destination)?;
        }
        fs::rename(&temporary, &destination)?;
        fs::rename(&temporary_manifest, &manifest)?;
        fs::write(
            &receipt_path,
            serde_json::to_vec(
                &json!({"source":source,"source_identity":before,"cached_identity":tree_identity(&destination)?}),
            )?,
        )?;
        Ok((destination, manifest))
    })();
    let _ = fs::remove_dir_all(temporary);
    let _ = fs::remove_file(temporary_manifest);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rom_tree_reuse_repair_and_closed_input_set() {
        let root = std::env::temp_dir().join(format!("vm-roms-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let source = root.join("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("a.bin"), b"abc").unwrap();
        let original = root.join("original");
        let manifest = root.join("manifest.json");
        assert!(Command::new("python3")
            .arg("-c")
            .arg(crate::launch::X86_ROM_SNAPSHOT)
            .arg(&source)
            .arg(&original)
            .arg(&manifest)
            .status()
            .unwrap()
            .success());
        let output = Command::new("sha256sum").arg(&manifest).output().unwrap();
        let digest = String::from_utf8(output.stdout)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned();
        let cache = root.join("cache");
        let (tree, _) = prepare_roms(&cache, &source, &digest).unwrap();
        let before = tree_identity(&tree).unwrap();
        prepare_roms(&cache, &source, &digest).unwrap();
        assert_eq!(tree_identity(&tree).unwrap(), before);
        fs::write(tree.join("unexpected"), b"bad").unwrap();
        prepare_roms(&cache, &source, &digest).unwrap();
        assert!(!tree.join("unexpected").exists());
        fs::write(source.join("unexpected"), b"bad").unwrap();
        assert!(prepare_roms(&cache, &source, &digest).is_err());
        fs::remove_file(source.join("unexpected")).unwrap();
        std::os::unix::fs::symlink(source.join("a.bin"), source.join("link")).unwrap();
        assert!(prepare_roms(&cache, &source, &digest).is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn reuse_repairs_cache_but_rejects_changed_source() {
        let root = std::env::temp_dir().join(format!("vm-inputs-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let source = root.join("input");
        fs::write(&source, b"abc").unwrap();
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let cache = root.join("cache");
        let path = prepare(&cache, &source, digest, "input").unwrap();
        let before = identity(&path).unwrap();
        assert_eq!(prepare(&cache, &source, digest, "input").unwrap(), path);
        assert_eq!(identity(&path).unwrap(), before);
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&path, b"bad").unwrap();
        prepare(&cache, &source, digest, "input").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"abc");
        fs::write(&source, b"bad").unwrap();
        assert!(prepare(&cache, &source, digest, "input").is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
