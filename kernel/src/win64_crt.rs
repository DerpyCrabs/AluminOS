#![allow(unused_unsafe)]
use alloc::{boxed::Box, collections::BTreeSet, vec, vec::Vec};
use aluminos_win64::abi::UcrtApi;
use core::{
    ffi::{c_char, c_int, c_void},
    ptr, slice,
};

use crate::{
    arch::win64::{call_win64_callback, exit_win64_thread, win64_fn, with_kernel_gs},
    derpl_bridge::win64_crt_locale::{self as crt, Slot},
    win64_extended::{copy, get, kernel, put},
    win64_runtime::{
        cp2077 as rt, get_env_var_cstr, read_ansi_string_pub, read_ext4_file_opt, read_wide_string_pub,
        spawn_win64_thread, write_ext4_file_opt, write_stdout_bytes,
    },
};

unsafe extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn calloc(nmemb: usize, size: usize) -> *mut c_void;
    fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
}

// Reset runs after the guest threads have joined, without a current TEB.
static ACTIVE_PIDS: spin::Mutex<BTreeSet<u32>> = spin::Mutex::new(BTreeSet::new());

fn pid() -> u32 {
    let id = rt::pid();
    ACTIVE_PIDS.lock().insert(id);
    id
}

fn save(path: &[u8], data: &[u8]) -> bool {
    core::str::from_utf8(path).is_ok_and(|name| write_ext4_file_opt(name, data))
}

pub(crate) fn reset_crt_state() {
    let ids = core::mem::take(&mut *ACTIVE_PIDS.lock());
    for id in ids {
        crt::retire(id, &mut save);
    }
}

pub(crate) fn resolve_ucrt_symbol(name: &str) -> Option<u64> {
    let Some(api) = UcrtApi::lookup(name) else {
        return resolve_msvcrt_compat_symbol(name);
    };
    Some(match api {
        UcrtApi::Malloc => crt_malloc as *const () as u64,
        UcrtApi::Calloc => crt_calloc as *const () as u64,
        UcrtApi::Realloc => crt_realloc as *const () as u64,
        UcrtApi::Free => crt_free as *const () as u64,
        UcrtApi::AlignedMalloc => crt_aligned_malloc as *const () as u64,
        UcrtApi::AlignedFree => crt_aligned_free as *const () as u64,
        UcrtApi::Memcpy => crt_memcpy as *const () as u64,
        UcrtApi::Memmove => crt_memmove as *const () as u64,
        UcrtApi::Memset => crt_memset as *const () as u64,
        UcrtApi::Memcmp => crt_memcmp as *const () as u64,
        UcrtApi::Memchr => crt_memchr as *const () as u64,
        UcrtApi::Strlen => crt_strlen as *const () as u64,
        UcrtApi::Strnlen => crt_strnlen as *const () as u64,
        UcrtApi::Strcmp | UcrtApi::Strcoll => crt_strcmp as *const () as u64,
        UcrtApi::Strncmp => crt_strncmp as *const () as u64,
        UcrtApi::Strcpy => crt_strcpy as *const () as u64,
        UcrtApi::Strncpy => crt_strncpy as *const () as u64,
        UcrtApi::Strncat => crt_strncat as *const () as u64,
        UcrtApi::Strchr => crt_strchr as *const () as u64,
        UcrtApi::Strrchr => crt_strrchr as *const () as u64,
        UcrtApi::Strstr => crt_strstr as *const () as u64,
        UcrtApi::Strdup => crt_strdup as *const () as u64,
        UcrtApi::Strxfrm => crt_strxfrm as *const () as u64,
        UcrtApi::Strerror => crt_strerror as *const () as u64,
        UcrtApi::Wcslen => crt_wcslen as *const () as u64,
        UcrtApi::Wcsnlen => crt_wcsnlen as *const () as u64,
        UcrtApi::Wcscmp | UcrtApi::Wcscoll => crt_wcscmp as *const () as u64,
        UcrtApi::Wcsicmp => crt_wcsicmp as *const () as u64,
        UcrtApi::Wcsxfrm => crt_wcsxfrm as *const () as u64,
        UcrtApi::Tolower => crt_tolower as *const () as u64,
        UcrtApi::Towlower => crt_towlower as *const () as u64,
        UcrtApi::Towupper => crt_towupper as *const () as u64,
        UcrtApi::Isalnum => crt_isalnum as *const () as u64,
        UcrtApi::Isalpha => crt_isalpha as *const () as u64,
        UcrtApi::Isdigit => crt_isdigit as *const () as u64,
        UcrtApi::Isprint => crt_isprint as *const () as u64,
        UcrtApi::Isspace => crt_isspace as *const () as u64,
        UcrtApi::Isxdigit => crt_isxdigit as *const () as u64,
        UcrtApi::Wctype => crt_wctype as *const () as u64,
        UcrtApi::Iswctype => crt_iswctype as *const () as u64,
        UcrtApi::Mbrlen => crt_mbrlen as *const () as u64,
        UcrtApi::Mbrtowc => crt_mbrtowc as *const () as u64,
        UcrtApi::Mbsrtowcs => crt_mbsrtowcs as *const () as u64,
        UcrtApi::Wcrtomb => crt_wcrtomb as *const () as u64,
        UcrtApi::Strtol => crt_strtol as *const () as u64,
        UcrtApi::Strtoll => crt_strtoll as *const () as u64,
        UcrtApi::Strtoul => crt_strtoul as *const () as u64,
        UcrtApi::Strtoull => crt_strtoull as *const () as u64,
        UcrtApi::Fmaxf => crt_fmaxf as *const () as u64,
        UcrtApi::Fminf => crt_fminf as *const () as u64,
        UcrtApi::Powf => crt_powf as *const () as u64,
        UcrtApi::Roundf => crt_roundf as *const () as u64,
        UcrtApi::Lroundf => crt_lroundf as *const () as u64,
        UcrtApi::MbCurMaxFunc => crt_mb_cur_max as *const () as u64,
        UcrtApi::Localeconv => crt_localeconv as *const () as u64,
        UcrtApi::Setlocale => crt_setlocale as *const () as u64,
        UcrtApi::Errno => crt_errno as *const () as u64,
        UcrtApi::Initterm => crt_initterm as *const () as u64,
        UcrtApi::InittermE => crt_initterm_e as *const () as u64,
        UcrtApi::InitializeOnexitTable => crt_init_onexit_table as *const () as u64,
        UcrtApi::RegisterOnexitFunction => crt_register_onexit as *const () as u64,
        UcrtApi::ExecuteOnexitTable => crt_execute_onexit_table as *const () as u64,
        UcrtApi::Beginthreadex => crt_beginthreadex as *const () as u64,
        UcrtApi::Endthreadex => crt_endthreadex as *const () as u64,
        UcrtApi::Abort => {
            let stub = crate::arch::win64::abort_thunk_addr();
            if stub != 0 { stub } else { crt_abort as *const () as u64 }
        }
        UcrtApi::Exit => crt_immediate_exit as *const () as u64,
        UcrtApi::Assert => crt_assert as *const () as u64,
        UcrtApi::IntrinsicSetjmp => crt_setjmp as *const () as u64,
        UcrtApi::Longjmp => crt_longjmp as *const () as u64,
        UcrtApi::Qsort => crt_qsort as *const () as u64,
        UcrtApi::RandS => crt_rand_s as *const () as u64,
        UcrtApi::Getenv => crt_getenv as *const () as u64,
        UcrtApi::AcrtIobFunc => crt_acrt_iob_func as *const () as u64,
        UcrtApi::StdioCommonVfprintf => crt_stdio_vfprintf as *const () as u64,
        UcrtApi::StdioCommonVfwprintf => crt_stdio_vfwprintf as *const () as u64,
        UcrtApi::StdioCommonVsprintf => crt_stdio_vsprintf as *const () as u64,
        UcrtApi::Fopen => crt_fopen as *const () as u64,
        UcrtApi::Wfopen => crt_wfopen as *const () as u64,
        UcrtApi::WfopenS => crt_wfopen_s as *const () as u64,
        UcrtApi::Fdopen => crt_fdopen as *const () as u64,
        UcrtApi::Fclose => crt_fclose as *const () as u64,
        UcrtApi::Fflush => crt_fflush as *const () as u64,
        UcrtApi::Fread => crt_fread as *const () as u64,
        UcrtApi::Fwrite => crt_fwrite as *const () as u64,
        UcrtApi::Fseek => crt_fseek as *const () as u64,
        UcrtApi::Fseeki64 => crt_fseeki64 as *const () as u64,
        UcrtApi::Ftell => crt_ftell as *const () as u64,
        UcrtApi::Ftelli64 => crt_ftelli64 as *const () as u64,
        UcrtApi::Rewind => crt_rewind as *const () as u64,
        UcrtApi::Fgets => crt_fgets as *const () as u64,
        UcrtApi::Fputc | UcrtApi::Putc => crt_fputc as *const () as u64,
        UcrtApi::Fputs => crt_fputs as *const () as u64,
        UcrtApi::Fputwc | UcrtApi::Putwc => crt_fputwc as *const () as u64,
        UcrtApi::Getc => crt_getc as *const () as u64,
        UcrtApi::Getwc => crt_getwc as *const () as u64,
        UcrtApi::Ungetc => crt_ungetc as *const () as u64,
        UcrtApi::Ungetwc => crt_ungetwc as *const () as u64,
        UcrtApi::Setvbuf => crt_zero_4 as *const () as u64,
        UcrtApi::Fileno => crt_fileno as *const () as u64,
        UcrtApi::GetOsfhandle => crt_get_osfhandle as *const () as u64,
        UcrtApi::Open => crt_open as *const () as u64,
        UcrtApi::Close => crt_close as *const () as u64,
        UcrtApi::Read => crt_read as *const () as u64,
        UcrtApi::Write => crt_write as *const () as u64,
        UcrtApi::Lseeki64 => crt_lseeki64 as *const () as u64,
        UcrtApi::Fstat64 => crt_fstat64 as *const () as u64,
        UcrtApi::Setmode => crt_zero_2 as *const () as u64,
        UcrtApi::LockFile | UcrtApi::UnlockFile => crt_noop_1 as *const () as u64,
        UcrtApi::Strftime => crt_strftime as *const () as u64,
        UcrtApi::Wcsftime => crt_wcsftime as *const () as u64,
    })
}

// SAFETY: ABI callers supply live spans for the duration of one synchronous call.
// A zero count may be paired with a null pointer.
unsafe fn input<'a>(p: *const u8, len: usize) -> &'a [u8] {
    if p.is_null() || len > isize::MAX as usize {
        return &[];
    }
    unsafe { slice::from_raw_parts(p, len) }
}

unsafe fn output<'a>(p: *mut u8, len: usize) -> &'a mut [u8] {
    if p.is_null() || len > isize::MAX as usize {
        return &mut [];
    }
    unsafe { slice::from_raw_parts_mut(p, len) }
}

// Include the terminator when present so searches can find it. Never borrow
// past the last readable unit, even if the caller supplied a larger bound.
unsafe fn terminated<'a, T: Copy + Default + Eq>(s: *const T, max: usize) -> &'a [u8] {
    if s.is_null() {
        return &[];
    }
    let mut n = 0;
    while n < max {
        let c = unsafe { s.add(n).read_unaligned() };
        n += 1;
        if c == T::default() {
            break;
        }
    }
    unsafe { input(s.cast(), n * size_of::<T>()) }
}

fn compare<T: Copy + Default + Eq>(a: *const T, b: *const T, max: usize, op: u32) -> i32 {
    if a.is_null() || b.is_null() {
        return 0;
    }
    unsafe { crt::string(op, max, 0, terminated(a, max), terminated(b, max), &mut []).value as i32 }
}

fn find<T: Copy + Default + Eq>(p: *const T, op: u32, c: u32) -> *const T {
    let index = crt::string(op, usize::MAX, c, unsafe { terminated(p, usize::MAX) }, &[], &mut []).value;
    if index == u64::MAX { ptr::null() } else { p.wrapping_add(index as usize) }
}

fn parse<T: Copy + Default + Eq>(s: *const T, end: *mut *mut T, base: i32, kind: u32) -> u64 {
    let r = crt::parse(kind, base as u32, unsafe { terminated(s, usize::MAX) });
    if r.error != 0 {
        state(2, 0, r.error as u64);
    }
    put(end as u64, s.wrapping_add(r.extra as usize).cast_mut());
    r.value
}

fn state(op: u32, key: u64, value: u64) -> crt::Reply {
    kernel(|_| crt::state(pid(), op, key, value, &mut []))
}

fn invoke(op: u32, table: u64, entries: &[u64]) -> i32 {
    kernel(|teb| {
        let r = crt::callbacks(pid(), op, table, entries, &mut |entry| unsafe {
            call_win64_callback(entry, 0, 0, 0, 0, teb) as i32
        });
        if r.error == 0 { r.value as i32 } else { -1 }
    })
}

fn initialize(start: *const u64, end: *const u64, op: u32) -> i32 {
    if start.is_null() || end <= start {
        return 0;
    }
    let len = (end as usize - start as usize) / 8;
    // SAFETY: The initializer array is aligned and lives through this call.
    invoke(op, 0, unsafe { slice::from_raw_parts(start, len) })
}

fn order(key: u64, base: u64, n: usize, width: usize, cmp: u64) -> u64 {
    let Some(bytes) = n.checked_mul(width) else { return 0 };
    if base == 0 || bytes == 0 || cmp == 0 {
        return 0;
    }
    kernel(|teb| {
        let data = unsafe { output(base as *mut u8, bytes) };
        let addr = data.as_mut_ptr() as u64;
        let offset = crt::order(u32::from(key != 0), data, width, &mut |a, b| {
            let left = if a == usize::MAX { key } else { addr + a as u64 };
            unsafe { call_win64_callback(cmp, left, addr + b as u64, 0, 0, teb) as i32 }
        });
        if offset == usize::MAX { 0 } else { base + offset as u64 }
    })
}

fn open(path: &str, mode: &[u8], flags: u32) -> u64 {
    let bytes = read_ext4_file_opt(path);
    crt::open(
        pid(),
        path.as_bytes(),
        mode,
        flags,
        u32::from(bytes.is_some()),
        bytes.as_deref().unwrap_or_default(),
    )
    .value
}

fn stream_io(id: u64, op: u32, arg: i64, origin: u32, src: &[u8], dst: &mut [u8]) -> u64 {
    kernel(|_| {
        let r = crt::io(pid(), id, op, arg, origin, src, dst);
        if r.extra == 1 {
            write_stdout_bytes(src);
        }
        r.value
    })
}

fn control(id: u64, op: u32, arg: i64) -> u64 { stream_io(id, op, arg, 0, &[], &mut []) }

fn flush(id: u64, close: bool) -> i32 {
    kernel(|_| if crt::flush(pid(), id, u32::from(close), &mut save) == 0 { 0 } else { -1 })
}

// The first 152 bytes form the Win64 lconv. Its pointers refer into the trailing pool.
#[repr(C, align(8))]
struct WinLconv([u8; 158]);

enum Args<'a> {
    Direct(&'a [u64]),
    List(*const u64),
}

impl Args<'_> {
    fn at(&self, index: usize) -> u64 {
        match self {
            Self::Direct(args) => args.get(index).copied().unwrap_or(0),
            Self::List(p) if !p.is_null() => get(p.wrapping_add(index) as u64).unwrap_or(0),
            Self::List(_) => 0,
        }
    }
}

fn print(mode: u32, fmt: u64, args: Args<'_>, file: Option<u64>, dst: u64, count: usize) -> i32 {
    if fmt == 0 {
        return -1;
    }
    kernel(|_| {
        let format = unsafe {
            if mode & 1 == 0 {
                terminated(fmt as *const u8, 4096)
            } else {
                terminated(fmt as *const u16, 4096)
            }
        };
        // Query the slot count before touching va_list, then resolve dynamic precision.
        let plan = 4 | (mode & 9);
        let size = crt::format(plan, format, &mut [], &mut []);
        if size.error != 0 {
            return -1;
        }
        let mut layout = vec![0; size.value as usize];
        let values: Vec<_> = (0..layout.len() / 4).map(|i| args.at(i)).collect();
        let mut slots: Vec<_> = values.iter().copied().map(Slot::scalar).collect();
        if crt::format(plan, format, &mut slots, &mut layout).error != 0 {
            return -1;
        }
        let mut strings: Vec<_> = layout
            .chunks_exact(4)
            .enumerate()
            .map(|(i, bytes)| {
                let code = u32::from_le_bytes(bytes.try_into().unwrap());
                let n = (code & 0x7fff_ffff).min(4096) as usize;
                let p = values[i];
                if n == 0 || p < 0x10000 {
                    return None;
                }
                let bytes = unsafe {
                    if code >> 31 == 0 {
                        terminated(p as *const u8, n)
                    } else {
                        terminated(p as *const u16, n)
                    }
                };
                Some(bytes.to_vec())
            })
            .collect();
        for (i, data) in strings.iter_mut().enumerate() {
            if let Some(bytes) = data {
                slots[i] = Slot::buffer(values[i], bytes);
            }
        }
        let size = crt::format(mode, format, &mut slots, &mut []);
        if size.error != 0 {
            return -1;
        }
        let units = size.value as usize + 1;
        let cap = if file.is_some() {
            units
        } else if dst == 0 {
            0
        } else {
            count.min(units)
        };
        let mut buf = vec![0; cap * if mode & 2 != 0 { 2 } else { 1 }];
        if cap == 0 {
            return size.value as i32;
        }
        let r = crt::format(mode, format, &mut slots, &mut buf);
        if r.error != 0 || r.value != size.value {
            return -1;
        }
        if let Some(id) = file {
            stream_io(id, 1, 0, 0, &buf[..r.value as usize], &mut []) as i32
        } else {
            copy(dst, &buf);
            r.value as i32
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_win64_abort_handler(caller_rip: u64, caller_rsp: u64) -> ! {
    unsafe {
        with_kernel_gs(|_| {
            crate::win64_runtime::log_abort_backtrace(caller_rip, caller_rsp);
        });
        exit_win64_thread(state(13, 0, 0).value as u32)
    }
}

win64_fn! {
    fn crt_malloc(size: usize) -> *mut c_void { unsafe { with_kernel_gs(|_| malloc(size.max(1))) } }

    fn crt_calloc(nmemb: usize, size: usize) -> *mut c_void {
        unsafe { with_kernel_gs(|_| calloc(nmemb.max(1), size.max(1))) }
    }

    fn crt_realloc(p: *mut c_void, size: usize) -> *mut c_void {
        unsafe { with_kernel_gs(|_| realloc(p, size.max(1))) }
    }

    fn crt_free(p: *mut c_void) {
        if !p.is_null() {
            unsafe { with_kernel_gs(|_| free(p)) };
        }
    }

    fn crt_aligned_malloc(size: usize, align: usize) -> *mut c_void {
        let Some(a) = align.max(16).checked_next_power_of_two() else { return ptr::null_mut() };
        let Some(total) = size.max(1).checked_add(a + 8) else { return ptr::null_mut() };
        unsafe {
            with_kernel_gs(|_| {
                let raw = malloc(total) as usize;
                if raw == 0 {
                    return ptr::null_mut();
                }
                let aligned = (raw + 8 + a - 1) & !(a - 1);
                ((aligned - 8) as *mut usize).write(raw);
                aligned as *mut c_void
            })
        }
    }

    fn crt_aligned_free(p: *mut c_void) {
        if !p.is_null() {
            unsafe {
                with_kernel_gs(|_| {
                    let raw = ((p as usize) - 8) as *const usize;
                    free(raw.read() as *mut c_void);
                });
            }
        }
    }

    fn crt_memcpy(dst: *mut u8, src: *const u8, n: usize) -> *mut u8 {
        if !dst.is_null() && !src.is_null() && n != 0 {
            unsafe {
                crt::copy(output(dst, n), input(src, n));
            }
        }
        dst
    }

    fn crt_memmove(dst: *mut u8, src: *const u8, n: usize) -> *mut u8 {
        if dst.is_null() || src.is_null() || n == 0 {
            return dst;
        }
        if (dst as usize).abs_diff(src as usize) >= n {
            return crt_memcpy(dst, src, n);
        }
        // Overlapping spans cannot be lent as distinct Rust slices.
        unsafe { ptr::copy(src, dst, n) };
        dst
    }

    fn crt_memset(dst: *mut u8, val: i32, n: usize) -> *mut u8 {
        crt::fill(unsafe { output(dst, n) }, val as u8);
        dst
    }

    fn crt_memcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
        unsafe { crt::string(3, n, 0, input(a, n), input(b, n), &mut []).value as i32 }
    }

    fn crt_memchr(s: *const u8, c: i32, n: usize) -> *const u8 {
        let i = crt::string(6, n, c as u32, unsafe { input(s, n) }, &[], &mut []).value;
        if i == u64::MAX { ptr::null() } else { s.wrapping_add(i as usize) }
    }

    fn crt_strlen(s: *const u8) -> usize { crt_strnlen(s, usize::MAX) }
    fn crt_strnlen(s: *const u8, max: usize) -> usize {
        crt::string(0, max, 0, unsafe { terminated(s, max) }, &[], &mut []).value as usize
    }
    fn crt_strcmp(a: *const u8, b: *const u8) -> i32 { compare(a, b, usize::MAX, 1) }
    fn crt_strncmp(a: *const u8, b: *const u8, max: usize) -> i32 { compare(a, b, max, 1) }

    fn crt_strcpy(dst: *mut u8, src: *const u8) -> *mut u8 {
        unsafe {
            let s = terminated(src, usize::MAX);
            crt::string(10, s.len(), 0, s, &[], output(dst, s.len()));
        }
        dst
    }
    fn crt_strncpy(dst: *mut u8, src: *const u8, n: usize) -> *mut u8 {
        if !src.is_null() {
            unsafe {
                crt::string(11, n, 0, terminated(src, n), &[], output(dst, n));
            }
        }
        dst
    }
    fn crt_strncat(dst: *mut u8, src: *const u8, n: usize) -> *mut u8 {
        if !dst.is_null() && !src.is_null() {
            let len = crt_strlen(dst) + crt_strnlen(src, n) + 1;
            unsafe {
                crt::string(12, n, 0, terminated(src, n), &[], output(dst, len));
            }
        }
        dst
    }
    fn crt_strchr(s: *const u8, c: i32) -> *const u8 { find(s, 4, c as u32) }
    fn crt_strrchr(s: *const u8, c: i32) -> *const u8 { find(s, 5, c as u32) }
    fn crt_strstr(hay: *const u8, needle: *const u8) -> *const u8 {
        if hay.is_null() || needle.is_null() {
            return ptr::null();
        }
        let i = unsafe {
            crt::string(7, usize::MAX, 0, terminated(hay, usize::MAX), terminated(needle, usize::MAX), &mut [])
                .value
        };
        if i == u64::MAX { ptr::null() } else { hay.wrapping_add(i as usize) }
    }
    fn crt_strdup(s: *const u8) -> *mut u8 {
        if s.is_null() {
            return ptr::null_mut();
        }
        let len = crt_strlen(s) + 1;
        crt_memcpy(crt_malloc(len).cast(), s, len)
    }
    fn crt_strxfrm(dst: *mut u8, src: *const u8, n: usize) -> usize {
        unsafe {
            let s = terminated(src, usize::MAX);
            crt::string(13, n, 0, s, &[], output(dst, n.min(s.len()))).value as usize
        }
    }
    fn crt_strerror(_err: i32) -> *const u8 {
        static MESSAGE: spin::Once<[u8; 14]> = spin::Once::new();
        kernel(|_| {
            MESSAGE
                .call_once(|| {
                    let mut bytes = [0; 14];
                    crt::locale(19, 0, 0, &[], &mut bytes);
                    bytes
                })
                .as_ptr()
        })
    }
    fn crt_wcslen(s: *const u16) -> usize { crt_wcsnlen(s, usize::MAX) }
    fn crt_wcsnlen(s: *const u16, max: usize) -> usize {
        crt::string(256, max, 0, unsafe { terminated(s, max) }, &[], &mut []).value as usize
    }
    fn crt_wcscmp(a: *const u16, b: *const u16) -> i32 { compare(a, b, usize::MAX, 257) }
    fn crt_wcsicmp(a: *const u16, b: *const u16) -> i32 { compare(a, b, usize::MAX, 258) }
    fn crt_wcsxfrm(dst: *mut u16, src: *const u16, n: usize) -> usize {
        unsafe {
            let s = terminated(src, usize::MAX);
            crt::string(269, n, 0, s, &[], output(dst.cast(), 2 * n.min(s.len() / 2))).value as usize
        }
    }
    fn crt_tolower(c: i32) -> i32 { crt::class(9, c as u32, &[]) as i32 }
    fn crt_towlower(c: u16) -> u16 { crt::class(9, c as u32, &[]) as u16 }
    fn crt_towupper(c: u16) -> u16 { crt::class(10, c as u32, &[]) as u16 }
    fn crt_isalnum(c: i32) -> i32 { crt::class(1, c as u32, &[]) as i32 }
    fn crt_isalpha(c: i32) -> i32 { crt::class(2, c as u32, &[]) as i32 }
    fn crt_isdigit(c: i32) -> i32 { crt::class(3, c as u32, &[]) as i32 }
    fn crt_isprint(c: i32) -> i32 { crt::class(8, c as u32, &[]) as i32 }
    fn crt_isspace(c: i32) -> i32 { crt::class(4, c as u32, &[]) as i32 }
    fn crt_isxdigit(c: i32) -> i32 { crt::class(5, c as u32, &[]) as i32 }
    fn crt_wctype(prop: *const u8) -> u16 {
        let s = unsafe { terminated(prop, 32) };
        crt::class(0, 0, s.strip_suffix(&[0]).unwrap_or(s)) as u16
    }
    fn crt_iswctype(c: u16, desc: u16) -> i32 {
        if desc > 8 {
            return 0;
        }
        crt::class(256 | desc as u32, c as u32, &[]) as i32
    }
    fn crt_mbrlen(s: *const u8, n: usize, _ps: u64) -> usize {
        crt::string(15, n, 0, unsafe { input(s, n.min(1)) }, &[], &mut []).value as usize
    }
    fn crt_mbrtowc(pwc: *mut u16, s: *const u8, n: usize, _ps: u64) -> usize {
        if s.is_null() {
            return 0;
        }
        unsafe { crt::string(16, n, 0, input(s, n.min(1)), &[], output(pwc.cast(), 2)).value as usize }
    }
    fn crt_mbsrtowcs(dst: *mut u16, src: *mut *const u8, len: usize, _ps: u64) -> usize {
        let Some(p) = get::<*const u8>(src as u64) else { return 0 };
        if p.is_null() || (!dst.is_null() && len == 0) {
            return 0;
        }
        let s = unsafe { terminated(p, if dst.is_null() { usize::MAX } else { len }) };
        let r = crt::string(17, len, 0, s, &[], unsafe { output(dst.cast(), 2 * len.min(s.len())) });
        if !dst.is_null() {
            put(src as u64, if r.extra != 0 { ptr::null() } else { p.wrapping_add(r.value as usize) });
        }
        r.value as usize
    }
    fn crt_wcrtomb(s: *mut u8, wc: u16, _ps: u64) -> usize {
        crt::string(18, 1, wc as u32, &[], &[], unsafe { output(s, 1) }).value as usize
    }
    fn crt_strtol(s: *const c_char, end: *mut *mut c_char, base: c_int) -> i32 { parse(s, end, base, 0) as i32 }
    fn crt_strtoll(s: *const c_char, end: *mut *mut c_char, base: c_int) -> i64 {
        parse(s, end, base, 0) as i64
    }
    fn crt_strtoul(s: *const c_char, end: *mut *mut c_char, base: c_int) -> u32 {
        parse(s, end, base, 1) as u32
    }
    fn crt_strtoull(s: *const c_char, end: *mut *mut c_char, base: c_int) -> u64 { parse(s, end, base, 1) }
    fn crt_strtod(s: *const c_char, end: *mut *mut c_char) -> f64 { f64::from_bits(parse(s, end, 0, 2)) }
    fn crt_strtof(s: *const c_char, end: *mut *mut c_char) -> f32 { f32::from_bits(parse(s, end, 0, 3) as u32) }
    fn crt_atoi(s: *const c_char) -> i32 { parse(s, ptr::null_mut(), 10, 6) as i32 }
    fn crt_wcstol(s: *const u16, end: *mut *mut u16, base: i32) -> i32 { parse(s, end, base, 4) as i32 }
    fn crt_wcstoul(s: *const u16, end: *mut *mut u16, base: i32) -> u32 { parse(s, end, base, 5) as u32 }
    fn crt_fmaxf(a: f32, b: f32) -> f32 { f32::from_bits(crt::math(0, a.to_bits(), b.to_bits())) }
    fn crt_fminf(a: f32, b: f32) -> f32 { f32::from_bits(crt::math(1, a.to_bits(), b.to_bits())) }
    fn crt_powf(a: f32, b: f32) -> f32 { f32::from_bits(crt::math(2, a.to_bits(), b.to_bits())) }
    fn crt_roundf(a: f32) -> f32 { f32::from_bits(crt::math(3, a.to_bits(), 0)) }
    fn crt_lroundf(a: f32) -> i32 { crt::math(4, a.to_bits(), 0) as i32 }
    fn crt_mb_cur_max() -> i32 { MSVCRT_MB_CUR_MAX.load(core::sync::atomic::Ordering::Relaxed) }
    fn crt_localeconv() -> *const WinLconv {
        static DATA: spin::Once<Box<WinLconv>> = spin::Once::new();
        kernel(|_| {
            DATA.call_once(|| {
                let mut storage = Box::new(WinLconv([0; 158]));
                let base = storage.0.as_ptr() as u64;
                crt::locale(20, 0, 0, &base.to_le_bytes(), &mut storage.0);
                storage
            })
            .as_ref() as *const WinLconv
        })
    }
    fn crt_setlocale(_category: i32, _locale: *const u8) -> *const u8 {
        static NAME: spin::Once<[u8; 2]> = spin::Once::new();
        kernel(|_| {
            NAME.call_once(|| {
                let mut bytes = [0; 2];
                crt::locale(18, 0, 0, &[], &mut bytes);
                bytes
            })
            .as_ptr()
        })
    }
    fn crt_errno() -> *mut i32 { state(0, 0, 0).value as *mut i32 }
    fn crt_initterm(start: *const u64, end: *const u64) { initialize(start, end, 0); }
    fn crt_initterm_e(start: *const u64, end: *const u64) -> i32 { initialize(start, end, 1) }
    fn crt_init_onexit_table(table: *mut u64) -> i32 {
        kernel(|_| crt::state(pid(), 6, table as u64, 0, unsafe { output(table.cast(), 24) }).error as i32)
    }
    fn crt_register_onexit(table: *mut u64, func: u64) -> i32 { state(7, table as u64, func).error as i32 }
    fn crt_execute_onexit_table(table: *mut u64) -> i32 { invoke(2, table as u64, &[]) }
    fn crt_atexit(func: u64) -> i32 { state(7, 0, func).error as i32 }
    fn crt_cexit() { invoke(2, 0, &[]); }

    fn crt_beginthreadex(
        _security: u64,
        stack_size: u32,
        start_addr: u64,
        arg: u64,
        init_flag: u32,
        out_tid: *mut u32,
    ) -> u64 {
        unsafe {
            with_kernel_gs(|_| spawn_win64_thread(start_addr, arg, out_tid, stack_size as usize, init_flag))
        }
    }

    fn crt_endthreadex(code: u32) -> ! { unsafe { exit_win64_thread(code) } }

    fn crt_abort() -> ! {
        unsafe {
            with_kernel_gs(|_| {
                let last_fn = state(11, 0, 0).value;
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-crt abort() last_initterm={last_fn:#x}"
                ));
            });
            exit_win64_thread(state(13, 0, 0).value as u32)
        }
    }

    fn crt_exit(code: i32) -> ! {
        crt_cexit();
        crt_immediate_exit(code)
    }

    fn crt_immediate_exit(code: i32) -> ! {
        unsafe { exit_win64_thread(state(12, 0, code as u64).value as u32) }
    }

    fn crt_assert(msg: *const u8, file: *const u8, line: u32) -> ! {
        unsafe {
            with_kernel_gs(|_| {
                let m = read_ansi_string_pub(msg, 256).unwrap_or_default();
                let f = read_ansi_string_pub(file, 256).unwrap_or_default();
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-crt assert failed: {m} ({f}:{line})"
                ));
            });
            exit_win64_thread(state(13, 0, 0).value as u32)
        }
    }

    fn crt_setjmp(_buf: *mut u8, _frame: u64) -> i32 { 0 }

    fn crt_longjmp(_buf: *const u8, val: i32) -> ! {
        unsafe {
            with_kernel_gs(|_| {
                crate::application_runtime::log_line(format_args!("AluminOS: win64-crt longjmp({val})"));
            });
            exit_win64_thread(state(14, 0, val as u64).value as u32)
        }
    }

    fn crt_qsort(base: *mut u8, nmemb: usize, size: usize, cmp: u64) {
        if nmemb > 1 {
            order(0, base as u64, nmemb, size, cmp);
        }
    }
    fn crt_rand_s(out: *mut u32) -> i32 {
        kernel(|_| {
            let mut bytes = [0; 4];
            let _ = crate::arch::entropy::fill(&mut bytes);
            crt::state(pid(), 5, 0, u32::from_le_bytes(bytes) as u64, unsafe { output(out.cast(), 4) }).error
                as i32
        })
    }
    fn crt_srand(seed: u32) { state(3, 0, seed as u64); }
    fn crt_rand() -> i32 { state(4, 0, 0).value as i32 }
    fn crt_getenv(name: *const u8) -> *const u8 {
        kernel(|_| {
            let Some(key) = (unsafe { read_ansi_string_pub(name, 256) }) else { return ptr::null() };
            let r = crt::text(pid(), 0, 0, key.as_bytes(), &[], &mut []);
            if r.value == 0 { get_env_var_cstr(&key) } else { r.value as *const u8 }
        })
    }
    fn crt_acrt_iob_func(idx: u32) -> u64 { control(idx as u64, 18, 0) }
    fn crt_stdio_vfprintf(
        _options: u64,
        stream: u64,
        fmt: *const u8,
        _locale: u64,
        va_list: *const u64,
    ) -> i32 {
        print(0, fmt as u64, Args::List(va_list), Some(stream), 0, 0)
    }
    fn crt_stdio_vfwprintf(
        _options: u64,
        stream: u64,
        fmt: *const u16,
        _locale: u64,
        va_list: *const u64,
    ) -> i32 {
        print(1, fmt as u64, Args::List(va_list), Some(stream), 0, 0)
    }
    fn crt_stdio_vsprintf(
        _options: u64,
        buf: *mut u8,
        buf_count: usize,
        fmt: *const u8,
        _locale: u64,
        va_list: *const u64,
    ) -> i32 {
        print(0, fmt as u64, Args::List(va_list), None, buf as u64, buf_count)
    }

    fn crt_fopen(path: *const u8, mode: *const u8) -> u64 {
        unsafe {
            with_kernel_gs(|_| {
                let (Some(p), Some(m)) = (read_ansi_string_pub(path, 512), read_ansi_string_pub(mode, 16))
                else {
                    return 0;
                };
                open(&p, m.as_bytes(), 0)
            })
        }
    }

    fn crt_wfopen(path: *const u16, mode: *const u16) -> u64 {
        unsafe {
            with_kernel_gs(|_| {
                let (Some(p), Some(m)) = (read_wide_string_pub(path, 512), read_wide_string_pub(mode, 16))
                else {
                    return 0;
                };
                open(&p, m.as_bytes(), 0)
            })
        }
    }

    fn crt_wfopen_s(out: *mut u64, path: *const u16, mode: *const u16) -> i32 {
        let f = crt_wfopen(path, mode);
        if !out.is_null() {
            unsafe { out.write(f) };
        }
        if f == 0 { state(1, 0, 0).value.max(2) as i32 } else { 0 }
    }

    fn crt_fdopen(handle_id: i32, _mode: *const u8) -> u64 { control(handle_id as u64, 20, 0) }
    fn crt_fclose(stream: u64) -> i32 { flush(stream, true) }
    fn crt_fflush(stream: u64) -> i32 { flush(stream, false) }
    fn crt_fread(dst: *mut u8, size: usize, nmemb: usize, stream: u64) -> usize {
        let Some(n) = size.checked_mul(nmemb) else { return 0 };
        if n == 0 || dst.is_null() {
            return 0;
        }
        stream_io(stream, 16, size as i64, 0, &[], unsafe { output(dst, n) }) as usize
    }
    fn crt_fwrite(src: *const u8, size: usize, nmemb: usize, stream: u64) -> usize {
        let Some(n) = size.checked_mul(nmemb) else { return 0 };
        if n == 0 || src.is_null() {
            return 0;
        }
        stream_io(stream, 17, size as i64, 0, unsafe { input(src, n) }, &mut []) as usize
    }
    fn crt_fseeki64(stream: u64, offset: i64, origin: i32) -> i32 {
        stream_io(stream, 2, offset, origin as u32, &[], &mut []) as i32
    }
    fn crt_fseek(stream: u64, offset: i32, origin: i32) -> i32 { crt_fseeki64(stream, offset as i64, origin) }
    fn crt_ftelli64(stream: u64) -> i64 { control(stream, 3, 0) as i64 }
    fn crt_ftell(stream: u64) -> i32 { crt_ftelli64(stream) as i32 }
    fn crt_rewind(stream: u64) { crt_fseeki64(stream, 0, 0); }
    fn crt_fgets(buf: *mut u8, n: i32, stream: u64) -> *mut u8 {
        if n <= 1 || buf.is_null() {
            return ptr::null_mut();
        }
        let r = stream_io(stream, 6, 0, 0, &[], unsafe { output(buf, n as usize) });
        if r == 0 { ptr::null_mut() } else { buf }
    }
    fn crt_fputc(c: i32, stream: u64) -> i32 { stream_io(stream, 11, c as i64, 0, &[c as u8], &mut []) as i32 }
    fn crt_fputs(s: *const u8, stream: u64) -> i32 {
        if s.is_null() {
            return -1;
        }
        stream_io(stream, 13, 0, 0, unsafe { input(s, crt_strlen(s)) }, &mut []) as i32
    }
    fn crt_fputwc(c: u16, stream: u64) -> u16 { stream_io(stream, 12, c as i64, 0, &[c as u8], &mut []) as u16 }
    fn crt_getc(stream: u64) -> i32 { control(stream, 8, 0) as i32 }
    fn crt_getwc(stream: u64) -> u16 { control(stream, 10, 0) as u16 }
    fn crt_ungetc(c: i32, stream: u64) -> i32 { control(stream, 5, c as i64) as i32 }
    fn crt_ungetwc(c: u16, stream: u64) -> u16 { control(stream, 9, c as i64) as u16 }
    fn crt_fileno(stream: u64) -> i32 { control(stream, 19, 0) as i32 }
    fn crt_get_osfhandle(handle_id: i32) -> i64 { control(handle_id as u64, 21, 0) as i64 }
    fn crt_open(path: *const u8, oflag: i32, _pmode: i32) -> i32 {
        kernel(|_| {
            let Some(p) = (unsafe { read_ansi_string_pub(path, 512) }) else { return -1 };
            let id = open(&p, &[], oflag as u32);
            if id == 0 { -1 } else { id as i32 }
        })
    }
    fn crt_close(handle_id: i32) -> i32 { crt_fclose(handle_id as u64) }
    fn crt_read(handle_id: i32, buf: *mut u8, count: u32) -> i32 {
        if buf.is_null() {
            return -1;
        }
        stream_io(handle_id as u64, 0, 0, 0, &[], unsafe { output(buf, count as usize) }) as i32
    }
    fn crt_write(handle_id: i32, buf: *const u8, count: u32) -> i32 {
        if buf.is_null() {
            return -1;
        }
        stream_io(handle_id as u64, 14, 0, 0, unsafe { input(buf, count as usize) }, &mut []) as i32
    }
    fn crt_lseeki64(handle_id: i32, offset: i64, origin: i32) -> i64 {
        stream_io(handle_id as u64, 15, offset, origin as u32, &[], &mut []) as i64
    }
    fn crt_fstat64(handle_id: i32, stat_buf: *mut u8) -> i32 {
        stream_io(handle_id as u64, 7, 0, 0, &[], unsafe { output(stat_buf, 56) }) as i32
    }
    fn crt_strftime(buf: *mut u8, max: usize, _fmt: *const u8, _tm: u64) -> usize {
        crt::string(19, max, 0, &[], &[], unsafe { output(buf, max.min(1)) }).value as usize
    }
    fn crt_wcsftime(buf: *mut u16, max: usize, _fmt: *const u16, _tm: u64) -> usize {
        crt::string(275, max, 0, &[], &[], unsafe { output(buf.cast(), max.min(1) * 2) }).value as usize
    }
    fn crt_zero_2(_a: u64, _b: u64) -> i32 { control(_a, 22, 0) as i32 }
    fn crt_zero_4(_a: u64, _b: u64, _c: u64, _d: u64) -> i32 { control(_a, 22, 0) as i32 }
    fn crt_zero() -> u32 { 0 }
    fn crt_continue_search() -> u32 { 1 }
    fn crt_exception_copy(src: u64, out: u64) {
        if let Some([message, _]) = get::<[u64; 2]>(src) { put(out, [message, 0]); }
    }
    fn crt_current_exception() -> u64 { state(17, 0, 0).value }
    fn crt_exception_context() -> u64 { state(18, 0, 0).value }
    fn crt_commode() -> u64 { state(16, 0, 0).value }
    fn crt_winmain_args() -> u64 {
        let cmd = crate::win64_runtime::win32_get_command_line_w() as u64;
        kernel(|_| {
            let args: Vec<_> = crate::win64_extended::wide(cmd).unwrap_or_default().encode_utf16().collect();
            cmd + 2 * aluminos_win64::derpl_ffi::api_tables::wat_winmain_offset(&args) as u64
        })
    }
    fn crt_wcsrchr(s: u64, ch: u16) -> u64 { find(s as *const u16, 261, ch as u32) as u64 }
    fn crt_wtol(s: *const u16) -> i32 { crt_wcstol(s, ptr::null_mut(), 10) }
    fn crt_iswdigit(c: u16) -> i32 { crt_isdigit(i32::from(c)) }
    fn crt_vswprintf(opts: u64, buf: u64, count: usize, fmt: u64, _locale: u64, args: u64) -> i32 {
        let mode = if opts & 4 != 0 { 11 } else { 3 };
        print(mode, fmt, Args::List(args as *const u64), None, buf, count)
    }
    fn crt_noop_1(_a: u64) {}

    fn msvcrt_lc_codepage_func() -> u32 { crt::locale(15, 0, 0, &[], &mut []).value as u32 }
    fn msvcrt_iob_func() -> u64 { crt_acrt_iob_func(0) }
    fn msvcrt_dllonexit(func: u64, begin: u64, _end: u64) -> u64 { state(8, begin, func).value }
    fn msvcrt_onexit(func: u64) -> u64 { state(8, 0, func).value }
    fn msvcrt_amsg_exit(code: i32) { crt_exit(code) }
    fn msvcrt_getcwd(buf: u64, maxlen: i32) -> u64 {
        kernel(|_| {
            let cwd = rt::current_dir();
            let n = maxlen.max(0) as usize;
            let need = crt::string(20, n, 0, cwd.as_bytes(), &[], &mut []).value as usize;
            let (dst, cap) = if buf == 0 { (unsafe { malloc(need) } as u64, need) } else { (buf, n) };
            if dst == 0 {
                return 0;
            }
            let bytes = unsafe { output(dst as *mut u8, cap.min(cwd.len() + 1)) };
            let r = crt::string(20, cap, 0, cwd.as_bytes(), &[], bytes);
            if cap == 0 || r.error != 0 {
                state(2, 0, 34);
                return 0;
            }
            dst
        })
    }
    fn msvcrt_stricmp(a: u64, b: u64) -> i32 { compare(a as *const u8, b as *const u8, usize::MAX, 2) }
    fn msvcrt_ultoa(val: u32, buf: u64, radix: i32) -> u64 {
        let mut bytes = [0; 33];
        let r = crt::string(14, radix as usize, val, &[], &[], &mut bytes);
        if r.error == 0 {
            copy(buf, &bytes[..=r.value as usize]);
        }
        buf
    }
    fn msvcrt_strcspn(s: u64, reject: u64) -> usize {
        if s == 0 || reject == 0 {
            return 0;
        }
        unsafe {
            crt::string(
                8,
                usize::MAX,
                0,
                terminated(s as *const u8, usize::MAX),
                terminated(reject as *const u8, 4096),
                &mut [],
            )
            .value as usize
        }
    }
    fn msvcrt_wcschr(s: u64, ch: u16) -> u64 { find(s as *const u16, 260, ch as u32) as u64 }
    fn msvcrt_feof(stream: u64) -> i32 { control(stream, 4, 0) as i32 }
    fn msvcrt_vsnwprintf(buf: u64, count: usize, fmt: u64, va: u64) -> i32 {
        if buf == 0 || count == 0 || fmt == 0 {
            return 0;
        }
        if va == 0 {
            return kernel(|_| {
                let s = unsafe { terminated(fmt as *const u16, count) };
                let mut bytes = vec![0; count.saturating_mul(2).min(s.len() + 2)];
                let r = crt::format(7, s, &mut [], &mut bytes);
                if r.error != 0 {
                    return -1;
                }
                copy(buf, &bytes[..(r.value as usize + 1) * 2]);
                r.value as i32
            });
        }
        print(3, fmt, Args::List(va as *const u64), None, buf, count)
    }
    fn msvcrt_fprintf(stream: u64, fmt: u64, a1: u64, a2: u64, a3: u64, a4: u64) -> i32 {
        print(0, fmt, Args::Direct(&[a1, a2, a3, a4]), Some(stream), 0, 0)
    }
    fn msvcrt_vfprintf(stream: u64, fmt: u64, va: u64) -> i32 {
        crt_stdio_vfprintf(0, stream, fmt as *const u8, 0, va as *const u64)
    }
    fn msvcrt_fwprintf(stream: u64, fmt: u64, a1: u64, a2: u64, a3: u64, a4: u64) -> i32 {
        print(1, fmt, Args::Direct(&[a1, a2, a3, a4]), Some(stream), 0, 0)
    }
    fn msvcrt_bsearch(key: u64, base: u64, num: usize, size: usize, cmp: u64) -> u64 {
        if key == 0 {
            return 0;
        }
        order(key, base, num, size, cmp)
    }
    fn msvcrt_printf(fmt: u64, a1: u64, a2: u64, a3: u64, a4: u64) -> i32 {
        msvcrt_fprintf(crt_acrt_iob_func(1), fmt, a1, a2, a3, a4)
    }
    fn msvcrt_wprintf(fmt: u64, a1: u64, a2: u64, a3: u64, a4: u64) -> i32 {
        msvcrt_fwprintf(crt_acrt_iob_func(1), fmt, a1, a2, a3, a4)
    }
    fn msvcrt_sprintf(buf: *mut u8, fmt: *const u8, a1: u64, a2: u64, a3: u64, a4: u64) -> i32 {
        print(0, fmt as u64, Args::Direct(&[a1, a2, a3, a4]), None, buf as u64, 65536)
    }

    fn msvcrt_vsprintf(buf: *mut u8, fmt: *const u8, va_list: *const u64) -> i32 {
        crt_stdio_vsprintf(0, buf, 65536, fmt, 0, va_list)
    }
    fn msvcrt_vsprintf_s(buf: *mut u8, count: usize, fmt: *const u8, va_list: *const u64) -> i32 {
        crt_stdio_vsprintf(0, buf, count, fmt, 0, va_list)
    }
    fn msvcrt_vsnprintf(buf: *mut u8, count: usize, fmt: *const u8, va_list: *const u64) -> i32 {
        crt_stdio_vsprintf(0, buf, count, fmt, 0, va_list)
    }
    fn msvcrt_vsnprintf_s(
        buf: *mut u8,
        size_of_buf: usize,
        _max_count: usize,
        fmt: *const u8,
        va_list: *const u64,
    ) -> i32 {
        crt_stdio_vsprintf(0, buf, size_of_buf, fmt, 0, va_list)
    }
    fn msvcrt_signal(_sig: i32, _handler: u64) -> u64 { 0 }

    fn msvcrt_putenv(entry: u64) -> i32 {
        kernel(|_| {
            let s = unsafe { terminated(entry as *const u8, 4096) };
            let Some(s) = s.strip_suffix(&[0]) else { return -1 };
            let Some(i) = s.iter().position(|&b| b == b'=') else { return -1 };
            if i == 0 {
                return -1;
            }
            let value = &s[i + 1..];
            let op = if value.is_empty() { 2 } else { 1 };
            if crt::text(pid(), op, 0, &s[..i], value, &mut []).error == 0 { 0 } else { -1 }
        })
    }
    fn msvcrt_c_specific_handler(_rec: u64, _frame: u64, _ctx: u64, _disp: u64) -> u32 { 1 }
    fn msvcrt_sscanf(src: u64, fmt: u64, a: u64, b: u64, c: u64, d: u64) -> i32 {
        if src == 0 {
            return -1;
        }
        kernel(|_| scan(unsafe { terminated(src as *const u8, usize::MAX) }, fmt, Args::Direct(&[a, b, c, d])))
    }
    fn msvcrt_scanf(fmt: u64, a: u64, b: u64, c: u64, d: u64) -> i32 {
        kernel(|_| {
            let mut line = Vec::new();
            if let Some(handle) = crate::win64_multiprocess::with_child(rt::pid(), |p| p.std_handles[0]) {
                let mut byte = 0u8;
                while rt::read_file_raw(handle, &raw mut byte as u64, 1, None) == Ok(1) {
                    line.push(byte);
                    if byte == b'\n' {
                        break;
                    }
                }
            } else {
                let stdin = crt_acrt_iob_func(0);
                loop {
                    let c = crt_getc(stdin);
                    if c < 0 {
                        break;
                    }
                    line.push(c as u8);
                    if c == 10 {
                        break;
                    }
                }
            }
            scan(&line, fmt, Args::Direct(&[a, b, c, d]))
        })
    }
    fn crt_stdio_vsscanf(_options: u64, src: u64, count: usize, fmt: u64, _locale: u64, va: u64) -> i32 {
        if src == 0 {
            return -1;
        }
        kernel(|_| scan(unsafe { terminated(src as *const u8, count) }, fmt, Args::List(va as *const u64)))
    }
    fn msvcrt_vsscanf(src: u64, fmt: u64, va: u64) -> i32 { crt_stdio_vsscanf(0, src, usize::MAX, fmt, 0, va) }
}

// A scan writes a contiguous prefix of each assigned slot. Two distinct initial
// fills identify the exact extent, including zeros and uncounted %n assignments.
// This keeps aliased guest outputs separate until the final ordered copy.
fn scan(src: &[u8], fmt: u64, args: Args<'_>) -> i32 {
    if fmt == 0 {
        return -1;
    }
    let format = unsafe { terminated(fmt as *const u8, 4096) };
    let n = match args {
        Args::Direct(values) => values.len(),
        Args::List(_) => format.iter().filter(|&&c| c == b'%').count(),
    };
    let mut left = vec![vec![0; 8]; n];
    let mut right = vec![vec![255; 8]; n];
    let run = |buffers: &mut [Vec<u8>]| {
        let mut slots: Vec<_> = buffers.iter_mut().map(|b| Slot::buffer(0, b)).collect();
        crt::scan(src, format, &mut slots)
    };
    loop {
        let r = run(&mut left);
        run(&mut right);
        let assigned = left.iter().zip(&right).take_while(|(a, b)| a[0] == b[0]).count();
        if r.error == 34 && assigned < n {
            let len = left[assigned].len();
            let next = (len * 2).min((src.len() + 1) * 2);
            if next > len {
                left[assigned].resize(next, 0);
                right[assigned].resize(next, 255);
                continue;
            }
        }
        for i in 0..assigned {
            let used = left[i].iter().zip(&right[i]).take_while(|(a, b)| a == b).count();
            if !copy(args.at(i), &left[i][..used]) {
                return -1;
            }
        }
        if r.error != 0 {
            state(2, 0, r.error as u64);
        }
        return r.value as i32;
    }
}

static MSVCRT_MB_CUR_MAX: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(1);

fn resolve_msvcrt_compat_symbol(name: &str) -> Option<u64> {
    let entry = match name {
        "atexit" => crt_atexit as *const (),
        "_cexit" => crt_cexit as *const (),
        "rand" => crt_rand as *const (),
        "srand" => crt_srand as *const (),
        "atoi" => crt_atoi as *const (),
        "strtod" => crt_strtod as *const (),
        "strtof" => crt_strtof as *const (),
        "wcstol" => crt_wcstol as *const (),
        "wcstoul" => crt_wcstoul as *const (),
        "wprintf" => msvcrt_wprintf as *const (),
        "scanf" => msvcrt_scanf as *const (),
        "sscanf" => msvcrt_sscanf as *const (),
        "vsscanf" => msvcrt_vsscanf as *const (),
        "__stdio_common_vsscanf" => crt_stdio_vsscanf as *const (),
        _ => return aluminos_win64::win64_crt_exports!(native_address, "ucrtbase", name),
    };
    Some(entry as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variadic_precision_and_short_buffers() {
        let fmt = b"%.*s:%04d\0";
        let args = [2, b"abc\0".as_ptr() as u64, 42];
        let mut b = [0xccu8; 8];
        assert_eq!(msvcrt_vsnprintf(b.as_mut_ptr(), 6, fmt.as_ptr(), args.as_ptr()), 7);
        assert_eq!(&b, b"ab:00\0\xcc\xcc");
        assert_eq!(msvcrt_vsnprintf(ptr::null_mut(), 0, fmt.as_ptr(), args.as_ptr()), 7);
        let wide: Vec<u16> = "%ls:%d\0".encode_utf16().collect();
        let name: Vec<u16> = "λ\0".encode_utf16().collect();
        let args = [name.as_ptr() as u64, 42];
        let mut w = [0xffffu16; 6];
        assert_eq!(
            msvcrt_vsnwprintf(w.as_mut_ptr() as u64, 6, wide.as_ptr() as u64, args.as_ptr() as u64),
            4
        );
        assert_eq!(w, [955, 58, 52, 50, 0, 65535]);
    }

    #[test]
    fn scan_respects_assignment_width_and_order() {
        let mut bytes = [0x55u8; 14];
        let mut n = 0u32;
        let mut v = 0u16;
        let args = [&raw mut v as u64, bytes.as_mut_ptr() as u64, &raw mut n as u64];
        assert_eq!(
            msvcrt_vsscanf(
                b"65535 abcdefghijkl!\0".as_ptr() as u64,
                b"%hu %12[a-z]%n\0".as_ptr() as u64,
                args.as_ptr() as u64
            ),
            2
        );
        assert_eq!((v, n), (65535, 18));
        assert_eq!(&bytes, b"abcdefghijkl\0\x55");
        assert_eq!(
            msvcrt_sscanf(
                b"2 0\0".as_ptr() as u64,
                b"%d%d\0".as_ptr() as u64,
                &raw mut n as u64,
                &raw mut n as u64,
                0,
                0
            ),
            2
        );
        assert_eq!(n, 0);
    }

    #[test]
    fn parse_consumed_units_and_ctype() {
        let s = c" -0x2ax".as_ptr();
        let mut end = ptr::null_mut();
        assert_eq!(crt_strtol(s, &raw mut end, 0), -42);
        assert_eq!(end, s.wrapping_add(6).cast_mut());
        assert_eq!(crt_strtod(c"1.25".as_ptr(), ptr::null_mut()), 1.25);
        assert_eq!(crt_iswctype(65, crt_wctype(b"upper\0".as_ptr())), 1);
        assert_eq!(crt_iswctype(321, 7), 0);
        assert_eq!(crt_lroundf(-2.5), -3);
        assert_eq!(crt_powf(2.0, 3.0), 8.0);
    }

    #[test]
    fn bounded_strings_and_multibyte_cursor() {
        let mut dst = [0xffu8; 6];
        crt_strncpy(dst.as_mut_ptr(), b"a\0".as_ptr(), 4);
        assert_eq!(&dst, b"a\0\0\0\xff\xff");
        crt_strncat(dst.as_mut_ptr(), b"bc".as_ptr(), 2);
        assert_eq!(crt_strchr(dst.as_ptr(), 0), dst.as_ptr().wrapping_add(3));
        assert_eq!(crt_strstr(dst.as_ptr(), b"bc\0".as_ptr()), dst.as_ptr().wrapping_add(1));
        let mut p = dst.as_ptr();
        let mut wide = [0xffffu16; 4];
        assert_eq!(crt_mbsrtowcs(wide.as_mut_ptr(), &raw mut p, 2, 0), 2);
        assert_eq!(p, dst.as_ptr().wrapping_add(2));
        assert_eq!(crt_mbsrtowcs(wide.as_mut_ptr().wrapping_add(2), &raw mut p, 2, 0), 1);
        assert_eq!(wide, [97, 98, 99, 0]);
        assert!(p.is_null());
    }
}
