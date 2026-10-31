//! Volatile resource-backed volume. Authenticated static payloads stay borrowed;
//! new files and private overlays reserve all ownership before namespace commit.
//! Authentication is the composition caller's responsibility, not path lookup.
use crate::{
    AtomicCreate, AtomicReplace, AtomicTransfer, CreateError, DirectoryEntry, Error, FileReader,
    Filesystem, Metadata, NodeKind, RamFilesystem, ReadSnapshot, ReplaceError, Result, TransferMode,
};
use alloc::{string::String, sync::Arc, vec::Vec};
#[derive(Clone)]
enum Payload {
    Static(&'static [u8]),
    Owned(Arc<Vec<u8>>),
}
impl Payload {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Static(bytes) => bytes,
            Self::Owned(bytes) => bytes,
        }
    }
}
#[derive(Clone)]
enum Node {
    Directory,
    File(Payload),
}
impl Node {
    fn metadata(&self) -> Metadata {
        match self {
            Self::Directory => Metadata {
                kind: NodeKind::Directory,
                len: 0,
            },
            Self::File(bytes) => Metadata {
                kind: NodeKind::File,
                len: bytes.bytes().len() as u64,
            },
        }
    }
}
struct Entry {
    path: String,
    node: Node,
}
/// Sorted namespace with fallible reservation. Root is virtual; every other
/// directory must exist explicitly. No durability or recursive removal
/// is implied. Existing RAM/BTree allocation semantics are unchanged.
pub struct ResourceVolume {
    entries: Vec<Entry>,
    max_file_len: usize,
}
fn within(path: &str, root: &str) -> bool {
    path == root || path.strip_prefix(root).is_some_and(|tail| tail.starts_with('/'))
}
impl AtomicTransfer for ResourceVolume {
    fn transfer(&mut self, source: &str, destination: &str, mode: TransferMode, replace: bool) -> Result<()> {
        RamFilesystem::validate(source)?;
        RamFilesystem::validate(destination)?;
        if source == "/" || destination == "/" {
            return Err(Error::RootRemoval);
        }
        if within(source, destination) || within(destination, source) {
            return Err(Error::InvalidPath);
        }
        self.lookup(source)?;
        let split = destination.rfind('/').ok_or(Error::InvalidPath)?;
        let parent = if split == 0 { "/" } else { &destination[..split] };
        if !matches!(self.lookup(parent)?, Node::Directory) {
            return Err(Error::NotDirectory);
        }
        if self.index(destination).is_ok() && !replace {
            return Err(Error::AlreadyExists);
        }
        let count = self.entries.iter().filter(|entry| within(&entry.path, source)).count();
        let capacity = self.entries.len().checked_add(count).ok_or(Error::NoSpace)?;
        let mut draft = Vec::new();
        draft.try_reserve_exact(capacity).map_err(|_| Error::NoSpace)?;
        for entry in &self.entries {
            if within(&entry.path, destination)
                || (mode == TransferMode::Move && within(&entry.path, source)) {
                continue;
            }
            draft.push(Entry { path: owned(&entry.path)?, node: entry.node.clone() });
        }
        for entry in &self.entries {
            if !within(&entry.path, source) { continue; }
            let suffix = &entry.path[source.len()..];
            let len = destination.len().checked_add(suffix.len()).ok_or(Error::NoSpace)?;
            let mut path = String::new();
            path.try_reserve_exact(len).map_err(|_| Error::NoSpace)?;
            path.push_str(destination);
            path.push_str(suffix);
            draft.push(Entry { path, node: entry.node.clone() });
        }
        // Sorting is allocation-free. All names, vector slots and immutable
        // payload leases are owned before this single publication point.
        draft.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        self.entries = draft;
        Ok(())
    }
}
pub struct ResourceReader {
    bytes: Payload,
}
impl ResourceReader {
    pub fn bytes(&self) -> &[u8] {
        self.bytes.bytes()
    }
}
impl FileReader for ResourceReader {
    fn len(&self) -> u64 {
        self.bytes().len() as u64
    }
    fn read(&self, offset: u64, output: &mut [u8]) -> Result<usize> {
        read(self.bytes(), offset, output)
    }
}
fn read(bytes: &[u8], offset: u64, output: &mut [u8]) -> Result<usize> {
    if offset >= bytes.len() as u64 {
        return Ok(0);
    }
    let start = offset as usize;
    let count = output.len().min(bytes.len() - start);
    output[..count].copy_from_slice(&bytes[start..start + count]);
    Ok(count)
}
fn owned(value: &str) -> Result<String> {
    let mut result = String::new();
    result
        .try_reserve_exact(value.len())
        .map_err(|_| Error::NoSpace)?;
    result.push_str(value);
    Ok(result)
}
impl ResourceVolume {
    pub const fn empty(max_file_len: usize) -> Self {
        Self {
            entries: Vec::new(),
            max_file_len,
        }
    }
    fn index(&self, path: &str) -> core::result::Result<usize, usize> {
        self.entries
            .binary_search_by(|entry| entry.path.as_str().cmp(path))
    }
    fn lookup(&self, path: &str) -> Result<&Node> {
        RamFilesystem::validate(path)?;
        if path == "/" {
            return Ok(&Node::Directory);
        }
        for (index, _) in path.match_indices('/').skip(1) {
            match self
                .index(&path[..index])
                .ok()
                .map(|index| &self.entries[index].node)
            {
                Some(Node::Directory) => {}
                Some(Node::File(_)) => return Err(Error::NotDirectory),
                None => return Err(Error::NotFound),
            }
        }
        self.index(path)
            .map(|index| &self.entries[index].node)
            .map_err(|_| Error::NotFound)
    }
    fn file(&self, path: &str) -> Result<&Payload> {
        match self.lookup(path)? {
            Node::File(bytes) => Ok(bytes),
            Node::Directory => Err(Error::IsDirectory),
        }
    }
    fn length(&self, len: u64) -> Result<usize> {
        let len = usize::try_from(len).map_err(|_| Error::FileTooLarge)?;
        if len > self.max_file_len || len > isize::MAX as usize {
            return Err(Error::FileTooLarge);
        }
        Ok(len)
    }
    fn admit(&self, path: &str) -> Result<usize> {
        RamFilesystem::validate(path)?;
        if path == "/" {
            return Err(Error::AlreadyExists);
        }
        let index = match self.index(path) {
            Ok(_) => return Err(Error::AlreadyExists),
            Err(index) => index,
        };
        let split = path.rfind('/').ok_or(Error::InvalidPath)?;
        let parent = if split == 0 { "/" } else { &path[..split] };
        if !matches!(self.lookup(parent)?, Node::Directory) {
            return Err(Error::NotDirectory);
        }
        Ok(index)
    }
    fn reserve_entry(&mut self, path: &str) -> Result<(usize, String)> {
        let index = self.admit(path)?;
        let name = owned(path)?;
        self.entries.try_reserve(1).map_err(|_| Error::NoSpace)?;
        Ok((index, name))
    }
    fn insert(&mut self, index: usize, path: String, node: Node) {
        debug_assert!(self.entries.len() < self.entries.capacity());
        self.entries.insert(index, Entry { path, node });
    }
    /// Install one explicitly authenticated resource without copying its bytes.
    /// The caller supplies parents first. Any rejection leaves names unchanged.
    pub fn install_file(&mut self, path: &str, bytes: &'static [u8]) -> Result<()> {
        self.length(bytes.len() as u64)?;
        let (index, name) = self.reserve_entry(path)?;
        self.insert(index, name, Node::File(Payload::Static(bytes)));
        Ok(())
    }
    fn commit_payload(&mut self, path: &str, payload: Payload) {
        let index = self.index(path).expect("validated exclusive file");
        self.entries[index].node = Node::File(payload);
    }
    // Build every byte and ownership record before publishing the new version.
    fn changed(&self, path: &str, len: usize, write: Option<(usize, &[u8])>) -> Result<Payload> {
        let previous = self.file(path)?.bytes();
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).map_err(|_| Error::NoSpace)?;
        bytes.extend_from_slice(&previous[..previous.len().min(len)]);
        bytes.resize(len, 0);
        if let Some((offset, input)) = write {
            bytes[offset..offset + input.len()].copy_from_slice(input);
        }
        let mut owner = Arc::try_new(Vec::new()).map_err(|_| Error::NoSpace)?;
        *Arc::get_mut(&mut owner).expect("exclusive overlay") = bytes;
        Ok(Payload::Owned(owner))
    }
}
impl Filesystem for ResourceVolume {
    fn create_file(&mut self, path: &str) -> Result<()> {
        self.create_file_with(path, Vec::new())
            .map_err(|error| error.error)
    }
    fn create_dir(&mut self, path: &str) -> Result<()> {
        let (index, name) = self.reserve_entry(path)?;
        self.insert(index, name, Node::Directory);
        Ok(())
    }
    fn metadata(&mut self, path: &str) -> Result<Metadata> {
        Ok(self.lookup(path)?.metadata())
    }
    fn read_dir(&mut self, path: &str) -> Result<Vec<DirectoryEntry>> {
        if !matches!(self.lookup(path)?, Node::Directory) {
            return Err(Error::NotDirectory);
        }
        let mut result = Vec::new();
        for entry in &self.entries {
            if let Some(name) = RamFilesystem::child(path, &entry.path) {
                result.try_reserve(1).map_err(|_| Error::NoSpace)?;
                let name = owned(name)?;
                result.push(DirectoryEntry {
                    name,
                    metadata: entry.node.metadata(),
                });
            }
        }
        Ok(result)
    }
    fn read(&mut self, path: &str, offset: u64, output: &mut [u8]) -> Result<usize> {
        read(self.file(path)?.bytes(), offset, output)
    }
    fn write(&mut self, path: &str, offset: u64, input: &[u8]) -> Result<usize> {
        let current = self.file(path)?.bytes().len();
        if input.is_empty() {
            return Ok(0);
        }
        let end = self.length(
            offset
                .checked_add(input.len() as u64)
                .ok_or(Error::FileTooLarge)?,
        )?;
        let payload = self.changed(path, current.max(end), Some((offset as usize, input)))?;
        self.commit_payload(path, payload);
        Ok(input.len())
    }
    fn truncate(&mut self, path: &str, len: u64) -> Result<()> {
        let current = self.file(path)?.bytes().len();
        let len = self.length(len)?;
        if current == len {
            return Ok(());
        }
        let payload = self.changed(path, len, None)?;
        self.commit_payload(path, payload);
        Ok(())
    }
    fn remove(&mut self, path: &str) -> Result<()> {
        let node = self.lookup(path)?;
        if path == "/" {
            return Err(Error::RootRemoval);
        }
        if matches!(node, Node::Directory)
            && self
                .entries
                .iter()
                .any(|entry| RamFilesystem::child(path, &entry.path).is_some())
        {
            return Err(Error::DirectoryNotEmpty);
        }
        let index = self.index(path).expect("validated removal");
        self.entries.remove(index);
        Ok(())
    }
}
impl ReadSnapshot for ResourceVolume {
    type Reader = ResourceReader;
    fn read_snapshot(&mut self, path: &str) -> Result<ResourceReader> {
        Ok(ResourceReader {
            bytes: self.file(path)?.clone(),
        })
    }
}
impl AtomicReplace for ResourceVolume {
    fn replace_file(
        &mut self,
        path: &str,
        bytes: Vec<u8>,
    ) -> core::result::Result<(), ReplaceError> {
        if let Err(error) = self
            .length(bytes.len() as u64)
            .and_then(|_| self.file(path).map(|_| ()))
        {
            return Err(ReplaceError { error, bytes });
        }
        let mut owner = match Arc::try_new(Vec::new()) {
            Ok(owner) => owner,
            Err(_) => {
                return Err(ReplaceError {
                    error: Error::NoSpace,
                    bytes,
                });
            }
        };
        *Arc::get_mut(&mut owner).expect("exclusive replacement") = bytes;
        self.commit_payload(path, Payload::Owned(owner));
        Ok(())
    }
}
impl AtomicCreate for ResourceVolume {
    fn create_file_with(
        &mut self,
        path: &str,
        bytes: Vec<u8>,
    ) -> core::result::Result<(), CreateError> {
        if let Err(error) = self.length(bytes.len() as u64) {
            return Err(CreateError { error, bytes });
        }
        let (index, name) = match self.reserve_entry(path) {
            Ok(entry) => entry,
            Err(error) => return Err(CreateError { error, bytes }),
        };
        let mut owner = match Arc::try_new(Vec::new()) {
            Ok(owner) => owner,
            Err(_) => {
                return Err(CreateError {
                    error: Error::NoSpace,
                    bytes,
                });
            }
        };
        *Arc::get_mut(&mut owner).expect("exclusive creation") = bytes;
        self.insert(index, name, Node::File(Payload::Owned(owner)));
        Ok(())
    }
}
