//! Bounded USTAR resource import. This validates archive structure, not provenance.
//! Call with allocator access permitted; retain input until files are copied into
//! an owned filesystem. Only regular files are accepted, never links or devices.
use alloc::{string::String, vec::Vec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error { Format, Checksum, Path, Duplicate, Limit, Allocation }
pub struct File<'a> { path: String, bytes: &'a [u8] }
impl File<'_> {
    pub fn path(&self) -> &str { &self.path }
    pub fn bytes(&self) -> &[u8] { self.bytes }
}
fn octal(field: &[u8]) -> Result<usize, Error> {
    let start = field.iter().position(|b| *b != b' ').ok_or(Error::Format)?;
    let field = &field[start..];
    let digits = field.iter().position(|b| *b == 0 || *b == b' ').unwrap_or(field.len());
    if digits == 0 || !field[digits..].iter().all(|b| *b == 0 || *b == b' ') {
        return Err(Error::Format);
    }
    field[..digits].iter().try_fold(0usize, |n, b| {
        if !(b'0'..=b'7').contains(b) { return Err(Error::Format) }
        n.checked_mul(8).and_then(|n| n.checked_add((b-b'0') as usize)).ok_or(Error::Format)
    })
}
fn string(field: &[u8]) -> Result<&str, Error> {
    let end = field.iter().position(|b| *b == 0).unwrap_or(field.len());
    if !field[end..].iter().all(|b| *b == 0) { return Err(Error::Format) }
    core::str::from_utf8(&field[..end]).map_err(|_| Error::Path)
}
fn relative(p: &str) -> bool {
    !p.is_empty() && p.split('/').all(|s| !s.is_empty() && s != "." && s != "..")
}

/// Parse the complete archive before exposing any entries. Returned paths are
/// canonical absolute UTF-8; payloads borrow the original bytes, without copies.
/// Limits cover file count and each payload. Caller separately bounds/authenticates
/// the boot module and installs the files atomically. Directories are synthesized
/// by the filesystem importer. Two zero terminal blocks and zero padding required.
pub fn parse(bytes: &[u8], max_files: usize, max_file_bytes: usize) -> Result<Vec<File<'_>>, Error> {
    if bytes.len() % 512 != 0 { return Err(Error::Format) }
    let mut files: Vec<File<'_>> = Vec::new();
    let mut offset = 0usize;
    loop {
        let header = bytes.get(offset..offset.checked_add(512).ok_or(Error::Format)?).ok_or(Error::Format)?;
        if header.iter().all(|b| *b == 0) {
            let trailer = bytes.get(offset..).ok_or(Error::Format)?;
            if trailer.len() < 1024 || !trailer.iter().all(|b| *b == 0) { return Err(Error::Format) }
            return Ok(files);
        }
        if files.len() >= max_files { return Err(Error::Limit) }
        if &header[257..263] != b"ustar\0" || &header[263..265] != b"00"
            || !matches!(header[156], 0 | b'0') || header[157..257].iter().any(|b| *b != 0) {
            return Err(Error::Format);
        }
        let sum: usize = header.iter().enumerate().map(|(i,b)| if (148..156).contains(&i) { 32 } else { *b as usize }).sum();
        if sum != octal(&header[148..156])? { return Err(Error::Checksum) }
        let size = octal(&header[124..136])?;
        if size > max_file_bytes { return Err(Error::Limit) }
        let name = string(&header[..100])?;
        let prefix = string(&header[345..500])?;
        if !relative(name) || (!prefix.is_empty() && !relative(prefix)) { return Err(Error::Path) }
        let mut path = String::new();
        path.try_reserve_exact(2 + prefix.len() + name.len()).map_err(|_| Error::Allocation)?;
        path.push('/');
        if !prefix.is_empty() { path.push_str(prefix); path.push('/'); }
        path.push_str(name);
        if files.iter().any(|f| f.path == path) { return Err(Error::Duplicate) }
        let start = offset.checked_add(512).ok_or(Error::Format)?;
        let end = start.checked_add(size).ok_or(Error::Format)?;
        let padded = end.checked_add(511).ok_or(Error::Format)? / 512 * 512;
        let payload = bytes.get(start..end).ok_or(Error::Format)?;
        if bytes.get(end..padded).ok_or(Error::Format)?.iter().any(|b| *b != 0) { return Err(Error::Format) }
        files.try_reserve(1).map_err(|_| Error::Allocation)?;
        files.push(File { path, bytes: payload });
        offset = padded;
    }
}
