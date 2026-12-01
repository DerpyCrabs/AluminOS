//! Fixed-address ARM ELF startup metadata; parsing confers no RAM authority.
//! No dynamic linker, symbol lookup, allocation, TLS access or C++ invocation
//! occurs during inspection. See ADR0061 for the authentic source contract.
use crate::boot_memory::Image;
use super::personality_tls::TlsMetadata;

pub const MAX_RELOCATIONS: usize = 64;
pub const MAX_TLS_TEMPLATE: usize = 16 * 1024;
// The pinned full browser ELF contains 2,024 init callbacks. Keep a finite
// bound and validate every retained pointer; the small Cxx image uses eight.
pub const MAX_CALLBACKS: usize = 2048;
pub type Callback = unsafe extern "C" fn();
const MAX_PHDRS: usize = 16;
const MAX_SHDRS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error { Header, Bounds, Layout, Tls, Relocations, Changed, AlreadyAttempted, Callbacks }

/// Actual linker symbol *addresses*, not reads of the bytes at those addresses.
/// The absolute __tls_alignment symbol is likewise its numeric address/value.
#[derive(Clone, Copy, Debug)]
pub struct Symbols {
    /// __image_start, __text_start, __rodata_start, __data_start, __image_end.
    /// Adjacent ends (__requests_end, __text_end, __rodata_end, __data_end)
    /// must be the same symbols' boundaries in the parent's linker contract.
    pub sections: [u64; 5],
    /// __tls_start, __tls_file_end, __tls_end, __tls_alignment.
    pub tls: [u64; 4],
    /// __rela_start, __rela_end.
    pub rela: [u64; 2],
    /// [__preinit_array_start/end, __init_array_start/end, __fini_array_start/end].
    /// Capture each linker address through core::hint::black_box before numeric
    /// comparisons, including empty arrays whose distinct extern statics alias.
    pub callbacks: [[u64; 2]; 3],
}

pub struct Prepared {
    pub tls: TlsMetadata,
    initialized: [u8; MAX_TLS_TEMPLATE],
    initialized_len: usize,
    symbols: Symbols,
    original_rela: [u8; MAX_RELOCATIONS * 24],
    rela_len: usize,
    callbacks: [[u64; MAX_CALLBACKS]; 3],
    callback_counts: [usize; 3],
}

fn add(a: u64, b: u64) -> Result<u64, Error> { a.checked_add(b).ok_or(Error::Bounds) }
fn bytes(b: &[u8], at: u64, len: u64) -> Result<&[u8], Error> {
    let end = add(at, len)?;
    b.get(usize::try_from(at).map_err(|_| Error::Bounds)?..usize::try_from(end).map_err(|_| Error::Bounds)?)
        .ok_or(Error::Bounds)
}
fn word(b: &[u8], at: usize, n: usize) -> Result<u64, Error> {
    let mut v = [0; 8];
    v[..n].copy_from_slice(bytes(b, at as u64, n as u64)?);
    Ok(u64::from_le_bytes(v))
}
fn within(start: u64, length: u64, low: u64, high: u64) -> bool {
    start >= low && start.checked_add(length).is_some_and(|end| end <= high)
}

/// Bounded numeric verification and copying from authentic original ELF bytes.
/// The returned value has no file borrow; file mappings may be reclaimed after
/// this call. Uses fixed stack storage, no allocator; template cap is 16 KiB.
/// This function never dereferences image addresses. The caller must authenticate
/// the file and symbols separately before using the result for TLS or IFUNC.
pub fn prepare(file: &[u8], image: Image, symbols: Symbols) -> Result<Prepared, Error> {
    let h = bytes(file, 0, 64)?;
    if &h[..7] != b"\x7fELF\x02\x01\x01" || word(h,16,2)? != 2 || word(h,18,2)? != 183
        || word(h,20,4)? != 1 || word(h,52,2)? != 64 || word(h,54,2)? != 56 || word(h,58,2)? != 64 {
        return Err(Error::Header);
    }
    let s = symbols.sections;
    if s[0] != image.virtual_start || s[4] != image.virtual_end
        || s.windows(2).any(|p| p[0] >= p[1] || p[0] % 4096 != 0 || p[1] % 4096 != 0)
        || image.physical_range(s[0],s[4]).is_none() {
        return Err(Error::Layout);
    }
    let phnum = word(h,56,2)? as usize;
    let shnum = word(h,60,2)? as usize;
    if !(1..=MAX_PHDRS).contains(&phnum) || !(1..=MAX_SHDRS).contains(&shnum) { return Err(Error::Header); }
    let ph = bytes(file,word(h,32,8)?,(phnum*56) as u64)?;
    let sh = bytes(file,word(h,40,8)?,(shnum*64) as u64)?;
    let mut load = 0;
    let mut tls = None;
    let mut ro = (0,0,0);
    let mut data = (0,0,0);
    for p in ph.chunks_exact(56) {
        let kind = word(p,0,4)?;
        let flags = word(p,4,4)?;
        let off = word(p,8,8)?;
        let va = word(p,16,8)?;
        let fs = word(p,32,8)?;
        let ms = word(p,40,8)?;
        let align = word(p,48,8)?;
        if fs > ms || !align.is_power_of_two() || off % align != va % align { return Err(Error::Layout); }
        bytes(file,off,fs)?;
        add(va,ms)?;
        match kind {
            1 => {
                if load >= 4 || va != s[load] || add(va,ms)? != s[load+1]
                    || flags != [6,5,4,6][load] || !matches!(align,4096|2097152)
                    || image.physical % align != image.virtual_start % align { return Err(Error::Layout); }
                if load == 2 { ro = (off,va,fs); }
                if load == 3 { data = (off,va,fs); }
                load += 1;
            }
            7 => {
                if tls.is_some() || flags != 4 { return Err(Error::Tls); }
                tls = Some(TlsMetadata { file_size: fs, memory_size: ms, alignment: align, virtual_address: va, file_offset: off });
            }
            // The current script emits only these five headers. Dynamic/interp
            // and alternative loading schemes are intentionally not admitted.
            _ => return Err(Error::Header),
        }
    }
    if load != 4 { return Err(Error::Layout); }
    let tls = tls.ok_or(Error::Tls)?;
    if [tls.virtual_address, add(tls.virtual_address,tls.file_size)?, add(tls.virtual_address,tls.memory_size)?, tls.alignment] != symbols.tls
        || tls.alignment > 4096 || tls.virtual_address % tls.alignment != 0 || tls.file_offset % tls.alignment != 0
        || !within(tls.virtual_address,tls.memory_size,s[3],s[4])
        || tls.file_offset != add(data.0,tls.virtual_address.checked_sub(data.1).ok_or(Error::Tls)?)?
        || !within(tls.virtual_address,tls.file_size,data.1,add(data.1,data.2)?) {
        return Err(Error::Tls);
    }
    let [start,end] = symbols.rela;
    let len = end.checked_sub(start).ok_or(Error::Relocations)?;
    if start % 8 != 0 || len % 24 != 0 || len/24 > MAX_RELOCATIONS as u64
        || !within(start,len,ro.1,add(ro.1,ro.2)?) { return Err(Error::Relocations); }
    let offset = add(ro.0,start.checked_sub(ro.1).ok_or(Error::Relocations)?)?;
    let mut tables = 0;
    for section in sh.chunks_exact(64) {
        let kind = word(section,4,4)?;
        let flags = word(section,8,8)?;
        // Allocated REL, RELA or RELR outside this single exact table fail closed.
        if flags & 2 != 0 && matches!(kind,4|9|19) {
            if kind != 4 || flags != 2 || word(section,16,8)? != start || word(section,24,8)? != offset
                || word(section,32,8)? != len || word(section,56,8)? != 24 || word(section,48,8)? != 8 {
                return Err(Error::Relocations);
            }
            tables += 1;
        }
    }
    if (len != 0 && tables != 1) || tables > 1 { return Err(Error::Relocations); }
    if tls.file_size > MAX_TLS_TEMPLATE as u64 { return Err(Error::Tls); }
    let mut result = Prepared { tls, initialized: [0; MAX_TLS_TEMPLATE], initialized_len: tls.file_size as usize,
        symbols, original_rela: [0; MAX_RELOCATIONS * 24], rela_len: len as usize,
        callbacks: [[0; MAX_CALLBACKS]; 3], callback_counts: [0; 3] };
    result.initialized[..result.initialized_len].copy_from_slice(bytes(file,tls.file_offset,tls.file_size)?);
    result.original_rela[..result.rela_len].copy_from_slice(bytes(file,offset,len)?);
    for (index,[lo,hi]) in symbols.callbacks.into_iter().enumerate() {
        let size = hi.checked_sub(lo).ok_or(Error::Callbacks)?;
        if lo % 8 != 0 || size % 8 != 0 || size/8 > MAX_CALLBACKS as u64
            || !within(lo,size,ro.1,add(ro.1,ro.2)?) { return Err(Error::Callbacks); }
        let array = bytes(file,add(ro.0,lo.checked_sub(ro.1).ok_or(Error::Callbacks)?)?,size)?;
        result.callback_counts[index] = array.len()/8;
        for (slot,entry) in array.chunks_exact(8).enumerate() {
            let address = word(entry,0,8)?;
            if address % 4 != 0 || !within(address,4,s[1],s[2]) { return Err(Error::Callbacks); }
            result.callbacks[index][slot] = address;
        }
    }
    result.validate_loaded_relocations(&result.original_rela[..result.rela_len])?;
    Ok(result)
}

impl Prepared {
    pub fn initialized(&self) -> &[u8] { &self.initialized[..self.initialized_len] }
    #[cfg(test)]
    pub fn relocation_count(&self) -> usize { self.rela_len/24 }

    /// Pure preflight; usable for negative controls without granting execution
    /// authority. Production calls it on the actual retained linker table.
    pub fn validate_loaded_relocations(&self, loaded: &[u8]) -> Result<(), Error> {
        if loaded != &self.original_rela[..self.rela_len] { return Err(Error::Changed); }
        // The retained ARM static libc archive has no GNU IFUNC definitions.
        // Do not reinterpret x86 resolver calling conventions on this target.
        // A future actual ARM resolver needs its own audited invocation contract.
        if !loaded.is_empty() { return Err(Error::Relocations); }

        Ok(())
    }

    /// # Safety
    /// The same authenticated ELF/linker and retained image mapping contract as
    /// resolve_once applies. Parent must retain the RO image for this slice's
    /// lifetime. Actual entries must be valid upstream no-argument C callbacks.
    /// This does not authorize execution; startup order and lifecycle are owned
    /// by the parent. Empty linker arrays are admitted without reading memory.
    #[cfg(target_arch = "aarch64")]
    pub unsafe fn preinit(&self) -> Result<&[Callback], Error> {
        // SAFETY: forwarded retained image and ABI contract.
        unsafe { self.callback_slice(0) }
    }
    /// # Safety
    /// Same retained image, function ABI and separate execution contract as preinit.
    #[cfg(target_arch = "aarch64")]
    pub unsafe fn init(&self) -> Result<&[Callback], Error> {
        // SAFETY: forwarded retained image and ABI contract.
        unsafe { self.callback_slice(1) }
    }
    /// # Safety
    /// Same retained image, function ABI and separate execution contract as preinit.
    #[cfg(target_arch = "aarch64")]
    pub unsafe fn fini(&self) -> Result<&[Callback], Error> {
        // SAFETY: forwarded retained image and ABI contract.
        unsafe { self.callback_slice(2) }
    }
    #[cfg(target_arch = "aarch64")]
    unsafe fn callback_slice(&self, index: usize) -> Result<&[Callback], Error> {
        let count = self.callback_counts[index];
        if count == 0 { return Ok(&[]); }
        // SAFETY: preparation proved aligned RO bounds and bounded count; caller
        // retains authentic mappings. Compare integer bits before typed functions.
        let loaded = unsafe { core::slice::from_raw_parts(self.symbols.callbacks[index][0] as *const u64,count) };
        if loaded != &self.callbacks[index][..count] { return Err(Error::Changed); }
        // SAFETY: AArch64 function pointers have u64 layout; each non-null RX entry
        // matches the original, and the caller attests actual callback ABI/code.
        Ok(unsafe { core::slice::from_raw_parts(loaded.as_ptr().cast::<Callback>(),count) })
    }

    /// Claim static startup once after proving no runtime relocations remain.
    /// The retained ARM libraries currently need no IFUNC invocation.
    ///
    /// # Safety
    /// prepare received this running fixed-address ELF's authenticated bytes and
    /// linker symbols. Retain its exact RX/RO/RW image and callback mappings.
    /// Sole foreground CPU, interrupts masked; no constructors or foreign users
    /// have run. No alternate loader, dynamic TLS or unresolved image relocation.
    #[cfg(target_arch = "aarch64")]
    pub unsafe fn resolve_once(&self) -> Result<usize, Error> {
        use core::sync::atomic::{AtomicBool, Ordering};
        static ATTEMPTED: AtomicBool = AtomicBool::new(false);
        self.validate_loaded_relocations(&[])?;
        if ATTEMPTED.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_err() {
            return Err(Error::AlreadyAttempted);
        }
        Ok(0)
    }
}
