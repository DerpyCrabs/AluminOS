//! POSIX descriptor ownership is confined here; backend files are owned objects.
extern crate alloc;
use alloc::sync::Arc;
use crate::native::*;
#[derive(Clone, Copy)]
struct Descriptor {
    description: usize,
    close_on_exec: bool,
}
struct Description<F, D> {
    directory: Option<D>,
    file: Arc<F>,
    cursor: u64,
    access: Access,
    append: bool,
    references: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeekFrom {
    Start,
    Current,
    End,
}
pub struct Descriptors<F, const N: usize, D = ()> {
    fds: [Option<Descriptor>; N],
    descriptions: [Option<Description<F, D>>; N],
}
impl<F, const N: usize, D> Default for Descriptors<F, N, D> {
    fn default() -> Self {
        Self {
            fds: [None; N],
            descriptions: core::array::from_fn(|_| None),
        }
    }
}
impl<F, const N: usize, D> Descriptors<F, N, D> {
    /// Transfer an actual native stream capability into an unused descriptor.
    /// On failure the transferred capability is dropped, never published.
    pub fn adopt(&mut self, fd: i32, file: F, access: Access) -> Result<()> {
        let target = Self::index(fd)?;
        if self.fds[target].is_some() {
            return Err(Error::Busy);
        }
        let index = self
            .descriptions
            .iter()
            .position(Option::is_none)
            .ok_or(Error::HandleLimit)?;
        self.descriptions[index] = Some(Description {
            directory: None,
            file: Arc::new(file),
            cursor: 0,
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
        if b.metadata(&d.file)?.kind != FileKind::Directory {
            return Err(Error::NotDirectory);
        }
        b.relative_metadata(&d.file, path, follow)
    }
    pub fn pin(&self, fd: i32) -> Result<Arc<F>> { Ok(Arc::clone(&self.description(fd)?.file)) }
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
    pub fn next_fd(&self, minimum: i32) -> Result<i32> {
        if minimum < 0 || minimum as usize >= N {
            return Err(Error::Invalid);
        }
        self.fds
            .iter()
            .enumerate()
            .skip(minimum as usize)
            .find(|(_, d)| d.is_none())
            .map(|(i, _)| i32::try_from(i).map_err(|_| Error::Overflow))
            .unwrap_or(Err(Error::HandleLimit))
    }
    pub fn duplicate(&mut self, old: i32, minimum: i32, cloexec: bool) -> Result<i32> {
        self.descriptor(old)?;
        let fd = self.next_fd(minimum)?;
        self.dup2(old, fd, cloexec)?;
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
        Ok(PinnedRead { file: Arc::clone(&description.file), offset: offset as u64, length })
    }
    pub fn pread<B: NativeServices<OwnedFile = F>>(&self, b: &B, fd: i32, offset: i64, out: &mut [u8]) -> Result<usize> {
        self.prepare_pread(fd, offset, out.len())?.read(b, out)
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
        let fd = self
            .fds
            .iter()
            .position(Option::is_none)
            .ok_or(Error::HandleLimit)?;
        let result = i32::try_from(fd).map_err(|_| Error::Overflow)?;
        let index = self
            .descriptions
            .iter()
            .position(Option::is_none)
            .ok_or(Error::HandleLimit)?;
        let file = b.open(path, options)?;
        self.descriptions[index] = Some(Description {
            directory: None,
            file: Arc::new(file),
            cursor: 0,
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
    pub fn close(&mut self, fd: i32) -> Result<()> {
        let index = Self::index(fd)?;
        let descriptor = self.fds[index].take().ok_or(Error::BadHandle)?;
        if let Some(description) = &mut self.descriptions[descriptor.description] {
            description.references -= 1;
            if description.references == 0 {
                self.descriptions[descriptor.description] = None;
            }
        }
        Ok(())
    }
    pub fn dup2(&mut self, old: i32, new: i32, close_on_exec: bool) -> Result<()> {
        let source = self.descriptor(old)?;
        let target = Self::index(new)?;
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
            self.close(new)?;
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
        Ok(self.description(fd)?.cursor)
    }
    pub fn read<B: NativeServices<OwnedFile = F>>(
        &mut self,
        b: &B,
        fd: i32,
        output: &mut [u8],
    ) -> Result<usize> {
        let d = self.description_mut(fd)?;
        if !d.access.readable() {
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
        let count = b.read_at(&d.file, d.cursor, output)?;
        if count > output.len() {
            return Err(Error::Io);
        }
        d.cursor += count as u64;
        Ok(count)
    }
    pub fn write<B: NativeServices<OwnedFile = F>>(
        &mut self,
        b: &B,
        fd: i32,
        input: &[u8],
    ) -> Result<usize> {
        let d = self.description_mut(fd)?;
        if !d.access.writable() {
            return Err(Error::BadHandle);
        }
        if input.len() > isize::MAX as usize || d.cursor.checked_add(input.len() as u64).is_none() {
            return Err(Error::Overflow);
        }
        let result = b.write(
            &d.file,
            if d.append {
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
        &mut self,
        b: &B,
        fd: i32,
        offset: i64,
        origin: SeekFrom,
    ) -> Result<u64>
    where
        D: DirectorySnapshot,
    {
        let d = self.description_mut(fd)?;
        let metadata = b.metadata(&d.file)?;
        if metadata.kind == FileKind::Directory {
            if d.directory.is_none() {
                d.directory = Some(b.snapshot_directory(&d.file)?);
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
        if metadata.kind != FileKind::Regular {
            return Err(Error::NotSeekable);
        }
        let base = match origin {
            SeekFrom::Start => 0,
            SeekFrom::Current => d.cursor,
            SeekFrom::End => metadata.length,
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
    pub fn prepare_directory<B: NativeServices<OwnedFile = F, Directory = D>>(
        &mut self,
        b: &B,
        fd: i32,
    ) -> Result<()> {
        let d = self.description_mut(fd)?;
        if d.directory.is_none() {
            d.directory = Some(b.snapshot_directory(&d.file)?);
        }
        Ok(())
    }
    pub fn read_entries<B: NativeServices<OwnedFile = F, Directory = D>>(
        &mut self,
        b: &B,
        fd: i32,
        out: &mut [u8],
    ) -> Result<usize> {
        let d = self.description_mut(fd)?;
        if !d.access.readable() {
            return Err(Error::BadHandle);
        }
        if d.directory.is_none() {
            d.directory = Some(b.snapshot_directory(&d.file)?);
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

/// Keep this owner alive across the native operation, then drop under the
/// backend's resource-destruction mask. No descriptor-table lock is required.
pub struct PinnedRead<F> { file: Arc<F>, offset: u64, length: usize }
impl<F> PinnedRead<F> {
    pub fn read<B: NativeServices<OwnedFile = F>>(&self, backend: &B, out: &mut [u8]) -> Result<usize> {
        if out.len() != self.length { return Err(Error::Invalid) }
        if backend.metadata(&self.file)?.kind != FileKind::Regular { return Err(Error::NotSeekable) }
        let count = backend.read_at(&self.file, self.offset, out)?;
        if count > out.len() { return Err(Error::Io) }
        Ok(count)
    }
}
