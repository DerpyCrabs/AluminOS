use crate::derpl_ffi::abi_dispatch as ffi;
use alloc::vec::Vec;
pub struct TlsTable {
    allocated: u64,
    values: [u64; 64],
}
impl TlsTable {
    pub const fn new() -> Self {
        Self {
            allocated: 0,
            values: [0; 64],
        }
    }
    pub fn alloc(&mut self) -> Option<u32> {
        let i = self.allocated.trailing_ones();
        if i == 64 {
            return None;
        }
        self.allocated |= 1 << i;
        Some(i)
    }
    fn contains(&self, i: u32) -> bool {
        i < 64 && self.allocated & (1 << i) != 0
    }
    pub fn free(&mut self, i: u32) -> bool {
        if !self.contains(i) {
            return false;
        }
        self.values[i as usize] = 0;
        self.allocated &= !(1 << i);
        true
    }
    pub fn get(&self, i: u32) -> Option<u64> {
        self.contains(i).then(|| self.values[i as usize])
    }
    pub fn set(&mut self, i: u32, value: u64) -> bool {
        if !self.contains(i) {
            return false;
        }
        self.values[i as usize] = value;
        true
    }
}
#[derive(Default)]
pub struct VehRegistry {
    entries: Vec<(u64, u64)>,
    last: u64,
}
impl VehRegistry {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn add(&mut self, first: bool, va: u64) -> u64 {
        if va == 0 || self.entries.len() == 64 || self.last == u64::MAX {
            return 0;
        }
        self.last += 1;
        let at = if first { 0 } else { self.entries.len() };
        self.entries.insert(at, (self.last, va));
        self.last
    }
    pub fn remove(&mut self, handle: u64) -> bool {
        if let Some(i) = self.entries.iter().position(|v| v.0 == handle) {
            self.entries.remove(i);
            true
        } else {
            false
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = &(u64, u64)> {
        self.entries.iter()
    }
}
pub fn is_vulkan_dll(dll: &str) -> bool {
    ffi::wabi_is_vulkan_dll(dll.as_bytes())
}

// Dispatch IDs are zero-based in declaration order. A miss returns -1.
macro_rules! dispatch_enum {
    ($(#[$attr:meta])* pub enum $name:ident { $($variant:ident),+ $(,)? }) => {
        $(#[$attr])*
        #[derive(Debug, Copy, Clone, Eq, PartialEq)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub(crate) fn from_id(id: i32) -> Option<Self> {
                const VARIANTS: &[$name] = &[$($name::$variant),+];
                VARIANTS.get(id as usize).copied()
            }
        }
    };
}
pub(crate) use dispatch_enum;

dispatch_enum! {
    pub enum Win32Api {
        GetStdHandle, WriteFile, WriteConsoleA, ExitProcess, GetLastError, SetLastError,
        GetCurrentThreadId, GetCurrentProcessId, GetCurrentProcess, GetCurrentThread, TlsAlloc,
        TlsFree, TlsGetValue, TlsSetValue, VirtualAlloc, VirtualFree, VirtualProtect,
        GetModuleHandleA, GetModuleHandleW, GetProcAddress, QueryPerformanceCounter,
        QueryPerformanceFrequency, GetSystemTimeAsFileTime, AddVectoredExceptionHandler,
        RemoveVectoredExceptionHandler, GetProcessHeap, HeapAlloc, HeapReAlloc, HeapFree,
        HeapSize, GetCommandLineA, GetCommandLineW, GetStartupInfoW, InitializeCriticalSection,
        EnterCriticalSection, LeaveCriticalSection, DeleteCriticalSection, EncodePointer,
        DecodePointer, IsProcessorFeaturePresent, Sleep,
        RtlCaptureContext, RtlLookupFunctionEntry, RtlVirtualUnwind, RtlUnwindEx,
        RtlDllShutdownInProgress, NtQueryTimerResolution, NtSetTimerResolution, NtDelayExecution,
        NtQueryInformationProcess,
        CreateThread, ExitThread, GetExitCodeThread, ResumeThread, SuspendThread, SwitchToThread,
        CreateEventA, CreateEventW, SetEvent, ResetEvent, PulseEvent, CreateMutexA, CreateMutexW,
        ReleaseMutex, CreateSemaphoreA, CreateSemaphoreW, ReleaseSemaphore, WaitForSingleObject,
        WaitForSingleObjectEx, WaitForMultipleObjects, WaitForMultipleObjectsEx, CloseHandle,
        DuplicateHandle, InitializeCriticalSectionEx, InitializeCriticalSectionAndSpinCount,
        TryEnterCriticalSection, InitializeSRWLock, AcquireSRWLockExclusive,
        ReleaseSRWLockExclusive, AcquireSRWLockShared, ReleaseSRWLockShared,
        TryAcquireSRWLockExclusive, TryAcquireSRWLockShared, InitializeConditionVariable,
        SleepConditionVariableSRW, SleepConditionVariableCS, WakeConditionVariable,
        WakeAllConditionVariable, WaitOnAddress, WakeByAddressSingle, WakeByAddressAll,
        CreateFileA, CreateFileW, ReadFile, SetFilePointer, SetFilePointerEx, GetFileSize,
        GetFileSizeEx, GetFileType, FlushFileBuffers, GetSystemInfo, GetNativeSystemInfo,
        GlobalMemoryStatusEx, GetTickCount, GetTickCount64, LoadLibraryA, LoadLibraryW,
        LoadLibraryExA, LoadLibraryExW, FreeLibrary, GetModuleFileNameA, GetModuleFileNameW,
        OutputDebugStringA, OutputDebugStringW, GetEnvironmentVariableA, GetEnvironmentVariableW,
        SetEnvironmentVariableA, GetCurrentDirectoryA, GetCurrentDirectoryW, SetCurrentDirectoryA,
        CreateDirectoryA, CreateDirectoryW, GetFileAttributesA, GetFileAttributesW,
        FindFirstFileA, FindNextFileA, FindClose, DeleteFileA, SetEndOfFile, MultiByteToWideChar,
        WideCharToMultiByte, GetACP, GetCPInfo, IsValidCodePage, IsDebuggerPresent,
        SetUnhandledExceptionFilter, UnhandledExceptionFilter, GetConsoleMode, SetConsoleMode,
        GetFullPathNameA, GetFullPathNameW, CompareStringW, LCMapStringW, GetStringTypeW,
        HeapCreate, HeapDestroy, CreateFileMappingA, CreateFileMappingW, FormatMessageW,
        GetModuleHandleExW, GetSystemDirectoryW, MoveFileW, DeleteFileW, DeviceIoControl,
        FindResourceW, FormatMessageA, FreeLibraryAndExitThread, GetModuleHandleExA,
        GetProcessAffinityMask, GetSystemDirectoryA, GetTempFileNameW, GetTempPathW,
        GetThreadContext, GetThreadPriority, InitOnceExecuteOnce, LoadResource, LocalFree,
        LockResource, MapViewOfFile, MoveFileA, OpenProcess, ProcessIdToSessionId,
        QueryFullProcessImageNameW, RaiseException, ReplaceFileA, SetProcessAffinityMask,
        SetThreadContext, SetThreadPriority, SetThreadDescription, GetSystemTimePreciseAsFileTime,
        GetHandleInformation, UnmapViewOfFile, VirtualQuery,
        BCryptGenRandom,
        PathCchCombineEx, PathCchRemoveFileSpec,
        SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
        SetupDiOpenDevRegKey,
        GetFileVersionInfoA, GetFileVersionInfoSizeA, VerQueryValueA, VerQueryValueW,
        ChangeDisplaySettingsExW, DisplayConfigGetDeviceInfo, EnumDisplayMonitors,
        GetDisplayConfigBufferSizes, GetMenu, GetWindowLongW, IsWindow, MonitorFromPoint,
        MoveWindow, OffsetRect, QueryDisplayConfig, SetRect, SetWindowLongW, SetWindowPos,
        RegisterClassA, RegisterClassW, RegisterClassExA, RegisterClassExW, UnregisterClassA,
        UnregisterClassW, CreateWindowExA, CreateWindowExW, DestroyWindow, ShowWindow,
        UpdateWindow, DefWindowProcA, DefWindowProcW, PeekMessageA, PeekMessageW, GetMessageA,
        GetMessageW, TranslateMessage, DispatchMessageA, DispatchMessageW, PostQuitMessage,
        PostMessageA, PostMessageW, GetClientRect, GetWindowRect, AdjustWindowRect,
        AdjustWindowRectEx, AdjustWindowRectExForDpi, SetWindowTextA, SetWindowTextW,
        GetWindowLongPtrA, GetWindowLongPtrW, SetWindowLongPtrA, SetWindowLongPtrW,
        GetSystemMetrics, LoadCursorA, LoadCursorW, LoadIconA, LoadIconW, SetCursor, ShowCursor,
        GetCursorPos, SetCursorPos, ClipCursor, ClientToScreen, ScreenToClient,
        GetForegroundWindow, GetActiveWindow, GetFocus, SetFocus, SetCapture, ReleaseCapture,
        GetKeyState, GetAsyncKeyState, RegisterRawInputDevices, GetRawInputData,
        MonitorFromWindow, GetMonitorInfoA, GetMonitorInfoW, EnumDisplaySettingsA,
        EnumDisplaySettingsW, MessageBoxA, MessageBoxW, GetDC, ReleaseDC, SetProcessDPIAware,
        SetProcessDpiAwarenessContext,
        CreateCompatibleDC, D3DKMTCloseAdapter, D3DKMTCreateDCFromMemory, D3DKMTCreateDevice,
        D3DKMTCreateKeyedMutex2, D3DKMTDestroyAllocation, D3DKMTDestroyDCFromMemory,
        D3DKMTDestroyDevice, D3DKMTDestroyKeyedMutex, D3DKMTDestroySynchronizationObject,
        D3DKMTEscape, D3DKMTOpenAdapterFromLuid, D3DKMTOpenKeyedMutex, D3DKMTOpenResource2,
        D3DKMTOpenResourceFromNtHandle, D3DKMTOpenSyncObjectFromNtHandle,
        D3DKMTOpenSynchronizationObject, D3DKMTQueryResourceInfo,
        D3DKMTQueryResourceInfoFromNtHandle, D3DKMTShareObjects, DeleteDC, GetDeviceCaps,
        GetStockObject,
        TimeGetTime, TimeBeginPeriod, TimeEndPeriod,
        AllocateLocallyUniqueId, RegNotifyChangeKeyValue, RegOpenKeyA, RegOpenKeyExA,
        RegOpenKeyExW, RegQueryValueExA, RegQueryValueExW, RegCloseKey,
        VkGetInstanceProcAddr, VkGetDeviceProcAddr, VkCreateInstance,
        VkEnumerateInstanceExtensionProperties, VkCreateWin32SurfaceKHR,
        VkGetPhysicalDeviceWin32PresentationSupportKHR,
    }
}

impl Win32Api {
    pub fn lookup(dll: &str, name: &str) -> Option<Self> {
        Self::from_id(ffi::wabi_win32(dll.as_bytes(), name.as_bytes()))
    }
}

impl Default for TlsTable {
    fn default() -> Self {
        Self::new()
    }
}

pub fn is_crt_dll(dll: &str) -> bool {
    ffi::wabi_is_crt_dll(dll.as_bytes())
}

dispatch_enum! {
    pub enum UcrtApi {
        MbCurMaxFunc, AcrtIobFunc, IntrinsicSetjmp, StdioCommonVfprintf, StdioCommonVfwprintf,
        StdioCommonVsprintf, AlignedFree, AlignedMalloc, Assert, Beginthreadex, Close,
        Endthreadex, Errno, ExecuteOnexitTable, Exit, Fdopen, Fileno, Fseeki64, Fstat64, Ftelli64,
        GetOsfhandle, InitializeOnexitTable, Initterm, InittermE, LockFile, Lseeki64, Open, Read,
        RegisterOnexitFunction, Setmode, Strdup, UnlockFile, Wcsicmp, Wfopen, WfopenS, Write,
        Abort, Calloc, Fclose, Fflush, Fgets, Fmaxf, Fminf, Fopen, Fputc, Fputs, Fputwc, Fread,
        Free, Fseek, Ftell, Fwrite, Getc, Getenv, Getwc, Isalnum, Isalpha, Isdigit, Isprint,
        Isspace, Iswctype, Isxdigit, Localeconv, Longjmp, Lroundf, Malloc, Mbrlen, Mbrtowc,
        Mbsrtowcs, Memchr, Memcmp, Memcpy, Memmove, Memset, Powf, Putc, Putwc, Qsort, RandS,
        Realloc, Rewind, Roundf, Setlocale, Setvbuf, Strchr, Strcmp, Strcoll, Strcpy, Strerror,
        Strftime, Strlen, Strncat, Strncmp, Strncpy, Strnlen, Strrchr, Strstr, Strtol, Strtoll,
        Strtoul, Strtoull, Strxfrm, Tolower, Towlower, Towupper, Ungetc, Ungetwc, Wcrtomb, Wcscmp,
        Wcscoll, Wcsftime, Wcslen, Wcsnlen, Wcsxfrm, Wctype,
    }
}

impl UcrtApi {
    pub fn lookup(name: &str) -> Option<Self> {
        Self::from_id(ffi::wabi_ucrt(name.as_bytes()))
    }
}

/// 64-bit Windows OVERLAPPED layout for positional file I/O.
#[repr(C)]
pub struct Overlapped {
    pub internal: u64,
    pub internal_high: u64,
    pub offset: u32,
    pub offset_high: u32,
    pub event: u64,
}

pub fn file_offset(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

pub fn mapping_view_range(
    size: usize,
    offset: u64,
    bytes: usize,
) -> Option<core::ops::Range<usize>> {
    let start = usize::try_from(offset).ok()?;
    if start >= size {
        return None;
    }
    let end = if bytes == 0 {
        size
    } else {
        start.checked_add(bytes)?
    };
    (end <= size).then_some(start..end)
}

#[cfg(test)]
mod win64_file_io_tests {
    use super::*;

    #[test]
    fn overlapped_layout_and_high_offset() {
        assert_eq!(core::mem::size_of::<Overlapped>(), 32);
        assert_eq!(core::mem::offset_of!(Overlapped, internal_high), 8);
        assert_eq!(core::mem::offset_of!(Overlapped, offset), 16);
        assert_eq!(core::mem::offset_of!(Overlapped, offset_high), 20);
        assert_eq!(core::mem::offset_of!(Overlapped, event), 24);
        assert_eq!(file_offset(2, 7), 0x2_0000_0007);
    }

    #[test]
    fn view_accepts_remainder_and_rejects_overruns() {
        assert_eq!(mapping_view_range(10, 4, 3), Some(4..7));
        assert_eq!(mapping_view_range(10, 4, 0), Some(4..10));
        assert_eq!(mapping_view_range(10, 4, 7), None);
        assert_eq!(mapping_view_range(10, 10, 0), None);
        assert_eq!(mapping_view_range(10, file_offset(1, 0), 1), None);
        assert_eq!(mapping_view_range(10, 1, usize::MAX), None);
    }
}

pub const USER_VA_END: u64 = 0x0000_7fff_ffff_0000;

/// VirtualAlloc rounds a fixed reservation down to allocation granularity.
/// Commit-only ranges start at the page containing the requested address.
pub fn allocation_range(address: u64, bytes: u64, reserve: bool) -> Option<(u64, u64)> {
    if bytes == 0 { return None; }
    let base = address & if reserve { !0xffff } else { !0xfff };
    let end = address.checked_add(bytes)?.checked_next_multiple_of(4096)?;
    if end > USER_VA_END || (address != 0 && base < 65536) { return None; }
    Some((base, end - base))
}

#[test]
fn fixed_allocation_covers_the_last_page_and_never_wraps_to_automatic() {
    assert_eq!(allocation_range(0x12fff, 2, true), Some((0x10000, 0x4000)));
    assert_eq!(allocation_range(0x12fff, 2, false), Some((0x12000, 0x2000)));
    assert_eq!(allocation_range(0, 1, true), Some((0, 4096)));
    assert_eq!(allocation_range(1, 1, true), None);
    assert_eq!(allocation_range(u64::MAX, 4096, true), None);
    assert_eq!(allocation_range(USER_VA_END - 1, 2, true), None);
}

/// In-place Win32 case conversion cannot expand a UTF-16 code unit.
pub fn case_unit(unit: u16, upper: bool) -> u16 {
    let Some(c) = char::from_u32(u32::from(unit)) else { return unit };
    fn single(mut result: impl Iterator<Item=char>, original:u16)->u16 {
        match (result.next(), result.next()) {
            (Some(mapped), None) if mapped.len_utf16() == 1 => mapped as u16,
            _ => original,
        }
    }
    if upper { single(c.to_uppercase(), unit) } else { single(c.to_lowercase(), unit) }
}

/// Offset of the last extension or the terminator, measured in UTF-16 units.
pub fn extension_offset(units: impl Iterator<Item=u16>) -> usize {
    let mut dot = None;
    let mut length = 0;
    for unit in units {
        match unit {
            0 => break,
            0x20 | 0x5c | 0x2f => dot = None,
            0x2e => dot = Some(length),
            _ => {}
        }
        length += 1;
    }
    dot.unwrap_or(length)
}

#[test]
fn utf16_in_place_case_and_path_indices() {
    assert_eq!(case_unit('я' as u16,true),'Я' as u16);
    assert_eq!(case_unit('É' as u16,false),'é' as u16);
    assert_eq!(case_unit('ß' as u16,true),'ß' as u16);
    assert_eq!(case_unit(0xd800,true),0xd800);
    for (name, stem) in [(r"C:\d.e\a.tar.gz", r"C:\d.e\a.tar"), ("😀.txt","😀"),
        ("a.b c","a.b c"), (r"d.e\file",r"d.e\file")] {
        assert_eq!(extension_offset(name.encode_utf16()),stem.encode_utf16().count());
    }
}

/// 100 ns ticks since 1601-01-01. Zero denotes an unrepresentable or missing time.
pub fn unix_filetime(seconds: i64, nanos: u32) -> u64 {
    if nanos >= 1_000_000_000 {
        return 0;
    }
    let ticks = (i128::from(seconds) + 11_644_473_600) * 10_000_000 + i128::from(nanos / 100);
    u64::try_from(ticks).unwrap_or(0)
}

#[test]
fn filetime_epoch_precision_and_range() {
    assert_eq!(unix_filetime(0, 0), 116_444_736_000_000_000);
    assert_eq!(unix_filetime(-1, 999_999_999), 116_444_735_999_999_999);
    assert_eq!(unix_filetime(-11_644_473_600, 199), 1);
    assert_eq!(unix_filetime(-11_644_473_601, 0), 0);
    assert_eq!(unix_filetime(i64::MAX, 0), 0);
    assert_eq!(unix_filetime(0, 1_000_000_000), 0);
}
