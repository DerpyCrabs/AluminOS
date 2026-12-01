//! POSIX descriptor ownership is confined here; backend files are owned objects.
extern crate alloc;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicI32, AtomicU8, Ordering};
use spin::Mutex;
use crate::native::*;
#[derive(Clone, Copy)]
struct Descriptor {
    description: usize,
    close_on_exec: bool,
}
struct Description<F, D> {
    file: Arc<F>,
    kind: Arc<KindCache>,
    position: Arc<SharedPosition<D>>,
    access: Access,
    append: bool,
    references: usize,
}
// Only the immutable type is shared. Publishing a scalar never waits for a
// preempted initializer; concurrent first observations may duplicate metadata.
struct KindCache(AtomicU8);
impl KindCache {
    fn get(&self) -> Option<FileKind> {
        match self.0.load(Ordering::Relaxed) {
            1 => Some(FileKind::Regular), 2 => Some(FileKind::Directory),
            3 => Some(FileKind::Diagnostic), 4 => Some(FileKind::Null),
            5 => Some(FileKind::Symlink), _ => None,
        }
    }
    fn observe(&self, kind: FileKind) -> FileKind {
        self.0.store(match kind {
            FileKind::Regular => 1, FileKind::Directory => 2,
            FileKind::Diagnostic => 3, FileKind::Null => 4, FileKind::Symlink => 5,
        }, Ordering::Relaxed);
        kind
    }
}
fn immutable_kind<B: NativeServices<OwnedFile = F>, F>(kind: &KindCache, backend: &B, file: &F) -> Result<FileKind> {
    if let Some(kind) = kind.get() { return Ok(kind) }
    Ok(kind.observe(backend.file_kind(file)?))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeekFrom {
    Start,
    Current,
    End,
}
pub struct Descriptors<F, const N: usize, D = ()> {
    fds: [Option<Descriptor>; N],
    reserved: [bool; N],
    descriptions: [Option<Description<F, D>>; N],
}
impl<F, const N: usize, D> Default for Descriptors<F, N, D> {
    fn default() -> Self {
        Self {
            fds: [None; N],
            reserved: [false; N],
            descriptions: core::array::from_fn(|_| None),
        }
    }
}
impl<F, const N: usize, D> Descriptors<F, N, D> {
    /// Transfer an actual native stream capability into an unused descriptor.
    /// On failure the transferred capability is dropped, never published.
    pub fn adopt(&mut self, fd: i32, file: F, access: Access) -> Result<()> {
        let target = Self::index(fd)?;
        if self.fds[target].is_some() || self.reserved[target] {
            return Err(Error::Busy);
        }
        let index = self
            .descriptions
            .iter()
            .position(Option::is_none)
            .ok_or(Error::HandleLimit)?;
        self.descriptions[index] = Some(Description {
            file: Arc::new(file),
            kind: Arc::new(KindCache(AtomicU8::new(0))),
            position: Arc::new(SharedPosition::new()),
            access,
            append: false,
            references: 1,
        });
        self.fds[target] = Some(Descriptor {
            description: index,
            close_on_exec: false,
        });
        Ok(())
    }
    pub fn relative_metadata<B: NativeServices<OwnedFile = F>>(
        &self,
        b: &B,
        fd: i32,
        path: &[u8],
        follow: bool,
    ) -> Result<Metadata> {
        let d = self.description(fd)?;
        if immutable_kind(&d.kind, b, &d.file)? != FileKind::Directory {
            return Err(Error::NotDirectory);
        }
        b.relative_metadata(&d.file, path, follow)
    }
    pub fn is_unique(&self, fd: i32) -> Result<bool> {
        Ok(self.description(fd)?.references == 1)
    }
    pub fn pin(&self, fd: i32) -> Result<Arc<F>> { Ok(Arc::clone(&self.description(fd)?.file)) }
    pub(crate) fn pin_writable(&self, fd: i32) -> Result<Arc<F>> {
        let description = self.description(fd)?;
        if !description.access.writable() { return Err(Error::BadHandle) }
        Ok(Arc::clone(&description.file))
    }
    pub(crate) fn file(&self, fd: i32) -> Result<&F> {
        Ok(&self.description(fd)?.file)
    }
    pub fn insert(&mut self, file: F, access: Access, append: bool, cloexec: bool) -> Result<i32> {
        let fd = self.next_fd(0)?;
        self.adopt(fd, file, access)?;
        let index = self.descriptor(fd)?.description;
        if let Some(d) = &mut self.descriptions[index] {
            d.append = append;
        }
        if let Some(d) = &mut self.fds[fd as usize] {
            d.close_on_exec = cloexec;
        }
        Ok(fd)
    }
    // A reserved number is invisible to descriptor operations but unavailable
    // to allocation and dup2. Each live description owns at least one fd, so
    // reserving an fd also guarantees room for its eventual description.
    pub(crate) fn reserve_open(&mut self) -> Result<i32> {
        let fd = self.next_fd(0)?;
        self.reserved[fd as usize] = true;
        Ok(fd)
    }
    pub(crate) fn finish_open(&mut self, fd: i32, result: Result<F>, access: Access, append: bool, cloexec: bool) -> Result<i32> {
        let index = Self::index(fd)?;
        if !self.reserved[index] { return Err(Error::Invalid) }
        self.reserved[index] = false;
        let file = result?;
        self.adopt(fd, file, access)?;
        let description = self.descriptor(fd)?.description;
        self.descriptions[description].as_mut().ok_or(Error::BadHandle)?.append = append;
        self.fds[index].as_mut().ok_or(Error::BadHandle)?.close_on_exec = cloexec;
        Ok(fd)
    }
    pub fn next_fd(&self, minimum: i32) -> Result<i32> {
        if minimum < 0 || minimum as usize >= N {
            return Err(Error::Invalid);
        }
        self.fds
            .iter()
            .enumerate()
            .skip(minimum as usize)
            .find(|(i, d)| d.is_none() && !self.reserved[*i])
            .map(|(i, _)| i32::try_from(i).map_err(|_| Error::Overflow))
            .unwrap_or(Err(Error::HandleLimit))
    }
    pub fn duplicate(&mut self, old: i32, minimum: i32, cloexec: bool) -> Result<i32> {
        self.descriptor(old)?;
        let fd = self.next_fd(minimum)?;
        // next_fd selects a vacant target; duplication closes nothing.
        self.dup2(old, fd, cloexec, |_|{})?;
        Ok(fd)
    }
    pub fn set_cloexec(&mut self, fd: i32, value: bool) -> Result<()> {
        let d = self
            .fds
            .get_mut(Self::index(fd)?)
            .and_then(Option::as_mut)
            .ok_or(Error::BadHandle)?;
        d.close_on_exec = value;
        Ok(())
    }
    pub fn flags(&self, fd: i32) -> Result<i32> {
        let d = self.description(fd)?;
        Ok(match d.access {
            Access::Read => 0,
            Access::Write => 1,
            Access::ReadWrite => 2,
        } | if d.append { 0o2000 } else { 0 })
    }
    pub fn set_flags(&mut self, fd: i32, flags: i32) -> Result<()> {
        let d = self.description_mut(fd)?;
        if flags & !(3 | 0o2000) != 0 {
            return Err(Error::Unsupported);
        }
        d.append = flags & 0o2000 != 0;
        Ok(())
    }
    /// Pin the open description's native owner, never the reusable descriptor
    /// number. The returned operation holds no borrow of this table or cursor.
    pub fn prepare_pread(&self, fd: i32, offset: i64, length: usize) -> Result<PinnedRead<F>> {
        if offset < 0 || length > isize::MAX as usize { return Err(Error::Invalid) }
        let description = self.description(fd)?;
        if !description.access.readable() { return Err(Error::BadHandle) }
        Ok(PinnedRead { file: Arc::clone(&description.file), kind: Arc::clone(&description.kind), offset: offset as u64, length })
    }
    pub fn pread<B: NativeServices<OwnedFile = F>>(&self, b: &B, fd: i32, offset: i64, out: &mut [u8]) -> Result<usize> {
        self.prepare_pread(fd, offset, out.len())?.read(b, out)
    }
    pub fn prepare_pwrite(&self, fd: i32, offset: i64, length: usize) -> Result<PinnedWrite<F>> {
        if offset < 0 || length > isize::MAX as usize { return Err(Error::Invalid) }
        if (offset as u64).checked_add(length as u64).is_none_or(|end| end > i64::MAX as u64) { return Err(Error::Overflow) }
        let description = self.description(fd)?;
        if !description.access.writable() { return Err(Error::BadHandle) }
        Ok(PinnedWrite { file: Arc::clone(&description.file), kind: Arc::clone(&description.kind), offset: offset as u64, length })
    }
    fn index(fd: i32) -> Result<usize> {
        let index = usize::try_from(fd).map_err(|_| Error::BadHandle)?;
        if index >= N {
            Err(Error::BadHandle)
        } else {
            Ok(index)
        }
    }
    fn descriptor(&self, fd: i32) -> Result<Descriptor> {
        self.fds[Self::index(fd)?].ok_or(Error::BadHandle)
    }
    fn description(&self, fd: i32) -> Result<&Description<F, D>> {
        self.descriptions[self.descriptor(fd)?.description]
            .as_ref()
            .ok_or(Error::BadHandle)
    }
    fn description_mut(&mut self, fd: i32) -> Result<&mut Description<F, D>> {
        let index = self.descriptor(fd)?.description;
        self.descriptions[index].as_mut().ok_or(Error::BadHandle)
    }
    pub fn open<B: NativeServices<OwnedFile = F>>(
        &mut self,
        b: &B,
        path: &[u8],
        options: OpenOptions,
        append: bool,
        close_on_exec: bool,
    ) -> Result<i32> {
        if path.is_empty() || path.contains(&0) {
            return Err(Error::Invalid);
        }
        // Reserve capacity before potentially creating/truncating a native file.
        let result = self.next_fd(0)?;
        let fd = result as usize;
        let index = self
            .descriptions
            .iter()
            .position(Option::is_none)
            .ok_or(Error::HandleLimit)?;
        let file = b.open(path, options)?;
        self.descriptions[index] = Some(Description {
            file: Arc::new(file),
            kind: Arc::new(KindCache(AtomicU8::new(0))),
            position: Arc::new(SharedPosition::new()),
            access: options.access,
            append,
            references: 1,
        });
        self.fds[fd] = Some(Descriptor {
            description: index,
            close_on_exec,
        });
        Ok(result)
    }
    pub(crate) fn retire(&mut self,mut closed:impl FnMut(&F))->Result<()> {
        if self.reserved.iter().any(|reserved|*reserved){return Err(Error::Busy)}
        for i in 0..N{if self.fds[i].is_some(){self.close(i32::try_from(i).map_err(|_|Error::Overflow)?,&mut closed)?;}}
        Ok(())
    }
    pub fn close(&mut self, fd: i32, closed:impl FnOnce(&F)) -> Result<()> {
        let index = Self::index(fd)?;
        let descriptor = self.fds[index].take().ok_or(Error::BadHandle)?;
        if let Some(description) = &mut self.descriptions[descriptor.description] {
            // Descriptor retirement and native file destruction are distinct:
            // aliases and active pins must not postpone POSIX lock release.
            closed(&description.file);
            description.references -= 1;
            if description.references == 0 {
                self.descriptions[descriptor.description] = None;
            }
        }
        Ok(())
    }
    pub fn dup2(&mut self, old: i32, new: i32, close_on_exec: bool, closed:impl FnOnce(&F)) -> Result<()> {
        let source = self.descriptor(old)?;
        let target = Self::index(new)?;
        if self.reserved[target] { return Err(Error::Busy) }
        if old == new {
            return if close_on_exec {
                Err(Error::Invalid)
            } else {
                Ok(())
            };
        }
        // Check before closing target. No resource is published on failure.
        let references = self
            .description(old)?
            .references
            .checked_add(1)
            .ok_or(Error::Overflow)?;
        if self.fds[target].is_some() {
            self.close(new,closed)?;
        }
        // Closing an alias may have reduced the same description's refcount.
        let _ = references;
        if let Some(description) = &mut self.descriptions[source.description] {
            description.references += 1;
        }
        self.fds[target] = Some(Descriptor {
            description: source.description,
            close_on_exec,
        });
        Ok(())
    }
    pub fn close_on_exec(&self, fd: i32) -> Result<bool> {
        Ok(self.descriptor(fd)?.close_on_exec)
    }
    pub fn cursor(&self, fd: i32) -> Result<u64> {
        self.description(fd)?.position.state.lock().as_ref().map(|s| s.cursor).ok_or(Error::Busy)
    }
    pub fn prepare_io(&self, fd: i32) -> Result<PinnedIo<F, D>> {
        let d = self.description(fd)?;
        Ok(PinnedIo { file: Arc::clone(&d.file), kind: Arc::clone(&d.kind), position: Arc::clone(&d.position), access: d.access, append: d.append })
    }
    pub fn read<B: NativeServices<OwnedFile = F>>(&mut self, b: &B, fd: i32, output: &mut [u8]) -> Result<usize> {
        self.prepare_io(fd)?.read(b, output)
    }
    pub fn write<B: NativeServices<OwnedFile = F>>(&mut self, b: &B, fd: i32, input: &[u8]) -> Result<usize> {
        self.prepare_io(fd)?.write(b, input)
    }
    pub fn seek<B: NativeServices<OwnedFile = F, Directory = D>>(&mut self, b: &B, fd: i32, offset: i64, origin: SeekFrom) -> Result<u64>
    where D: DirectorySnapshot { self.prepare_io(fd)?.seek(b, offset, origin) }
    pub fn metadata<B: NativeServices<OwnedFile = F>>(&self, b: &B, fd: i32) -> Result<Metadata> {
        b.metadata(&self.description(fd)?.file)
    }
    pub fn path<B: NativeServices<OwnedFile = F>>(
        &self,
        b: &B,
        fd: i32,
        output: &mut [u8],
    ) -> Result<usize> {
        b.file_path(&self.description(fd)?.file, output)
    }
    pub fn is_terminal<B: NativeServices<OwnedFile = F>>(&self, b: &B, fd: i32) -> Result<bool> {
        b.is_terminal(&self.description(fd)?.file)
    }
}

impl<F, const N: usize, D: DirectorySnapshot> Descriptors<F, N, D> {
    pub fn prepare_directory<B: NativeServices<OwnedFile = F, Directory = D>>(&mut self, b: &B, fd: i32) -> Result<()> {
        self.prepare_io(fd)?.prepare_directory(b)
    }
    pub fn read_entries<B: NativeServices<OwnedFile = F, Directory = D>>(&mut self, b: &B, fd: i32, out: &mut [u8]) -> Result<usize> {
        self.prepare_io(fd)?.read_entries(b, out)
    }
}

/// Keep this owner alive across the native operation, then drop under the
/// backend's resource-destruction mask. No descriptor-table lock is required.
pub struct PinnedRead<F> { file: Arc<F>, kind: Arc<KindCache>, offset: u64, length: usize }
impl<F> PinnedRead<F> {
    pub fn read<B: NativeServices<OwnedFile = F>>(&self, backend: &B, out: &mut [u8]) -> Result<usize> {
        if out.len() != self.length { return Err(Error::Invalid) }
        if immutable_kind(&self.kind, backend, &self.file)? != FileKind::Regular { return Err(Error::NotSeekable) }
        let count = backend.read_at(&self.file, self.offset, out)?;
        if count > out.len() { return Err(Error::Io) }
        Ok(count)
    }
}

/// Positional writes retain the owner but never acquire or modify its cursor.
/// O_APPEND affects ordinary write only; pwrite uses the supplied offset.
/// Destroy the pin under the backend resource mask after the operation.
pub struct PinnedWrite<F> { file: Arc<F>, kind: Arc<KindCache>, offset: u64, length: usize }
impl<F> PinnedWrite<F> {
    pub fn write<B: NativeServices<OwnedFile = F>>(&self, backend: &B, input: &[u8]) -> Result<usize> {
        if input.len() != self.length { return Err(Error::Invalid) }
        if immutable_kind(&self.kind, backend, &self.file)? != FileKind::Regular { return Err(Error::NotSeekable) }
        let result = backend.write(&self.file, WritePosition::At(self.offset), input)?;
        if result.bytes > input.len() || self.offset.checked_add(result.bytes as u64) != Some(result.next) { return Err(Error::Io) }
        Ok(result.bytes)
    }
}

// A cursor operation owns the state, not a lock guard, while calling the backend.
// The gate spans dup aliases and remains alive after all descriptor numbers close.
struct Position<D> { cursor: u64, directory: Option<D> }
// gate: 0 = free, 1 = owned, 2 = owned with possible waiters. A contended
// acquirer retains state 2 so release wakes remaining aliases as well.
struct SharedPosition<D> { gate: AtomicI32, state: Mutex<Option<Position<D>>> }
impl<D> SharedPosition<D> {
    fn new() -> Self { Self { gate: AtomicI32::new(0), state: Mutex::new(Some(Position { cursor: 0, directory: None })) } }
    fn acquire<'a, B: NativeServices>(&'a self, backend: &'a B) -> Result<PositionGuard<'a, B, D>> {
        if self.gate.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed).is_err() {
            loop {
                if self.gate.swap(2, Ordering::Acquire) == 0 { break }
                match backend.compare_park(&self.gate, 2, None) {
                    Ok(()) | Err(Error::CompareMismatch) => (),
                    Err(e) => return Err(e),
                }
            }
        }
        let state = { let _mask = backend.mask(); self.state.lock().take() };
        Ok(PositionGuard { shared: self, backend, state })
    }
}
struct PositionGuard<'a, B: NativeServices, D> {
    shared: &'a SharedPosition<D>, backend: &'a B, state: Option<Position<D>>,
}
impl<B: NativeServices, D> Drop for PositionGuard<'_, B, D> {
    fn drop(&mut self) {
        { let _mask = self.backend.mask(); *self.shared.state.lock() = self.state.take(); }
        if self.shared.gate.swap(0, Ordering::Release) == 2 {
            // A failed wake could strand an accepted operation indefinitely.
            if self.backend.wake(&self.shared.gate, Wake::All).is_err() { self.backend.fatal() }
        }
    }
}

/// Pin before releasing table admission; execute and wait only outside it.
/// As with PinnedRead, destroy the final owner under the backend resource mask.
pub struct PinnedIo<F, D> { file: Arc<F>, kind: Arc<KindCache>, position: Arc<SharedPosition<D>>, access: Access, append: bool }
impl<F, D> PinnedIo<F, D> {
    pub fn read<B: NativeServices<OwnedFile = F>>(
        &self,
        b: &B,
        output: &mut [u8],
    ) -> Result<usize> {
        let mut guard = self.position.acquire(b)?;
        let d = guard.state.as_mut().ok_or(Error::Io)?;
        if !self.access.readable() {
            return Err(Error::BadHandle);
        }
        if output.len() > isize::MAX as usize
            || d.cursor
                .checked_add(output.len() as u64)
                .filter(|end| *end <= i64::MAX as u64)
                .is_none()
        {
            return Err(Error::Overflow);
        }
        let count = b.read_at(&self.file, d.cursor, output)?;
        if count > output.len() {
            return Err(Error::Io);
        }
        d.cursor += count as u64;
        Ok(count)
    }
    pub fn write<B: NativeServices<OwnedFile = F>>(
        &self,
        b: &B,
        input: &[u8],
    ) -> Result<usize> {
        let mut guard = self.position.acquire(b)?;
        let d = guard.state.as_mut().ok_or(Error::Io)?;
        if !self.access.writable() {
            return Err(Error::BadHandle);
        }
        if input.len() > isize::MAX as usize || d.cursor.checked_add(input.len() as u64).is_none() {
            return Err(Error::Overflow);
        }
        let result = b.write(
            &self.file,
            if self.append {
                WritePosition::Append
            } else {
                WritePosition::At(d.cursor)
            },
            input,
        )?;
        if result.bytes > input.len() || result.next > i64::MAX as u64 {
            return Err(Error::Io);
        }
        d.cursor = result.next;
        Ok(result.bytes)
    }
    pub fn seek<B: NativeServices<OwnedFile = F, Directory = D>>(
        &self,
        b: &B,
        offset: i64,
        origin: SeekFrom,
    ) -> Result<u64>
    where
        D: DirectorySnapshot,
    {
        let mut guard = self.position.acquire(b)?;
        let d = guard.state.as_mut().ok_or(Error::Io)?;
        let metadata = if origin == SeekFrom::End { Some(b.metadata(&self.file)?) } else { None };
        let kind = match metadata {
            Some(metadata) => self.kind.observe(metadata.kind),
            None => immutable_kind(&self.kind, b, &self.file)?,
        };
        if kind == FileKind::Directory {
            if d.directory.is_none() {
                d.directory = Some(b.snapshot_directory(&self.file)?);
            }
            let limit = d.directory.as_ref().ok_or(Error::Io)?.len() as u64;
            let base = match origin {
                SeekFrom::Start => 0,
                SeekFrom::Current => d.cursor,
                SeekFrom::End => return Err(Error::Invalid),
            };
            let next = i128::from(base) + i128::from(offset);
            if next < 0 || next > i128::from(limit) {
                return Err(Error::Invalid);
            }
            d.cursor = next as u64;
            return Ok(d.cursor);
        }
        if kind != FileKind::Regular {
            return Err(Error::NotSeekable);
        }
        let base = match origin {
            SeekFrom::Start => 0,
            SeekFrom::Current => d.cursor,
            SeekFrom::End => metadata.ok_or(Error::Io)?.length,
        };
        let next = i128::from(base) + i128::from(offset);
        if next < 0 {
            return Err(Error::Invalid);
        }
        if next > i128::from(i64::MAX) {
            return Err(Error::Overflow);
        }
        d.cursor = next as u64;
        Ok(d.cursor)
    }
}
impl<F, D: DirectorySnapshot> PinnedIo<F, D> {
    pub fn prepare_directory<B: NativeServices<OwnedFile = F, Directory = D>>(
        &self,
        b: &B,
    ) -> Result<()> {
        let mut guard = self.position.acquire(b)?;
        let d = guard.state.as_mut().ok_or(Error::Io)?;
        if d.directory.is_none() {
            d.directory = Some(b.snapshot_directory(&self.file)?);
        }
        Ok(())
    }
    pub fn read_entries<B: NativeServices<OwnedFile = F, Directory = D>>(
        &self,
        b: &B,
        out: &mut [u8],
    ) -> Result<usize> {
        let mut guard = self.position.acquire(b)?;
        let d = guard.state.as_mut().ok_or(Error::Io)?;
        if !self.access.readable() {
            return Err(Error::BadHandle);
        }
        if d.directory.is_none() {
            d.directory = Some(b.snapshot_directory(&self.file)?);
        }
        let snapshot = d.directory.as_ref().ok_or(Error::Io)?;
        let start = usize::try_from(d.cursor).map_err(|_| Error::Overflow)?;
        if start > snapshot.len() {
            return Err(Error::Invalid);
        }
        // Validate the entire batch before touching output or advancing the cursor.
        let mut end = start;
        let mut bytes = 0;
        while end < snapshot.len() {
            let e = snapshot.entry(end).ok_or(Error::Io)?;
            let size = crate::directory::record_size(e.name)?;
            if size > out.len() - bytes {
                if bytes == 0 {
                    return Err(Error::Invalid);
                }
                break;
            }
            bytes += size;
            end += 1;
        }
        let mut offset = 0;
        for index in start..end {
            let e = snapshot.entry(index).ok_or(Error::Io)?;
            offset += crate::directory::encode(e, (index + 1) as u64, &mut out[offset..])?;
        }
        d.cursor = end as u64;
        Ok(bytes)
    }
}
