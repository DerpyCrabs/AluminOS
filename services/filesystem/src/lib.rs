#![no_std]
#![forbid(unsafe_code)]
//! Direct-call filesystem API and volatile RAM implementation. Requires an allocator.
extern crate alloc;
pub mod archive;

use alloc::{collections::BTreeMap, string::String, vec::Vec};

pub type Result<T> = core::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidPath,
    NotFound,
    AlreadyExists,
    NotDirectory,
    IsDirectory,
    DirectoryNotEmpty,
    RootRemoval,
    FileTooLarge,
    NoSpace,
    ReadOnly,
    Io,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    File,
    Directory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub kind: NodeKind,
    /// File length in bytes; zero for directories.
    pub len: u64,
}

/// Owned snapshot; removing or changing the entry does not change this value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectoryEntry {
    /// One component, not a full path.
    pub name: String,
    pub metadata: Metadata,
}

/// Backend-neutral calls. Paths are canonical absolute UTF-8 paths: `/` or
/// nonempty components separated by one slash, with no trailing slash, NUL,
/// `.` or `..` components. Each call resolves the path anew; there are no open
/// handles or identity guarantees across removal and recreation.
///
/// Reads copy at most the supplied buffer length and return zero at/past EOF.
/// Writes return the bytes written (a backend may write fewer than requested).
/// Extending writes/truncation expose zero bytes in the gap. An empty write
/// does not extend a file, regardless of offset. Creation requires an existing
/// directory parent and never replaces an entry. Removal is nonrecursive and
/// cannot remove root. Listings contain immediate children, sorted by name.
///
/// Exclusive access permits future backends to perform I/O and cache metadata
/// even during reads. Success alone makes no durability guarantee; persistence
/// and any explicit flushing policy belong to the backend/device integration.
pub trait Filesystem {
    fn create_file(&mut self, path: &str) -> Result<()>;
    fn create_dir(&mut self, path: &str) -> Result<()>;
    fn metadata(&mut self, path: &str) -> Result<Metadata>;
    fn read_dir(&mut self, path: &str) -> Result<Vec<DirectoryEntry>>;
    fn read(&mut self, path: &str, offset: u64, output: &mut [u8]) -> Result<usize>;
    fn write(&mut self, path: &str, offset: u64, input: &[u8]) -> Result<usize>;
    fn truncate(&mut self, path: &str, len: u64) -> Result<()>;
    fn remove(&mut self, path: &str) -> Result<()>;
}

enum Node {
    File(Vec<u8>),
    Directory,
}

impl Node {
    fn metadata(&self) -> Metadata {
        match self {
            Self::File(bytes) => Metadata {
                kind: NodeKind::File,
                len: bytes.len() as u64,
            },
            Self::Directory => Metadata {
                kind: NodeKind::Directory,
                len: 0,
            },
        }
    }
}

/// Volatile owned tree. Dropping it loses all data. `max_file_len` bounds each
/// file, not total heap use; sparse gaps consume real RAM. Map, string and
/// creation allocations use the allocator's normal allocation-failure policy.
/// Directory snapshots reserve owned names/entries fallibly without mutation.
pub struct RamFilesystem {
    nodes: BTreeMap<String, Node>,
    max_file_len: usize,
}

impl RamFilesystem {
    pub fn new(max_file_len: usize) -> Self {
        let mut nodes = BTreeMap::new();
        nodes.insert(String::from("/"), Node::Directory);
        Self {
            nodes,
            max_file_len,
        }
    }

    fn validate(path: &str) -> Result<()> {
        if path == "/" {
            return Ok(());
        }
        if !path.starts_with('/')
            || path.contains('\0')
            || path[1..]
                .split('/')
                .any(|c| c.is_empty() || c == "." || c == "..")
        {
            return Err(Error::InvalidPath);
        }
        Ok(())
    }

    fn lookup(&self, path: &str) -> Result<&Node> {
        Self::validate(path)?;
        for (index, _) in path.match_indices('/').skip(1) {
            match self.nodes.get(&path[..index]) {
                Some(Node::Directory) => {}
                Some(Node::File(_)) => return Err(Error::NotDirectory),
                None => return Err(Error::NotFound),
            }
        }
        self.nodes.get(path).ok_or(Error::NotFound)
    }

    fn create(&mut self, path: &str, node: Node) -> Result<()> {
        Self::validate(path)?;
        if self.nodes.contains_key(path) {
            return Err(Error::AlreadyExists);
        }
        let split = path.rfind('/').ok_or(Error::InvalidPath)?;
        let parent = if split == 0 { "/" } else { &path[..split] };
        if !matches!(self.lookup(parent)?, Node::Directory) {
            return Err(Error::NotDirectory);
        }
        self.nodes.insert(String::from(path), node);
        Ok(())
    }

    fn file_mut(&mut self, path: &str) -> Result<&mut Vec<u8>> {
        self.lookup(path)?;
        match self.nodes.get_mut(path) {
            Some(Node::File(bytes)) => Ok(bytes),
            Some(Node::Directory) => Err(Error::IsDirectory),
            None => Err(Error::NotFound),
        }
    }

    fn length(&self, len: u64) -> Result<usize> {
        let len = usize::try_from(len).map_err(|_| Error::FileTooLarge)?;
        if len > self.max_file_len || len > isize::MAX as usize {
            return Err(Error::FileTooLarge);
        }
        Ok(len)
    }

    fn resize(bytes: &mut Vec<u8>, len: usize) -> Result<()> {
        if len > bytes.len() {
            bytes
                .try_reserve(len - bytes.len())
                .map_err(|_| Error::NoSpace)?;
        }
        bytes.resize(len, 0);
        Ok(())
    }

    fn child<'a>(parent: &str, candidate: &'a str) -> Option<&'a str> {
        let suffix = candidate.strip_prefix(parent)?;
        let name = if parent == "/" {
            suffix
        } else {
            suffix.strip_prefix('/')?
        };
        if name.is_empty() || name.contains('/') {
            None
        } else {
            Some(name)
        }
    }
}

impl Filesystem for RamFilesystem {
    fn create_file(&mut self, path: &str) -> Result<()> {
        self.create(path, Node::File(Vec::new()))
    }
    fn create_dir(&mut self, path: &str) -> Result<()> {
        self.create(path, Node::Directory)
    }
    fn metadata(&mut self, path: &str) -> Result<Metadata> {
        Ok(self.lookup(path)?.metadata())
    }

    fn read_dir(&mut self, path: &str) -> Result<Vec<DirectoryEntry>> {
        if !matches!(self.lookup(path)?, Node::Directory) {
            return Err(Error::NotDirectory);
        }
        let mut entries=Vec::new();
        for (key,node) in &self.nodes {
            let Some(name)=Self::child(path,key) else{continue;};
            entries.try_reserve(1).map_err(|_|Error::NoSpace)?;
            let mut owned=String::new();
            owned.try_reserve_exact(name.len()).map_err(|_|Error::NoSpace)?;
            owned.push_str(name);
            entries.push(DirectoryEntry{name:owned,metadata:node.metadata()});
        }
        Ok(entries)
    }

    fn read(&mut self, path: &str, offset: u64, output: &mut [u8]) -> Result<usize> {
        let bytes = match self.lookup(path)? {
            Node::File(bytes) => bytes,
            Node::Directory => return Err(Error::IsDirectory),
        };
        if offset >= bytes.len() as u64 {
            return Ok(0);
        }
        let start = offset as usize;
        let count = output.len().min(bytes.len() - start);
        output[..count].copy_from_slice(&bytes[start..start + count]);
        Ok(count)
    }

    fn write(&mut self, path: &str, offset: u64, input: &[u8]) -> Result<usize> {
        self.file_mut(path)?;
        if input.is_empty() {
            return Ok(0);
        }
        let end = offset
            .checked_add(input.len() as u64)
            .ok_or(Error::FileTooLarge)?;
        let end = self.length(end)?;
        let bytes = self.file_mut(path)?;
        if end > bytes.len() {
            Self::resize(bytes, end)?;
        }
        bytes[offset as usize..end].copy_from_slice(input);
        Ok(input.len())
    }

    fn truncate(&mut self, path: &str, len: u64) -> Result<()> {
        self.file_mut(path)?;
        let len = self.length(len)?;
        Self::resize(self.file_mut(path)?, len)
    }

    fn remove(&mut self, path: &str) -> Result<()> {
        let node = self.lookup(path)?;
        if path == "/" {
            return Err(Error::RootRemoval);
        }
        if matches!(node, Node::Directory)
            && self
                .nodes
                .keys()
                .any(|key| Self::child(path, key).is_some())
        {
            return Err(Error::DirectoryNotEmpty);
        }
        self.nodes.remove(path);
        Ok(())
    }
}

/// Failed atomic replacement returns the exact unconsumed owned payload. The
/// existing file remains byte-for-byte unchanged. No durability is implied.
#[derive(Debug)]
pub struct ReplaceError { pub error:Error, pub bytes:Vec<u8> }
/// Optional typed storage extension for editors. Backends unable to guarantee
/// all-or-nothing replacement must not implement it using truncate + write.
/// Exclusive access covers version checking and replacement in the caller.
pub trait AtomicReplace:Filesystem {
    fn replace_file(&mut self,path:&str,bytes:Vec<u8>)->core::result::Result<(),ReplaceError>;
}
impl AtomicReplace for RamFilesystem {
    fn replace_file(&mut self,path:&str,bytes:Vec<u8>)->core::result::Result<(),ReplaceError>{
        if let Err(error)=self.length(bytes.len() as u64){return Err(ReplaceError{error,bytes});}
        match self.file_mut(path){
            Ok(previous)=>{*previous=bytes;Ok(())},
            Err(error)=>Err(ReplaceError{error,bytes}),
        }
    }
}
