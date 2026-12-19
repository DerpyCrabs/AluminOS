#![forbid(unsafe_code)]
//! Canonical input paths with shared asynchronous symlink resolution.
//! Directory and symlink targets are resolved without synchronous I/O loops.
extern crate alloc;
use crate::file::{lookup_cache::LookupCache, resolve::Resolve};
use crate::{Error, FileEvent, InspectFile, e4m_ffi as ffi};
use alloc::vec::Vec;
use aluminos_block::BlockDevice;
enum State<D: BlockDevice> {
    Mount(InspectFile<D>),
    Resolve(Resolve<D>, LookupCache),
    File(InspectFile<D>),
    Terminal,
}
pub struct InspectPath<D: BlockDevice> {
    state: State<D>,
    path: Vec<u8>,
}
impl<D: BlockDevice> InspectPath<D> {
    pub fn start(device: D, path: &str) -> Result<Self, Error> {
        let owned = prepare(path)?;
        Ok(Self {
            state: State::Mount(InspectFile::directory(device, 2)?),
            path: owned,
        })
    }
    fn poll_open(&mut self) -> Result<Option<crate::ReadHandle<D>>, Error> {
        match core::mem::replace(&mut self.state, State::Terminal) {
            State::File(mut file) => {
                let result = file.poll_open()?;
                let step = ffi::e4m_path_step(ffi::FILE, result.is_some(), true, ffi::OK);
                if step.stage == ffi::FILE {
                    self.state = State::File(file);
                }
                Ok(result.filter(|_| step.publish))
            }
            other => {
                self.state = other;
                if self.poll()?.is_some() {
                    return Err(Error::State);
                }
                Ok(None)
            }
        }
    }
    /// Each call advances one outer path stage and returns on pending I/O.
    pub fn poll(&mut self) -> Result<Option<FileEvent>, Error> {
        match core::mem::replace(&mut self.state, State::Terminal) {
            State::Mount(mut mount) => {
                let root = mount.poll_resolve_root()?;
                self.state =
                    match ffi::e4m_path_step(ffi::MOUNT, root.is_some(), false, ffi::OK).stage {
                        ffi::MOUNT => State::Mount(mount),
                        ffi::RESOLVE => {
                            let (d, r, inode, s) = root.ok_or(Error::State)?;
                            State::Resolve(
                                Resolve::from_root(d, r, inode, s, core::mem::take(&mut self.path)),
                                LookupCache::default(),
                            )
                        }
                        _ => return Err(Error::State),
                    };
                Ok(None)
            }
            State::Resolve(mut resolve, mut cache) => {
                let result = resolve.poll(None, &mut cache)?;
                self.state = match ffi::e4m_path_step(
                    ffi::RESOLVE,
                    result.is_some(),
                    false,
                    ffi::OK,
                )
                .stage
                {
                    ffi::RESOLVE => State::Resolve(resolve, cache),
                    ffi::FILE => {
                        let (d, r, inode) = result.ok_or(Error::State)?;
                        State::File(InspectFile::resolved(d, r, inode, Vec::new(), false)?)
                    }
                    _ => return Err(Error::State),
                };
                Ok(None)
            }
            State::File(mut file) => {
                let event = file.poll()?;
                let step = ffi::e4m_path_step(
                    ffi::FILE,
                    event.is_some(),
                    matches!(event, Some(FileEvent::End)),
                    ffi::OK,
                );
                if step.stage != ffi::TERMINAL {
                    self.state = State::File(file);
                }
                Ok(event.filter(|_| step.publish))
            }
            State::Terminal => Err(Error::State),
        }
    }
}

/// Resolves and validates a regular file before publishing its exclusive handle.
/// Each poll acquires at most one completion; no synchronous I/O bridge.
pub struct OpenPath<D: BlockDevice> {
    inner: InspectPath<D>,
}
impl<D: BlockDevice> OpenPath<D> {
    pub fn start(device: D, path: &str) -> Result<Self, Error> {
        Ok(Self {
            inner: InspectPath::start(device, path)?,
        })
    }
    pub fn poll(&mut self) -> Result<Option<crate::ReadHandle<D>>, Error> {
        self.inner.poll_open()
    }
}

pub(crate) fn prepare(path: &str) -> Result<Vec<u8>, Error> {
    checked_path(path, false)
}

/// Relative capability lookup permits dot components; resolution validates every
/// traversed inode. Absolute paths belong to the separate root-based operation.
pub(crate) fn prepare_relative(path: &str) -> Result<Vec<u8>, Error> {
    checked_path(path, true)
}

fn checked_path(path: &str, relative: bool) -> Result<Vec<u8>, Error> {
    if ffi::path(path.as_bytes(), relative).error != ffi::OK {
        return Err(Error::Unsupported);
    }
    let mut owned = Vec::new();
    owned
        .try_reserve_exact(path.len())
        .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
    owned.extend_from_slice(path.as_bytes());
    Ok(owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_and_relative_paths_keep_distinct_rules() {
        for path in ["", "/", "/x/", "/./x", "/x/..", "/a//b", "a", "/a\0b"] {
            assert_eq!(prepare(path), Err(Error::Unsupported));
        }
        for path in [".", "..", "a/../b", "目录/a"] {
            assert_eq!(prepare_relative(path).unwrap(), path.as_bytes());
        }
        for path in ["", "/x", "x/", "x//y", "a\0b"] {
            assert_eq!(prepare_relative(path), Err(Error::Unsupported));
        }
        let component = "x".repeat(255);
        let full = alloc::format!("/{component}").repeat(16);
        assert_eq!(prepare(&full).unwrap(), full.as_bytes());
        assert_eq!(prepare(&(full + "/x")), Err(Error::Unsupported));
        assert_eq!(
            prepare_relative(&(component + "x")),
            Err(Error::Unsupported)
        );
    }
}
