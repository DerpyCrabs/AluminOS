//! Milestone M3+M4 Win64 UCRT (`api-ms-win-crt-*` / `ucrtbase.dll` / `msvcrt.dll`) bridge.
#![allow(unused_unsafe)]
use alloc::{collections::BTreeMap, string::String, vec, vec::Vec};
use aluminos_win64::{abi::UcrtApi, printf::format_win64_printf};
use core::{
    ffi::{c_char, c_int, c_void},
    ptr,
    sync::atomic::{AtomicI32, AtomicU64, Ordering},
};

use crate::{
    arch::win64::{call_win64_callback, exit_win64_thread, win64_fn, with_kernel_gs},
    win64_runtime::{
        get_env_var_cstr, read_ansi_string_pub, read_ext4_file_opt, read_wide_string_pub,
        spawn_win64_thread, write_ext4_file_opt, write_stdout_bytes,
    },
};

const FILE_STDIN: u64 = 0x100;
const FILE_STDOUT: u64 = 0x101;
const FILE_STDERR: u64 = 0x102;
const FILE_FIRST_USER: u64 = 0x200;

unsafe extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn calloc(nmemb: usize, size: usize) -> *mut c_void;
    fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
    fn fmaxf(a: f32, b: f32) -> f32;
    fn fminf(a: f32, b: f32) -> f32;
    fn powf(a: f32, b: f32) -> f32;
    fn roundf(a: f32) -> f32;
    fn lroundf(a: f32) -> i64;
    fn strtol(s: *const c_char, end: *mut *mut c_char, base: c_int) -> i64;
    fn strtoll(s: *const c_char, end: *mut *mut c_char, base: c_int) -> i64;
    fn strtoul(s: *const c_char, end: *mut *mut c_char, base: c_int) -> u64;
    fn strtoull(s: *const c_char, end: *mut *mut c_char, base: c_int) -> u64;
}

struct CrtFile {
    path: String,
    data: Vec<u8>,
    pos: usize,
    writable: bool,
    dirty: bool,
    eof: bool,
    unget: Option<u8>,
}

static CRT_FILES: spin::Mutex<BTreeMap<u64, CrtFile>> = spin::Mutex::new(BTreeMap::new());
static NEXT_CRT_FD: AtomicU64 = AtomicU64::new(FILE_FIRST_USER);
static CRT_ERRNO: AtomicI32 = AtomicI32::new(0);
static LAST_INITTERM_FN: AtomicU64 = AtomicU64::new(0);

#[repr(C)]
struct WinLconv {
    decimal_point: *const u8,
    thousands_sep: *const u8,
    grouping: *const u8,
    int_curr_symbol: *const u8,
    currency_symbol: *const u8,
    mon_decimal_point: *const u8,
    mon_thousands_sep: *const u8,
    mon_grouping: *const u8,
    positive_sign: *const u8,
    negative_sign: *const u8,
    int_frac_digits: i8,
    frac_digits: i8,
    p_cs_precedes: i8,
    p_sep_by_space: i8,
    n_cs_precedes: i8,
    n_sep_by_space: i8,
    p_sign_posn: i8,
    n_sign_posn: i8,
    _w_decimal_point: *const u16,
    _w_thousands_sep: *const u16,
    _w_int_curr_symbol: *const u16,
    _w_currency_symbol: *const u16,
    _w_mon_decimal_point: *const u16,
    _w_mon_thousands_sep: *const u16,
    _w_positive_sign: *const u16,
    _w_negative_sign: *const u16,
}

unsafe impl Sync for WinLconv {}

static DOT_A: [u8; 2] = [b'.', 0];
static EMPTY_A: [u8; 1] = [0];
static DOT_W: [u16; 2] = [b'.' as u16, 0];
static EMPTY_W: [u16; 1] = [0];
static C_LOCALE_NAME: [u8; 2] = [b'C', 0];
static GENERIC_ERR_STR: [u8; 14] = *b"Unknown error\0";

static C_LCONV: WinLconv = WinLconv {
    decimal_point: DOT_A.as_ptr(),
    thousands_sep: EMPTY_A.as_ptr(),
    grouping: EMPTY_A.as_ptr(),
    int_curr_symbol: EMPTY_A.as_ptr(),
    currency_symbol: EMPTY_A.as_ptr(),
    mon_decimal_point: EMPTY_A.as_ptr(),
    mon_thousands_sep: EMPTY_A.as_ptr(),
    mon_grouping: EMPTY_A.as_ptr(),
    positive_sign: EMPTY_A.as_ptr(),
    negative_sign: EMPTY_A.as_ptr(),
    int_frac_digits: i8::MAX,
    frac_digits: i8::MAX,
    p_cs_precedes: i8::MAX,
    p_sep_by_space: i8::MAX,
    n_cs_precedes: i8::MAX,
    n_sep_by_space: i8::MAX,
    p_sign_posn: i8::MAX,
    n_sign_posn: i8::MAX,
    _w_decimal_point: DOT_W.as_ptr(),
    _w_thousands_sep: EMPTY_W.as_ptr(),
    _w_int_curr_symbol: EMPTY_W.as_ptr(),
    _w_currency_symbol: EMPTY_W.as_ptr(),
    _w_mon_decimal_point: EMPTY_W.as_ptr(),
    _w_mon_thousands_sep: EMPTY_W.as_ptr(),
    _w_positive_sign: EMPTY_W.as_ptr(),
    _w_negative_sign: EMPTY_W.as_ptr(),
};

pub(crate) fn reset_crt_state() {
    let dirty: Vec<(String, Vec<u8>)> = {
        let mut files = CRT_FILES.lock();
        let out = files
            .values()
            .filter(|f| f.writable && f.dirty && !f.path.is_empty())
            .map(|f| (f.path.clone(), f.data.clone()))
            .collect();
        files.clear();
        out
    };
    for (path, data) in dirty {
        let _ = write_ext4_file_opt(&path, &data);
    }
    NEXT_CRT_FD.store(FILE_FIRST_USER, Ordering::Release);
    CRT_ERRNO.store(0, Ordering::Release);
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
            if stub != 0 {
                stub
            } else {
                crt_abort as *const () as u64
            }
        }
        UcrtApi::Exit => crt_exit as *const () as u64,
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

fn open_crt_file_common(path: &str, mode: &str) -> u64 {
    let write_mode = mode.contains('w') || mode.contains('a') || mode.contains('+');
    let data = if mode.contains('w') {
        Vec::new()
    } else if let Some(bytes) = read_ext4_file_opt(path) {
        bytes
    } else if write_mode {
        Vec::new()
    } else {
        CRT_ERRNO.store(2, Ordering::Relaxed);
        return 0;
    };
    let pos = if mode.contains('a') { data.len() } else { 0 };
    let id = NEXT_CRT_FD.fetch_add(1, Ordering::Relaxed);
    CRT_FILES.lock().insert(
        id,
        CrtFile {
            path: String::from(path),
            data,
            pos,
            writable: write_mode,
            dirty: mode.contains('w'),
            eof: false,
            unget: None,
        },
    );
    id
}

fn format_va_to_string(fmt: &str, va_list: *const u64) -> String {
    let mut slots = [0u64; 16];
    if !va_list.is_null() {
        for (i, slot) in slots.iter_mut().enumerate() {
            // SAFETY: Win64 va_list points to an array of 64-bit argument slots on the caller's stack.
            *slot = unsafe { *va_list.add(i) };
        }
    }
    format_win64_printf(
        fmt,
        &slots,
        &mut |addr, max| {
            if addr < 0x10000 {
                String::from("(null)")
            } else {
                unsafe { read_ansi_string_pub(addr as *const u8, max.min(4096)) }
                    .unwrap_or_default()
            }
        },
        &mut |addr, max| {
            if addr < 0x10000 {
                String::from("(null)")
            } else {
                unsafe { read_wide_string_pub(addr as *const u16, max.min(4096)) }
                    .unwrap_or_default()
            }
        },
    )
}

fn write_to_stream(stream: u64, bytes: &[u8]) -> usize {
    if stream == FILE_STDOUT || stream == FILE_STDERR {
        write_stdout_bytes(bytes);
        return bytes.len();
    }
    let mut files = CRT_FILES.lock();
    let Some(f) = files.get_mut(&stream) else {
        return 0;
    };
    if !f.writable {
        return 0;
    }
    let end = f.pos.saturating_add(bytes.len());
    if end > f.data.len() {
        f.data.resize(end, 0);
    }
    f.data[f.pos..end].copy_from_slice(bytes);
    f.pos = end;
    f.dirty = true;
    bytes.len()
}

fn read_from_stream(stream: u64, dst: &mut [u8]) -> usize {
    let mut files = CRT_FILES.lock();
    let Some(f) = files.get_mut(&stream) else {
        return 0;
    };
    let mut written = 0usize;
    if !dst.is_empty() {
        if let Some(b) = f.unget.take() {
            dst[0] = b;
            written = 1;
        }
    }
    if written < dst.len() && f.pos < f.data.len() {
        let avail = (f.data.len() - f.pos).min(dst.len() - written);
        dst[written..written + avail].copy_from_slice(&f.data[f.pos..f.pos + avail]);
        f.pos += avail;
        written += avail;
    }
    if written == 0 && f.pos >= f.data.len() {
        f.eof = true;
    }
    written
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_win64_abort_handler(caller_rip: u64, caller_rsp: u64) -> ! {
    unsafe {
        with_kernel_gs(|_| {
            crate::win64_runtime::log_abort_backtrace(caller_rip, caller_rsp);
        });
        exit_win64_thread(3)
    }
}

win64_fn! {
fn crt_malloc(size: usize) -> *mut c_void {
    unsafe { with_kernel_gs(|_| malloc(size.max(1))) }
}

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
    let a = align.max(16).next_power_of_two();
    let total = size.max(1).saturating_add(a).saturating_add(8);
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
    if !dst.is_null() && !src.is_null() && n > 0 {
        unsafe { ptr::copy_nonoverlapping(src, dst, n) };
    }
    dst
}

fn crt_memmove(dst: *mut u8, src: *const u8, n: usize) -> *mut u8 {
    if !dst.is_null() && !src.is_null() && n > 0 {
        unsafe { ptr::copy(src, dst, n) };
    }
    dst
}

fn crt_memset(dst: *mut u8, val: i32, n: usize) -> *mut u8 {
    if !dst.is_null() && n > 0 {
        unsafe { ptr::write_bytes(dst, val as u8, n) };
    }
    dst
}

fn crt_memcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
    if a.is_null() || b.is_null() {
        return 0;
    }
    unsafe {
        for i in 0..n {
            let x = *a.add(i);
            let y = *b.add(i);
            if x != y {
                return i32::from(x) - i32::from(y);
            }
        }
    }
    0
}

fn crt_memchr(s: *const u8, c: i32, n: usize) -> *const u8 {
    if s.is_null() {
        return ptr::null();
    }
    let needle = c as u8;
    unsafe {
        for i in 0..n {
            if *s.add(i) == needle {
                return s.add(i);
            }
        }
    }
    ptr::null()
}

fn crt_strlen(s: *const u8) -> usize {
    if s.is_null() {
        return 0;
    }
    let mut n = 0usize;
    unsafe {
        while *s.add(n) != 0 {
            n += 1;
        }
    }
    n
}

fn crt_strnlen(s: *const u8, max: usize) -> usize {
    if s.is_null() {
        return 0;
    }
    let mut n = 0usize;
    unsafe {
        while n < max && *s.add(n) != 0 {
            n += 1;
        }
    }
    n
}

fn crt_strcmp(a: *const u8, b: *const u8) -> i32 {
    if a.is_null() || b.is_null() {
        return 0;
    }
    let mut i = 0usize;
    unsafe {
        loop {
            let x = *a.add(i);
            let y = *b.add(i);
            if x != y || x == 0 {
                return i32::from(x) - i32::from(y);
            }
            i += 1;
        }
    }
}

fn crt_strncmp(a: *const u8, b: *const u8, max: usize) -> i32 {
    if a.is_null() || b.is_null() {
        return 0;
    }
    unsafe {
        for i in 0..max {
            let x = *a.add(i);
            let y = *b.add(i);
            if x != y || x == 0 {
                return i32::from(x) - i32::from(y);
            }
        }
    }
    0
}

fn crt_strcpy(dst: *mut u8, src: *const u8) -> *mut u8 {
    if dst.is_null() || src.is_null() {
        return dst;
    }
    let mut i = 0usize;
    unsafe {
        loop {
            let b = *src.add(i);
            dst.add(i).write(b);
            if b == 0 {
                break;
            }
            i += 1;
        }
    }
    dst
}

fn crt_strncpy(dst: *mut u8, src: *const u8, n: usize) -> *mut u8 {
    if dst.is_null() || src.is_null() {
        return dst;
    }
    let mut i = 0usize;
    unsafe {
        while i < n {
            let b = *src.add(i);
            dst.add(i).write(b);
            i += 1;
            if b == 0 {
                while i < n {
                    dst.add(i).write(0);
                    i += 1;
                }
                break;
            }
        }
    }
    dst
}

fn crt_strncat(dst: *mut u8, src: *const u8, n: usize) -> *mut u8 {
    if dst.is_null() || src.is_null() {
        return dst;
    }
    let start = crt_strlen(dst);
    let mut i = 0usize;
    unsafe {
        while i < n {
            let b = *src.add(i);
            if b == 0 {
                break;
            }
            dst.add(start + i).write(b);
            i += 1;
        }
        dst.add(start + i).write(0);
    }
    dst
}

fn crt_strchr(s: *const u8, c: i32) -> *const u8 {
    if s.is_null() {
        return ptr::null();
    }
    let needle = c as u8;
    let mut i = 0usize;
    unsafe {
        loop {
            let b = *s.add(i);
            if b == needle {
                return s.add(i);
            }
            if b == 0 {
                return ptr::null();
            }
            i += 1;
        }
    }
}

fn crt_strrchr(s: *const u8, c: i32) -> *const u8 {
    if s.is_null() {
        return ptr::null();
    }
    let needle = c as u8;
    let mut last = ptr::null();
    let mut i = 0usize;
    unsafe {
        loop {
            let b = *s.add(i);
            if b == needle {
                last = s.add(i);
            }
            if b == 0 {
                return last;
            }
            i += 1;
        }
    }
}

fn crt_strstr(hay: *const u8, needle: *const u8) -> *const u8 {
    if hay.is_null() || needle.is_null() {
        return ptr::null();
    }
    let nlen = crt_strlen(needle);
    if nlen == 0 {
        return hay;
    }
    let hlen = crt_strlen(hay);
    if nlen > hlen {
        return ptr::null();
    }
    unsafe {
        for i in 0..=(hlen - nlen) {
            if crt_memcmp(hay.add(i), needle, nlen) == 0 {
                return hay.add(i);
            }
        }
    }
    ptr::null()
}

fn crt_strdup(s: *const u8) -> *mut u8 {
    if s.is_null() {
        return ptr::null_mut();
    }
    let len = crt_strlen(s) + 1;
    let p = crt_malloc(len) as *mut u8;
    if !p.is_null() {
        unsafe { ptr::copy_nonoverlapping(s, p, len) };
    }
    p
}

fn crt_strxfrm(dst: *mut u8, src: *const u8, n: usize) -> usize {
    let len = crt_strlen(src);
    if !dst.is_null() && n > 0 {
        let copy = len.min(n - 1);
        unsafe {
            ptr::copy_nonoverlapping(src, dst, copy);
            dst.add(copy).write(0);
        }
    }
    len
}

fn crt_strerror(_err: i32) -> *const u8 {
    GENERIC_ERR_STR.as_ptr()
}

fn crt_wcslen(s: *const u16) -> usize {
    if s.is_null() {
        return 0;
    }
    let mut n = 0usize;
    unsafe {
        while *s.add(n) != 0 {
            n += 1;
        }
    }
    n
}

fn crt_wcsnlen(s: *const u16, max: usize) -> usize {
    if s.is_null() {
        return 0;
    }
    let mut n = 0usize;
    unsafe {
        while n < max && *s.add(n) != 0 {
            n += 1;
        }
    }
    n
}

fn crt_wcscmp(a: *const u16, b: *const u16) -> i32 {
    if a.is_null() || b.is_null() {
        return 0;
    }
    let mut i = 0usize;
    unsafe {
        loop {
            let x = *a.add(i);
            let y = *b.add(i);
            if x != y || x == 0 {
                return i32::from(x) - i32::from(y);
            }
            i += 1;
        }
    }
}

fn crt_wcsicmp(a: *const u16, b: *const u16) -> i32 {
    if a.is_null() || b.is_null() {
        return 0;
    }
    let mut i = 0usize;
    unsafe {
        loop {
            let x = crt_towlower(*a.add(i));
            let y = crt_towlower(*b.add(i));
            if x != y || x == 0 {
                return i32::from(x) - i32::from(y);
            }
            i += 1;
        }
    }
}

fn crt_wcsxfrm(dst: *mut u16, src: *const u16, n: usize) -> usize {
    let len = crt_wcslen(src);
    if !dst.is_null() && n > 0 {
        let copy = len.min(n - 1);
        unsafe {
            ptr::copy_nonoverlapping(src, dst, copy);
            dst.add(copy).write(0);
        }
    }
    len
}

fn crt_tolower(c: i32) -> i32 {
    if (b'A' as i32..=b'Z' as i32).contains(&c) {
        c + 32
    } else {
        c
    }
}

fn crt_towlower(c: u16) -> u16 {
    if (b'A' as u16..=b'Z' as u16).contains(&c) {
        c + 32
    } else {
        c
    }
}

fn crt_towupper(c: u16) -> u16 {
    if (b'a' as u16..=b'z' as u16).contains(&c) {
        c - 32
    } else {
        c
    }
}

fn crt_isalnum(c: i32) -> i32 {
    i32::from((c as u8).is_ascii_alphanumeric())
}

fn crt_isalpha(c: i32) -> i32 {
    i32::from((c as u8).is_ascii_alphabetic())
}

fn crt_isdigit(c: i32) -> i32 {
    i32::from((c as u8).is_ascii_digit())
}

fn crt_isprint(c: i32) -> i32 {
    i32::from((0x20..=0x7e).contains(&c))
}

fn crt_isspace(c: i32) -> i32 {
    i32::from(matches!(c as u8, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c))
}

fn crt_isxdigit(c: i32) -> i32 {
    i32::from((c as u8).is_ascii_hexdigit())
}

fn crt_wctype(prop: *const u8) -> u16 {
    if prop.is_null() {
        return 0;
    }
    unsafe {
        with_kernel_gs(|_| match read_ansi_string_pub(prop, 32).as_deref() {
            Some("alnum") => 1,
            Some("alpha") => 2,
            Some("digit") => 3,
            Some("space") => 4,
            Some("xdigit") => 5,
            Some("lower") => 6,
            Some("upper") => 7,
            Some("print") => 8,
            _ => 0,
        })
    }
}

fn crt_iswctype(c: u16, desc: u16) -> i32 {
    if c > 0x7f {
        return 0;
    }
    let ch = c as i32;
    match desc {
        1 => crt_isalnum(ch),
        2 => crt_isalpha(ch),
        3 => crt_isdigit(ch),
        4 => crt_isspace(ch),
        5 => crt_isxdigit(ch),
        6 => i32::from((b'a' as i32..=b'z' as i32).contains(&ch)),
        7 => i32::from((b'A' as i32..=b'Z' as i32).contains(&ch)),
        8 => crt_isprint(ch),
        _ => 0,
    }
}

fn crt_mbrlen(s: *const u8, n: usize, _ps: u64) -> usize {
    if s.is_null() || n == 0 {
        return 0;
    }
    let b = unsafe { *s };
    if b == 0 { 0 } else { 1 }
}

fn crt_mbrtowc(pwc: *mut u16, s: *const u8, n: usize, _ps: u64) -> usize {
    if s.is_null() {
        return 0;
    }
    if n == 0 {
        return usize::MAX - 1;
    }
    let b = unsafe { *s };
    if !pwc.is_null() {
        unsafe { pwc.write(u16::from(b)) };
    }
    if b == 0 { 0 } else { 1 }
}

fn crt_mbsrtowcs(dst: *mut u16, src: *mut *const u8, len: usize, _ps: u64) -> usize {
    if src.is_null() {
        return 0;
    }
    let p = unsafe { *src };
    if p.is_null() {
        return 0;
    }
    let slen = crt_strlen(p);
    if dst.is_null() {
        return slen;
    }
    let count = slen.min(len);
    unsafe {
        for i in 0..count {
            dst.add(i).write(u16::from(*p.add(i)));
        }
        if count < len {
            dst.add(count).write(0);
            *src = ptr::null();
        } else {
            *src = p.add(count);
        }
    }
    count
}

fn crt_wcrtomb(s: *mut u8, wc: u16, _ps: u64) -> usize {
    if !s.is_null() {
        unsafe { s.write((wc & 0xff) as u8) };
    }
    1
}

fn crt_strtol(s: *const c_char, end: *mut *mut c_char, base: c_int) -> i32 {
    unsafe { with_kernel_gs(|_| strtol(s, end, base) as i32) }
}

fn crt_strtoll(s: *const c_char, end: *mut *mut c_char, base: c_int) -> i64 {
    unsafe { with_kernel_gs(|_| strtoll(s, end, base)) }
}

fn crt_strtoul(s: *const c_char, end: *mut *mut c_char, base: c_int) -> u32 {
    unsafe { with_kernel_gs(|_| strtoul(s, end, base) as u32) }
}

fn crt_strtoull(s: *const c_char, end: *mut *mut c_char, base: c_int) -> u64 {
    unsafe { with_kernel_gs(|_| strtoull(s, end, base)) }
}

fn crt_fmaxf(a: f32, b: f32) -> f32 {
    unsafe { with_kernel_gs(|_| fmaxf(a, b)) }
}

fn crt_fminf(a: f32, b: f32) -> f32 {
    unsafe { with_kernel_gs(|_| fminf(a, b)) }
}

fn crt_powf(a: f32, b: f32) -> f32 {
    unsafe { with_kernel_gs(|_| powf(a, b)) }
}

fn crt_roundf(a: f32) -> f32 {
    unsafe { with_kernel_gs(|_| roundf(a)) }
}

fn crt_lroundf(a: f32) -> i32 {
    unsafe { with_kernel_gs(|_| lroundf(a) as i32) }
}

fn crt_mb_cur_max() -> i32 {
    1
}

fn crt_localeconv() -> *const WinLconv {
    &C_LCONV
}

fn crt_setlocale(_category: i32, _locale: *const u8) -> *const u8 {
    C_LOCALE_NAME.as_ptr()
}

fn crt_errno() -> *mut i32 {
    CRT_ERRNO.as_ptr()
}

fn crt_initterm(start: *const u64, end: *const u64) {
    if start.is_null() || end.is_null() {
        return;
    }
    unsafe {
        with_kernel_gs(|teb_va| {
            let mut cur = start;
            while cur < end {
                let f = cur.read();
                if f != 0 {
                    LAST_INITTERM_FN.store(f, Ordering::Release);
                    call_win64_callback(f, 0, 0, 0, 0, teb_va);
                }
                cur = cur.add(1);
            }
            LAST_INITTERM_FN.store(0, Ordering::Release);
        });
    }
}

fn crt_initterm_e(start: *const u64, end: *const u64) -> i32 {
    if start.is_null() || end.is_null() {
        return 0;
    }
    unsafe {
        with_kernel_gs(|teb_va| {
            let mut cur = start;
            while cur < end {
                let f = cur.read();
                if f != 0 {
                    LAST_INITTERM_FN.store(f, Ordering::Release);
                    let rc = call_win64_callback(f, 0, 0, 0, 0, teb_va) as i32;
                    if rc != 0 {
                        return rc;
                    }
                }
                cur = cur.add(1);
            }
            LAST_INITTERM_FN.store(0, Ordering::Release);
            0
        })
    }
}

fn crt_init_onexit_table(table: *mut u64) -> i32 {
    if !table.is_null() {
        unsafe {
            table.write(0);
            table.add(1).write(0);
            table.add(2).write(0);
        }
    }
    0
}

fn crt_register_onexit(_table: *mut u64, _func: u64) -> i32 {
    0
}

fn crt_execute_onexit_table(_table: *mut u64) -> i32 {
    0
}

fn crt_beginthreadex(
    _security: u64,
    stack_size: u32,
    start_addr: u64,
    arg: u64,
    init_flag: u32,
    out_tid: *mut u32,
) -> u64 {
    unsafe { with_kernel_gs(|_| spawn_win64_thread(start_addr, arg, out_tid, stack_size as usize, init_flag)) }
}

fn crt_endthreadex(code: u32) -> ! {
    unsafe { exit_win64_thread(code) }
}

fn crt_abort() -> ! {
    unsafe {
        with_kernel_gs(|_| {
            let last_fn = LAST_INITTERM_FN.load(Ordering::Acquire);
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-crt abort() last_initterm={last_fn:#x}"
            ));
        });
        exit_win64_thread(3)
    }
}

fn crt_exit(code: i32) -> ! {
    unsafe { exit_win64_thread(code as u32) }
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
        exit_win64_thread(3)
    }
}

fn crt_setjmp(_buf: *mut u8, _frame: u64) -> i32 {
    0
}

fn crt_longjmp(_buf: *const u8, val: i32) -> ! {
    unsafe {
        with_kernel_gs(|_| {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-crt longjmp({val})"
            ));
        });
        exit_win64_thread(if val == 0 { 1 } else { val as u32 })
    }
}

fn crt_qsort(base: *mut u8, nmemb: usize, size: usize, cmp: u64) {
    if base.is_null() || nmemb <= 1 || size == 0 || cmp == 0 {
        return;
    }
    unsafe {
        with_kernel_gs(|teb_va| {
            let mut tmp = vec![0u8; size];
            let mut swap = |a: usize, b: usize| {
                if a == b {
                    return;
                }
                let pa = base.add(a * size);
                let pb = base.add(b * size);
                ptr::copy_nonoverlapping(pa, tmp.as_mut_ptr(), size);
                ptr::copy_nonoverlapping(pb, pa, size);
                ptr::copy_nonoverlapping(tmp.as_ptr(), pb, size);
            };
            let compare = |a: usize, b: usize| -> i32 {
                let pa = base.add(a * size) as u64;
                let pb = base.add(b * size) as u64;
                call_win64_callback(cmp, pa, pb, 0, 0, teb_va) as i32
            };
            // In-place heapsort (O(n log n) worst-case, zero recursion).
            let mut start = nmemb / 2;
            while start > 0 {
                start -= 1;
                let mut root = start;
                loop {
                    let child = root * 2 + 1;
                    if child >= nmemb {
                        break;
                    }
                    let mut largest = root;
                    if compare(largest, child) < 0 {
                        largest = child;
                    }
                    if child + 1 < nmemb && compare(largest, child + 1) < 0 {
                        largest = child + 1;
                    }
                    if largest == root {
                        break;
                    }
                    swap(root, largest);
                    root = largest;
                }
            }
            let mut end = nmemb;
            while end > 1 {
                end -= 1;
                swap(0, end);
                let mut root = 0;
                loop {
                    let child = root * 2 + 1;
                    if child >= end {
                        break;
                    }
                    let mut largest = root;
                    if compare(largest, child) < 0 {
                        largest = child;
                    }
                    if child + 1 < end && compare(largest, child + 1) < 0 {
                        largest = child + 1;
                    }
                    if largest == root {
                        break;
                    }
                    swap(root, largest);
                    root = largest;
                }
            }
        });
    }
}

fn crt_rand_s(out: *mut u32) -> i32 {
    if out.is_null() {
        return 22;
    }
    unsafe {
        with_kernel_gs(|_| {
            let mut bytes = [0u8; 4];
            let _ = crate::arch::entropy::fill(&mut bytes);
            out.write(u32::from_le_bytes(bytes));
            0
        })
    }
}

fn crt_getenv(name: *const u8) -> *const u8 {
    unsafe {
        with_kernel_gs(|_| {
            let Some(key) = read_ansi_string_pub(name, 256) else {
                return ptr::null();
            };
            get_env_var_cstr(&key)
        })
    }
}

fn crt_acrt_iob_func(idx: u32) -> u64 {
    match idx {
        0 => FILE_STDIN,
        1 => FILE_STDOUT,
        _ => FILE_STDERR,
    }
}

fn crt_stdio_vfprintf(
    _options: u64,
    stream: u64,
    fmt: *const u8,
    _locale: u64,
    va_list: *const u64,
) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let Some(fmt_str) = read_ansi_string_pub(fmt, 4096) else {
                return -1;
            };
            let formatted = format_va_to_string(&fmt_str, va_list);
            write_to_stream(stream, formatted.as_bytes()) as i32
        })
    }
}

fn crt_stdio_vfwprintf(
    _options: u64,
    stream: u64,
    fmt: *const u16,
    _locale: u64,
    va_list: *const u64,
) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let Some(fmt_str) = read_wide_string_pub(fmt, 4096) else {
                return -1;
            };
            let formatted = format_va_to_string(&fmt_str, va_list);
            write_to_stream(stream, formatted.as_bytes()) as i32
        })
    }
}

fn crt_stdio_vsprintf(
    _options: u64,
    buf: *mut u8,
    buf_count: usize,
    fmt: *const u8,
    _locale: u64,
    va_list: *const u64,
) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let Some(fmt_str) = read_ansi_string_pub(fmt, 4096) else {
                return -1;
            };
            let formatted = format_va_to_string(&fmt_str, va_list);
            let bytes = formatted.as_bytes();
            if !buf.is_null() && buf_count > 0 {
                let copy = bytes.len().min(buf_count - 1);
                ptr::copy_nonoverlapping(bytes.as_ptr(), buf, copy);
                buf.add(copy).write(0);
            }
            bytes.len() as i32
        })
    }
}

fn crt_fopen(path: *const u8, mode: *const u8) -> u64 {
    unsafe {
        with_kernel_gs(|_| {
            let (Some(p), Some(m)) = (read_ansi_string_pub(path, 512), read_ansi_string_pub(mode, 16))
            else {
                return 0;
            };
            open_crt_file_common(&p, &m)
        })
    }
}

fn crt_wfopen(path: *const u16, mode: *const u16) -> u64 {
    unsafe {
        with_kernel_gs(|_| {
            let (Some(p), Some(m)) =
                (read_wide_string_pub(path, 512), read_wide_string_pub(mode, 16))
            else {
                return 0;
            };
            open_crt_file_common(&p, &m)
        })
    }
}

fn crt_wfopen_s(out: *mut u64, path: *const u16, mode: *const u16) -> i32 {
    let f = crt_wfopen(path, mode);
    if !out.is_null() {
        unsafe { out.write(f) };
    }
    if f == 0 { 2 } else { 0 }
}

fn crt_fdopen(handle_id: i32, _mode: *const u8) -> u64 {
    if handle_id < 0 { 0 } else { handle_id as u64 }
}

fn flush_crt_file(stream: u64, remove: bool) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let pending = {
                let mut files = CRT_FILES.lock();
                if remove {
                    files.remove(&stream).and_then(|f| {
                        if f.writable && f.dirty && !f.path.is_empty() {
                            Some((f.path, f.data))
                        } else {
                            None
                        }
                    })
                } else {
                    files.get_mut(&stream).and_then(|f| {
                        if f.writable && f.dirty && !f.path.is_empty() {
                            f.dirty = false;
                            Some((f.path.clone(), f.data.clone()))
                        } else {
                            None
                        }
                    })
                }
            };
            if let Some((path, data)) = pending {
                if !write_ext4_file_opt(&path, &data) {
                    CRT_ERRNO.store(5, Ordering::Relaxed);
                    return -1;
                }
            }
            0
        })
    }
}

fn crt_fclose(stream: u64) -> i32 {
    flush_crt_file(stream, true)
}

fn crt_fflush(stream: u64) -> i32 {
    flush_crt_file(stream, false)
}

fn crt_fread(dst: *mut u8, size: usize, nmemb: usize, stream: u64) -> usize {
    if dst.is_null() || size == 0 || nmemb == 0 {
        return 0;
    }
    unsafe {
        with_kernel_gs(|_| {
            let total = size.saturating_mul(nmemb);
            let slice = core::slice::from_raw_parts_mut(dst, total);
            read_from_stream(stream, slice) / size
        })
    }
}

fn crt_fwrite(src: *const u8, size: usize, nmemb: usize, stream: u64) -> usize {
    if src.is_null() || size == 0 || nmemb == 0 {
        return 0;
    }
    unsafe {
        with_kernel_gs(|_| {
            let total = size.saturating_mul(nmemb);
            let slice = core::slice::from_raw_parts(src, total);
            write_to_stream(stream, slice) / size
        })
    }
}

fn crt_fseeki64(stream: u64, offset: i64, origin: i32) -> i32 {
    unsafe {
        with_kernel_gs(|_| {
            let mut files = CRT_FILES.lock();
            let Some(f) = files.get_mut(&stream) else {
                return -1;
            };
            let base = match origin {
                0 => 0i64,
                1 => f.pos as i64,
                2 => f.data.len() as i64,
                _ => return -1,
            };
            let next = base.saturating_add(offset);
            if next < 0 {
                return -1;
            }
            f.pos = next as usize;
            f.eof = false;
            f.unget = None;
            0
        })
    }
}

fn crt_fseek(stream: u64, offset: i32, origin: i32) -> i32 {
    crt_fseeki64(stream, i64::from(offset), origin)
}

fn crt_ftelli64(stream: u64) -> i64 {
    unsafe {
        with_kernel_gs(|_| {
            CRT_FILES
                .lock()
                .get(&stream)
                .map_or(-1, |f| f.pos as i64)
        })
    }
}

fn crt_ftell(stream: u64) -> i32 {
    crt_ftelli64(stream) as i32
}

fn crt_rewind(stream: u64) {
    let _ = crt_fseeki64(stream, 0, 0);
}

fn crt_fgets(buf: *mut u8, n: i32, stream: u64) -> *mut u8 {
    if buf.is_null() || n <= 1 {
        return ptr::null_mut();
    }
    unsafe {
        with_kernel_gs(|_| {
            let mut count = 0usize;
            let limit = (n - 1) as usize;
            let mut one = [0u8; 1];
            while count < limit {
                if read_from_stream(stream, &mut one) == 0 {
                    break;
                }
                buf.add(count).write(one[0]);
                count += 1;
                if one[0] == b'\n' {
                    break;
                }
            }
            if count == 0 {
                return ptr::null_mut();
            }
            buf.add(count).write(0);
            buf
        })
    }
}

fn crt_fputc(c: i32, stream: u64) -> i32 {
    let b = [c as u8];
    unsafe {
        with_kernel_gs(|_| {
            if write_to_stream(stream, &b) == 1 {
                c & 0xff
            } else {
                -1
            }
        })
    }
}

fn crt_fputs(s: *const u8, stream: u64) -> i32 {
    if s.is_null() {
        return -1;
    }
    let len = crt_strlen(s);
    unsafe {
        with_kernel_gs(|_| {
            let slice = core::slice::from_raw_parts(s, len);
            write_to_stream(stream, slice) as i32
        })
    }
}

fn crt_fputwc(c: u16, stream: u64) -> u16 {
    let b = [(c & 0xff) as u8];
    unsafe {
        with_kernel_gs(|_| {
            write_to_stream(stream, &b);
        });
    }
    c
}

fn crt_getc(stream: u64) -> i32 {
    let mut b = [0u8; 1];
    unsafe {
        with_kernel_gs(|_| {
            if read_from_stream(stream, &mut b) == 1 {
                i32::from(b[0])
            } else {
                -1
            }
        })
    }
}

fn crt_getwc(stream: u64) -> u16 {
    let c = crt_getc(stream);
    if c < 0 { 0xffff } else { c as u16 }
}

fn crt_ungetc(c: i32, stream: u64) -> i32 {
    if c < 0 {
        return -1;
    }
    unsafe {
        with_kernel_gs(|_| {
            if let Some(f) = CRT_FILES.lock().get_mut(&stream) {
                f.unget = Some(c as u8);
                f.eof = false;
                c & 0xff
            } else {
                -1
            }
        })
    }
}

fn crt_ungetwc(c: u16, stream: u64) -> u16 {
    if c == 0xffff {
        return 0xffff;
    }
    let _ = crt_ungetc(i32::from((c & 0xff) as u8), stream);
    c
}

fn crt_fileno(stream: u64) -> i32 {
    match stream {
        FILE_STDIN => 0,
        FILE_STDOUT => 1,
        FILE_STDERR => 2,
        other => other as i32,
    }
}

fn crt_get_osfhandle(handle_id: i32) -> i64 {
    i64::from(handle_id)
}

fn crt_open(path: *const u8, oflag: i32, _pmode: i32) -> i32 {
    const O_APPEND: i32 = 0x0008;
    const O_CREAT: i32 = 0x0100;
    const O_TRUNC: i32 = 0x0200;
    let writable = (oflag & 3) != 0;
    let mode = if !writable {
        "rb"
    } else if (oflag & O_TRUNC) != 0 {
        "w+b"
    } else if (oflag & O_APPEND) != 0 {
        "a+b"
    } else if (oflag & O_CREAT) != 0 {
        "r+b"
    } else {
        "r+b"
    };
    unsafe {
        with_kernel_gs(|_| {
            let Some(p) = read_ansi_string_pub(path, 512) else {
                return -1;
            };
            // When `O_CREAT` is NOT set on a write open, fail if file does not exist.
            if writable && (oflag & (O_CREAT | O_TRUNC)) == 0 && read_ext4_file_opt(&p).is_none() {
                CRT_ERRNO.store(2, Ordering::Relaxed);
                return -1;
            }
            let id = open_crt_file_common(&p, mode);
            if id == 0 { -1 } else { id as i32 }
        })
    }
}

fn crt_close(handle_id: i32) -> i32 {
    crt_fclose(handle_id as u64)
}

fn crt_read(handle_id: i32, buf: *mut u8, count: u32) -> i32 {
    if buf.is_null() {
        return -1;
    }
    unsafe {
        with_kernel_gs(|_| {
            let slice = core::slice::from_raw_parts_mut(buf, count as usize);
            read_from_stream(handle_id as u64, slice) as i32
        })
    }
}

fn crt_write(handle_id: i32, buf: *const u8, count: u32) -> i32 {
    if buf.is_null() {
        return -1;
    }
    let stream = match handle_id {
        1 => FILE_STDOUT,
        2 => FILE_STDERR,
        other => other as u64,
    };
    unsafe {
        with_kernel_gs(|_| {
            let slice = core::slice::from_raw_parts(buf, count as usize);
            write_to_stream(stream, slice) as i32
        })
    }
}

fn crt_lseeki64(handle_id: i32, offset: i64, origin: i32) -> i64 {
    if crt_fseeki64(handle_id as u64, offset, origin) == 0 {
        crt_ftelli64(handle_id as u64)
    } else {
        -1
    }
}

fn crt_fstat64(handle_id: i32, stat_buf: *mut u8) -> i32 {
    if stat_buf.is_null() {
        return -1;
    }
    unsafe {
        with_kernel_gs(|_| {
            let size = CRT_FILES
                .lock()
                .get(&(handle_id as u64))
                .map(|f| f.data.len() as i64);
            let Some(sz) = size else { return -1 };
            ptr::write_bytes(stat_buf, 0, 56);
            (stat_buf.add(6) as *mut u16).write(0o100644);
            (stat_buf.add(24) as *mut i64).write(sz);
            0
        })
    }
}

fn crt_strftime(buf: *mut u8, max: usize, _fmt: *const u8, _tm: u64) -> usize {
    if !buf.is_null() && max > 0 {
        unsafe { buf.write(0) };
    }
    0
}

fn crt_wcsftime(buf: *mut u16, max: usize, _fmt: *const u16, _tm: u64) -> usize {
    if !buf.is_null() && max > 0 {
        unsafe { buf.write(0) };
    }
    0
}

fn crt_zero_2(_a: u64, _b: u64) -> i32 {
    0
}

fn crt_zero_4(_a: u64, _b: u64, _c: u64, _d: u64) -> i32 {
    0
}

fn crt_noop_1(_a: u64) {}

fn msvcrt_lc_codepage_func() -> u32 {
    65001
}
fn msvcrt_iob_func() -> u64 {
    crt_acrt_iob_func(0) as u64
}
fn msvcrt_dllonexit(func: u64, _begin: u64, _end: u64) -> u64 {
    func
}
fn msvcrt_onexit(func: u64) -> u64 {
    func
}
fn msvcrt_amsg_exit(code: i32) {
    crt_exit(code)
}
fn msvcrt_getcwd(buf: u64, maxlen: i32) -> u64 {
    let cwd = crate::win64_extended::kernel(|_| crate::win64_runtime::cp2077::current_dir());
    let needed = cwd.len() + 1;
    let dst = if buf != 0 {
        if maxlen <= 0 || (maxlen as usize) < needed {
            CRT_ERRNO.store(34, Ordering::Relaxed); // ERANGE
            return 0;
        }
        buf
    } else {
        let cap = needed.max(maxlen.max(0) as usize);
        let p = crt_malloc(cap) as u64;
        if p == 0 {
            return 0;
        }
        p
    };
    crate::win64_extended::write_ansi(&cwd, dst, needed as u32);
    dst
}
fn msvcrt_stricmp(a: u64, b: u64) -> i32 {
    let mut i = 0u64;
    loop {
        let ca = crate::win64_extended::get::<u8>(a.wrapping_add(i)).unwrap_or(0).to_ascii_lowercase();
        let cb = crate::win64_extended::get::<u8>(b.wrapping_add(i)).unwrap_or(0).to_ascii_lowercase();
        if ca != cb || ca == 0 {
            return i32::from(ca) - i32::from(cb);
        }
        i += 1;
    }
}
fn msvcrt_ultoa(val: u32, buf: u64, radix: i32) -> u64 {
    if buf == 0 || !(2..=36).contains(&radix) {
        return buf;
    }
    let mut n = val;
    let r = radix as u32;
    let mut digits = [0u8; 36];
    let mut len = 0usize;
    loop {
        let d = (n % r) as u8;
        digits[len] = if d < 10 { b'0' + d } else { b'a' + (d - 10) };
        len += 1;
        n /= r;
        if n == 0 {
            break;
        }
    }
    for i in 0..len {
        crate::win64_extended::put(buf.wrapping_add(i as u64), digits[len - 1 - i]);
    }
    crate::win64_extended::put(buf.wrapping_add(len as u64), 0u8);
    buf
}
fn msvcrt_strcspn(s: u64, reject: u64) -> usize {
    if s == 0 || reject == 0 {
        return 0;
    }
    let mut rej = [false; 256];
    let mut j = 0u64;
    while j < 4096 {
        let c = crate::win64_extended::get::<u8>(reject.wrapping_add(j)).unwrap_or(0);
        if c == 0 {
            break;
        }
        rej[c as usize] = true;
        j += 1;
    }
    let mut i = 0u64;
    loop {
        let c = crate::win64_extended::get::<u8>(s.wrapping_add(i)).unwrap_or(0);
        if c == 0 || rej[c as usize] {
            return i as usize;
        }
        i += 1;
    }
}
fn msvcrt_wcschr(s: u64, ch: u16) -> u64 {
    if s == 0 {
        return 0;
    }
    let mut i = 0u64;
    loop {
        let addr = s.wrapping_add(i * 2);
        let c = crate::win64_extended::get::<u16>(addr).unwrap_or(0);
        if c == ch {
            return addr;
        }
        if c == 0 {
            return 0;
        }
        i += 1;
    }
}
fn msvcrt_feof(stream: u64) -> i32 {
    if stream == 0 || stream < FILE_FIRST_USER {
        return 0;
    }
    crate::win64_extended::kernel(|_| {
        CRT_FILES
            .lock()
            .get(&stream)
            .map_or(1, |f| i32::from(f.pos >= f.data.len()))
    })
}
fn msvcrt_vsnwprintf(buf: u64, count: usize, fmt: u64, _va: u64) -> i32 {
    if buf == 0 || count == 0 || fmt == 0 {
        return 0;
    }
    let mut written = 0usize;
    while written + 1 < count {
        let c = crate::win64_extended::get::<u16>(fmt.wrapping_add((written * 2) as u64)).unwrap_or(0);
        crate::win64_extended::put(buf.wrapping_add((written * 2) as u64), c);
        if c == 0 {
            return written as i32;
        }
        written += 1;
    }
    crate::win64_extended::put(buf.wrapping_add((written * 2) as u64), 0u16);
    written as i32
}
fn msvcrt_fprintf(stream: u64, fmt: u64, a1: u64, a2: u64, a3: u64, a4: u64) -> i32 {
    let args = [a1, a2, a3, a4];
    crt_stdio_vfprintf(0, stream, fmt as *const u8, 0, args.as_ptr())
}
fn msvcrt_vfprintf(stream: u64, fmt: u64, va: u64) -> i32 {
    crt_stdio_vfprintf(0, stream, fmt as *const u8, 0, va as *const u64)
}
fn msvcrt_fwprintf(stream: u64, fmt: u64, a1: u64, a2: u64, a3: u64, a4: u64) -> i32 {
    let args = [a1, a2, a3, a4];
    crt_stdio_vfwprintf(0, stream, fmt as *const u16, 0, args.as_ptr())
}
fn msvcrt_bsearch(key: u64, base: u64, num: usize, size: usize, cmp: u64) -> u64 {
    if key == 0 || base == 0 || num == 0 || size == 0 || cmp == 0 {
        return 0;
    }
    let mut lo = 0usize;
    let mut hi = num;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let elem = base.wrapping_add((mid * size) as u64);
        let ord = crate::win64_extended::kernel(|teb| {
            crate::win64_extended::callback(cmp, [key, elem, 0, 0], teb) as i32
        });
        if ord == 0 {
            return elem;
        } else if ord < 0 {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    0
}
fn msvcrt_printf(fmt: u64, a1: u64, a2: u64, a3: u64, a4: u64) -> i32 {
    let args = [a1, a2, a3, a4];
    crt_stdio_vfprintf(0, 1, fmt as *const u8, 0, args.as_ptr())
}
fn msvcrt_signal(_sig: i32, _handler: u64) -> u64 {
    0
}
fn msvcrt_putenv(_entry: u64) -> i32 {
    0
}
fn msvcrt_c_specific_handler(_rec: u64, _frame: u64, _ctx: u64, _disp: u64) -> u32 {
    1 // ExceptionContinueSearch
}
}

static MSVCRT_MB_CUR_MAX: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(1);

fn resolve_msvcrt_compat_symbol(name: &str) -> Option<u64> {
    Some(match name {
        "__C_specific_handler" => msvcrt_c_specific_handler as *const () as u64,
        "___lc_codepage_func" => msvcrt_lc_codepage_func as *const () as u64,
        "__dllonexit" => msvcrt_dllonexit as *const () as u64,
        "__iob_func" => msvcrt_iob_func as *const () as u64,
        "__mb_cur_max" => (&MSVCRT_MB_CUR_MAX as *const core::sync::atomic::AtomicI32) as u64,
        "_amsg_exit" => msvcrt_amsg_exit as *const () as u64,
        "_getcwd" => msvcrt_getcwd as *const () as u64,
        "_onexit" => msvcrt_onexit as *const () as u64,
        "_putenv" | "putenv" => msvcrt_putenv as *const () as u64,
        "_setjmp" => crt_setjmp as *const () as u64,
        "_stricmp" => msvcrt_stricmp as *const () as u64,
        "_ultoa" => msvcrt_ultoa as *const () as u64,
        "_unlock" | "_lock" => crt_noop_1 as *const () as u64,
        "_vsnwprintf" => msvcrt_vsnwprintf as *const () as u64,
        "bsearch" => msvcrt_bsearch as *const () as u64,
        "exit" => crt_exit as *const () as u64,
        "feof" => msvcrt_feof as *const () as u64,
        "fprintf" => msvcrt_fprintf as *const () as u64,
        "fwprintf" => msvcrt_fwprintf as *const () as u64,
        "printf" => msvcrt_printf as *const () as u64,
        "signal" => msvcrt_signal as *const () as u64,
        "strcspn" => msvcrt_strcspn as *const () as u64,
        "vfprintf" => msvcrt_vfprintf as *const () as u64,
        "wcschr" => msvcrt_wcschr as *const () as u64,
        _ => return None,
    })
}
