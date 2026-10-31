//! Explicit locations for the unchanged, authenticated x86 browser closure.
use std::{path::PathBuf, process::Command};

#[derive(Debug)]
pub struct Selection {
    pub entry_root: PathBuf,
    pub bridge_object: PathBuf,
}
impl Selection {
    pub fn select(allowed: bool, entry: Option<PathBuf>, bridge: Option<PathBuf>) -> Result<Option<Self>, String> {
        let (entry_root, bridge_object) = match (entry, bridge) {
            (None, None) => return Ok(None),
            (Some(entry), Some(bridge)) if allowed => (entry, bridge),
            (Some(_), Some(_)) => return Err("x86 C++ input overrides require an explicit x86 browser build/run/test".into()),
            _ => return Err("ALUMINOS_X86_CXX_ENTRY_ROOT and ALUMINOS_X86_CXX_BRIDGE_OBJECT must be supplied together".into()),
        };
        for (path, directory) in [(&entry_root, true), (&bridge_object, false)] {
            if !path.is_absolute() || !path.canonicalize().is_ok_and(|canonical| canonical == *path)
                || (directory && !path.is_dir()) || (!directory && !path.is_file()) {
                return Err(format!("x86 C++ input must be an absolute existing canonical {}: {}", if directory {"directory"} else {"file"}, path.display()));
            }
        }
        Ok(Some(Self { entry_root, bridge_object }))
    }
    pub fn append_to(&self, command: &mut Command) {
        command.arg("--entry-root").arg(&self.entry_root)
            .arg("--bridge-object").arg(&self.bridge_object);
    }
}
