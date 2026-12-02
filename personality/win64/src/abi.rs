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
pub fn is_vulkan_dll(dll: &str) -> bool { dll.eq_ignore_ascii_case("vulkan-1.dll") }

macro_rules! apis {
    ($($legacy:ident),* ; $($rtl:ident),* ; $($kernel:ident),* ; $($dll:literal => [$($api:ident => $export:literal),*]),*) => {
        #[derive(Debug, Copy, Clone, Eq, PartialEq)]
        pub enum Win32Api { $($legacy,)* $($rtl,)* $($kernel,)* BCryptGenRandom, $($($api,)*)* }
        impl Win32Api {
            pub fn lookup(dll: &str, name: &str) -> Option<Self> {
                let core = dll.eq_ignore_ascii_case("kernel32.dll")
                    || dll.eq_ignore_ascii_case("kernelbase.dll")
                    || (dll.get(..16).is_some_and(|s| s.eq_ignore_ascii_case("api-ms-win-core-"))
                        && dll.get(dll.len().saturating_sub(4)..).is_some_and(|s| s.eq_ignore_ascii_case(".dll")));
                if dll.eq_ignore_ascii_case("kernelbase.dll") {
                    if name == "PathCchCombineEx" { return Some(Self::PathCchCombineEx); }
                    if name == "PathCchRemoveFileSpec" { return Some(Self::PathCchRemoveFileSpec); }
                }
                if core {
                    $(if name == stringify!($legacy) {return Some(Self::$legacy);})*
                    $(if name == stringify!($kernel) {return Some(Self::$kernel);})*
                }
                if core || dll.eq_ignore_ascii_case("ntdll.dll") {
                    $(if name == stringify!($rtl) {return Some(Self::$rtl);})*
                }
                if dll.eq_ignore_ascii_case("bcrypt.dll") && name == "BCryptGenRandom" {
                    return Some(Self::BCryptGenRandom);
                }
                $(if dll.eq_ignore_ascii_case($dll) { return match name { $($export => Some(Self::$api),)* _ => None }; })*
                None
            }
        }
    };
}
apis!(
GetStdHandle,
WriteFile,
WriteConsoleA,
ExitProcess,
GetLastError,
SetLastError,
GetCurrentThreadId,
GetCurrentProcessId,
GetCurrentProcess,
GetCurrentThread,
TlsAlloc,
TlsFree,
TlsGetValue,
TlsSetValue,
VirtualAlloc,
VirtualFree,
VirtualProtect,
GetModuleHandleA,
GetModuleHandleW,
GetProcAddress,
QueryPerformanceCounter,
QueryPerformanceFrequency,
GetSystemTimeAsFileTime,
AddVectoredExceptionHandler,
RemoveVectoredExceptionHandler,
GetProcessHeap,
HeapAlloc,
HeapReAlloc,
HeapFree,
HeapSize,
GetCommandLineA,
GetCommandLineW,
GetStartupInfoW,
InitializeCriticalSection,
EnterCriticalSection,
LeaveCriticalSection,
DeleteCriticalSection,
EncodePointer,
DecodePointer,
IsProcessorFeaturePresent,
Sleep;
RtlCaptureContext,RtlLookupFunctionEntry,RtlVirtualUnwind,RtlUnwindEx,
RtlDllShutdownInProgress,NtQueryTimerResolution,NtSetTimerResolution,NtDelayExecution,
NtQueryInformationProcess;
CreateThread,
ExitThread,
GetExitCodeThread,
ResumeThread,
SuspendThread,
SwitchToThread,
CreateEventA,
CreateEventW,
SetEvent,
ResetEvent,
PulseEvent,
CreateMutexA,
CreateMutexW,
ReleaseMutex,
CreateSemaphoreA,
CreateSemaphoreW,
ReleaseSemaphore,
WaitForSingleObject,
WaitForSingleObjectEx,
WaitForMultipleObjects,
WaitForMultipleObjectsEx,
CloseHandle,
DuplicateHandle,
InitializeCriticalSectionEx,
InitializeCriticalSectionAndSpinCount,
TryEnterCriticalSection,
InitializeSRWLock,
AcquireSRWLockExclusive,
ReleaseSRWLockExclusive,
AcquireSRWLockShared,
ReleaseSRWLockShared,
TryAcquireSRWLockExclusive,
TryAcquireSRWLockShared,
InitializeConditionVariable,
SleepConditionVariableSRW,
SleepConditionVariableCS,
WakeConditionVariable,
WakeAllConditionVariable,
WaitOnAddress,
WakeByAddressSingle,
WakeByAddressAll,
CreateFileA,
CreateFileW,
ReadFile,
SetFilePointer,
SetFilePointerEx,
GetFileSize,
GetFileSizeEx,
GetFileType,
FlushFileBuffers,
GetSystemInfo,
GetNativeSystemInfo,
GlobalMemoryStatusEx,
GetTickCount,
GetTickCount64,
LoadLibraryA,
LoadLibraryW,
LoadLibraryExA,
LoadLibraryExW,
FreeLibrary,
GetModuleFileNameA,
GetModuleFileNameW,
OutputDebugStringA,
OutputDebugStringW,
GetEnvironmentVariableA,
GetEnvironmentVariableW,
SetEnvironmentVariableA,
GetCurrentDirectoryA,
GetCurrentDirectoryW,
SetCurrentDirectoryA,
CreateDirectoryA,
CreateDirectoryW,
GetFileAttributesA,
GetFileAttributesW,
FindFirstFileA,
FindNextFileA,
FindClose,
DeleteFileA,
SetEndOfFile,
MultiByteToWideChar,
WideCharToMultiByte,
GetACP,
GetCPInfo,
IsValidCodePage,
IsDebuggerPresent,
SetUnhandledExceptionFilter,
UnhandledExceptionFilter,
GetConsoleMode,
SetConsoleMode,
GetFullPathNameA,
GetFullPathNameW,
CompareStringW,
LCMapStringW,
GetStringTypeW,
HeapCreate,
HeapDestroy,
CreateFileMappingA,
CreateFileMappingW,
FormatMessageW,
GetModuleHandleExW,
GetSystemDirectoryW,
MoveFileW,
DeleteFileW,
DeviceIoControl,
FindResourceW,
FormatMessageA,
FreeLibraryAndExitThread,
GetModuleHandleExA,
GetProcessAffinityMask,
GetSystemDirectoryA,
GetTempFileNameW,
GetTempPathW,
GetThreadContext,
GetThreadPriority,
InitOnceExecuteOnce,
LoadResource,
LocalFree,
LockResource,
MapViewOfFile,
MoveFileA,
OpenProcess,
ProcessIdToSessionId,
QueryFullProcessImageNameW,
RaiseException,
ReplaceFileA,
SetProcessAffinityMask,
SetThreadContext,
SetThreadPriority,
SetThreadDescription,
GetSystemTimePreciseAsFileTime,
GetHandleInformation,
UnmapViewOfFile,
VirtualQuery;
"api-ms-win-core-path-l1-1-0.dll" => [
    PathCchCombineEx => "PathCchCombineEx",
    PathCchRemoveFileSpec => "PathCchRemoveFileSpec"
],
"setupapi.dll" => [
    SetupDiEnumDeviceInterfaces => "SetupDiEnumDeviceInterfaces",
    SetupDiGetClassDevsW => "SetupDiGetClassDevsW",
    SetupDiGetDeviceInterfaceDetailW => "SetupDiGetDeviceInterfaceDetailW",
    SetupDiOpenDevRegKey => "SetupDiOpenDevRegKey"
],
"version.dll" => [
    GetFileVersionInfoA => "GetFileVersionInfoA",
    GetFileVersionInfoSizeA => "GetFileVersionInfoSizeA",
    VerQueryValueA => "VerQueryValueA",
    VerQueryValueW => "VerQueryValueW"
],
"user32.dll" => [
    ChangeDisplaySettingsExW => "ChangeDisplaySettingsExW",
    DisplayConfigGetDeviceInfo => "DisplayConfigGetDeviceInfo",
    EnumDisplayMonitors => "EnumDisplayMonitors",
    GetDisplayConfigBufferSizes => "GetDisplayConfigBufferSizes",
    GetMenu => "GetMenu",
    GetWindowLongW => "GetWindowLongW",
    IsWindow => "IsWindow",
    MonitorFromPoint => "MonitorFromPoint",
    MoveWindow => "MoveWindow",
    OffsetRect => "OffsetRect",
    QueryDisplayConfig => "QueryDisplayConfig",
    SetRect => "SetRect",
    SetWindowLongW => "SetWindowLongW",
    SetWindowPos => "SetWindowPos",
    RegisterClassA => "RegisterClassA",
    RegisterClassW => "RegisterClassW",
    RegisterClassExA => "RegisterClassExA",
    RegisterClassExW => "RegisterClassExW",
    UnregisterClassA => "UnregisterClassA",
    UnregisterClassW => "UnregisterClassW",
    CreateWindowExA => "CreateWindowExA",
    CreateWindowExW => "CreateWindowExW",
    DestroyWindow => "DestroyWindow",
    ShowWindow => "ShowWindow",
    UpdateWindow => "UpdateWindow",
    DefWindowProcA => "DefWindowProcA",
    DefWindowProcW => "DefWindowProcW",
    PeekMessageA => "PeekMessageA",
    PeekMessageW => "PeekMessageW",
    GetMessageA => "GetMessageA",
    GetMessageW => "GetMessageW",
    TranslateMessage => "TranslateMessage",
    DispatchMessageA => "DispatchMessageA",
    DispatchMessageW => "DispatchMessageW",
    PostQuitMessage => "PostQuitMessage",
    PostMessageA => "PostMessageA",
    PostMessageW => "PostMessageW",
    GetClientRect => "GetClientRect",
    GetWindowRect => "GetWindowRect",
    AdjustWindowRect => "AdjustWindowRect",
    AdjustWindowRectEx => "AdjustWindowRectEx",
    SetWindowTextA => "SetWindowTextA",
    SetWindowTextW => "SetWindowTextW",
    GetWindowLongPtrA => "GetWindowLongPtrA",
    GetWindowLongPtrW => "GetWindowLongPtrW",
    SetWindowLongPtrA => "SetWindowLongPtrA",
    SetWindowLongPtrW => "SetWindowLongPtrW",
    GetSystemMetrics => "GetSystemMetrics",
    LoadCursorA => "LoadCursorA",
    LoadCursorW => "LoadCursorW",
    LoadIconA => "LoadIconA",
    LoadIconW => "LoadIconW",
    SetCursor => "SetCursor",
    ShowCursor => "ShowCursor",
    GetCursorPos => "GetCursorPos",
    SetCursorPos => "SetCursorPos",
    ClipCursor => "ClipCursor",
    ClientToScreen => "ClientToScreen",
    ScreenToClient => "ScreenToClient",
    GetForegroundWindow => "GetForegroundWindow",
    GetActiveWindow => "GetActiveWindow",
    GetFocus => "GetFocus",
    SetFocus => "SetFocus",
    SetCapture => "SetCapture",
    ReleaseCapture => "ReleaseCapture",
    GetKeyState => "GetKeyState",
    GetAsyncKeyState => "GetAsyncKeyState",
    RegisterRawInputDevices => "RegisterRawInputDevices",
    GetRawInputData => "GetRawInputData",
    MonitorFromWindow => "MonitorFromWindow",
    GetMonitorInfoA => "GetMonitorInfoA",
    GetMonitorInfoW => "GetMonitorInfoW",
    EnumDisplaySettingsA => "EnumDisplaySettingsA",
    EnumDisplaySettingsW => "EnumDisplaySettingsW",
    MessageBoxA => "MessageBoxA",
    MessageBoxW => "MessageBoxW",
    GetDC => "GetDC",
    ReleaseDC => "ReleaseDC",
    SetProcessDPIAware => "SetProcessDPIAware",
    SetProcessDpiAwarenessContext => "SetProcessDpiAwarenessContext"
],
"gdi32.dll" => [
    CreateCompatibleDC => "CreateCompatibleDC",
    D3DKMTCloseAdapter => "D3DKMTCloseAdapter",
    D3DKMTCreateDCFromMemory => "D3DKMTCreateDCFromMemory",
    D3DKMTCreateDevice => "D3DKMTCreateDevice",
    D3DKMTCreateKeyedMutex2 => "D3DKMTCreateKeyedMutex2",
    D3DKMTDestroyAllocation => "D3DKMTDestroyAllocation",
    D3DKMTDestroyDCFromMemory => "D3DKMTDestroyDCFromMemory",
    D3DKMTDestroyDevice => "D3DKMTDestroyDevice",
    D3DKMTDestroyKeyedMutex => "D3DKMTDestroyKeyedMutex",
    D3DKMTDestroySynchronizationObject => "D3DKMTDestroySynchronizationObject",
    D3DKMTEscape => "D3DKMTEscape",
    D3DKMTOpenAdapterFromLuid => "D3DKMTOpenAdapterFromLuid",
    D3DKMTOpenKeyedMutex => "D3DKMTOpenKeyedMutex",
    D3DKMTOpenResource2 => "D3DKMTOpenResource2",
    D3DKMTOpenResourceFromNtHandle => "D3DKMTOpenResourceFromNtHandle",
    D3DKMTOpenSyncObjectFromNtHandle => "D3DKMTOpenSyncObjectFromNtHandle",
    D3DKMTOpenSynchronizationObject => "D3DKMTOpenSynchronizationObject",
    D3DKMTQueryResourceInfo => "D3DKMTQueryResourceInfo",
    D3DKMTQueryResourceInfoFromNtHandle => "D3DKMTQueryResourceInfoFromNtHandle",
    D3DKMTShareObjects => "D3DKMTShareObjects",
    DeleteDC => "DeleteDC",
    GetDeviceCaps => "GetDeviceCaps",
    GetStockObject => "GetStockObject"
],
"winmm.dll" => [
    TimeGetTime => "timeGetTime",
    TimeBeginPeriod => "timeBeginPeriod",
    TimeEndPeriod => "timeEndPeriod"
],
"advapi32.dll" => [
    AllocateLocallyUniqueId => "AllocateLocallyUniqueId",
    RegNotifyChangeKeyValue => "RegNotifyChangeKeyValue",
    RegOpenKeyA => "RegOpenKeyA",
    RegOpenKeyExA => "RegOpenKeyExA",
    RegOpenKeyExW => "RegOpenKeyExW",
    RegQueryValueExA => "RegQueryValueExA",
    RegQueryValueExW => "RegQueryValueExW",
    RegCloseKey => "RegCloseKey"
],
"vulkan-1.dll" => [
    VkGetInstanceProcAddr => "vkGetInstanceProcAddr",
    VkGetDeviceProcAddr => "vkGetDeviceProcAddr",
    VkCreateInstance => "vkCreateInstance",
    VkEnumerateInstanceExtensionProperties => "vkEnumerateInstanceExtensionProperties",
    VkCreateWin32SurfaceKHR => "vkCreateWin32SurfaceKHR",
    VkGetPhysicalDeviceWin32PresentationSupportKHR => "vkGetPhysicalDeviceWin32PresentationSupportKHR"
]
);
impl Default for TlsTable {
    fn default() -> Self {
        Self::new()
    }
}

pub fn is_crt_dll(dll: &str) -> bool {
    dll.eq_ignore_ascii_case("ucrtbase.dll") || dll.eq_ignore_ascii_case("msvcrt.dll")
        || (dll.get(..15).is_some_and(|p| p.eq_ignore_ascii_case("api-ms-win-crt-"))
            && dll.get(dll.len().saturating_sub(4)..).is_some_and(|p| p.eq_ignore_ascii_case(".dll")))
}

macro_rules! crt_exports {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        #[derive(Debug, Copy, Clone, Eq, PartialEq)]
        pub enum UcrtApi { $($variant),+ }
        impl UcrtApi {
            pub fn lookup(name: &str) -> Option<Self> {
                match name { $($name => Some(Self::$variant),)+ _ => None }
            }
        }
    };
}
crt_exports!(
    MbCurMaxFunc => "___mb_cur_max_func",
    AcrtIobFunc => "__acrt_iob_func",
    IntrinsicSetjmp => "__intrinsic_setjmp",
    StdioCommonVfprintf => "__stdio_common_vfprintf",
    StdioCommonVfwprintf => "__stdio_common_vfwprintf",
    StdioCommonVsprintf => "__stdio_common_vsprintf",
    AlignedFree => "_aligned_free",
    AlignedMalloc => "_aligned_malloc",
    Assert => "_assert",
    Beginthreadex => "_beginthreadex",
    Close => "_close",
    Endthreadex => "_endthreadex",
    Errno => "_errno",
    ExecuteOnexitTable => "_execute_onexit_table",
    Exit => "_exit",
    Fdopen => "_fdopen",
    Fileno => "_fileno",
    Fseeki64 => "_fseeki64",
    Fstat64 => "_fstat64",
    Ftelli64 => "_ftelli64",
    GetOsfhandle => "_get_osfhandle",
    InitializeOnexitTable => "_initialize_onexit_table",
    Initterm => "_initterm",
    InittermE => "_initterm_e",
    LockFile => "_lock_file",
    Lseeki64 => "_lseeki64",
    Open => "_open",
    Read => "_read",
    RegisterOnexitFunction => "_register_onexit_function",
    Setmode => "_setmode",
    Strdup => "_strdup",
    UnlockFile => "_unlock_file",
    Wcsicmp => "_wcsicmp",
    Wfopen => "_wfopen",
    WfopenS => "_wfopen_s",
    Write => "_write",
    Abort => "abort",
    Calloc => "calloc",
    Fclose => "fclose",
    Fflush => "fflush",
    Fgets => "fgets",
    Fmaxf => "fmaxf",
    Fminf => "fminf",
    Fopen => "fopen",
    Fputc => "fputc",
    Fputs => "fputs",
    Fputwc => "fputwc",
    Fread => "fread",
    Free => "free",
    Fseek => "fseek",
    Ftell => "ftell",
    Fwrite => "fwrite",
    Getc => "getc",
    Getenv => "getenv",
    Getwc => "getwc",
    Isalnum => "isalnum",
    Isalpha => "isalpha",
    Isdigit => "isdigit",
    Isprint => "isprint",
    Isspace => "isspace",
    Iswctype => "iswctype",
    Isxdigit => "isxdigit",
    Localeconv => "localeconv",
    Longjmp => "longjmp",
    Lroundf => "lroundf",
    Malloc => "malloc",
    Mbrlen => "mbrlen",
    Mbrtowc => "mbrtowc",
    Mbsrtowcs => "mbsrtowcs",
    Memchr => "memchr",
    Memcmp => "memcmp",
    Memcpy => "memcpy",
    Memmove => "memmove",
    Memset => "memset",
    Powf => "powf",
    Putc => "putc",
    Putwc => "putwc",
    Qsort => "qsort",
    RandS => "rand_s",
    Realloc => "realloc",
    Rewind => "rewind",
    Roundf => "roundf",
    Setlocale => "setlocale",
    Setvbuf => "setvbuf",
    Strchr => "strchr",
    Strcmp => "strcmp",
    Strcoll => "strcoll",
    Strcpy => "strcpy",
    Strerror => "strerror",
    Strftime => "strftime",
    Strlen => "strlen",
    Strncat => "strncat",
    Strncmp => "strncmp",
    Strncpy => "strncpy",
    Strnlen => "strnlen",
    Strrchr => "strrchr",
    Strstr => "strstr",
    Strtol => "strtol",
    Strtoll => "strtoll",
    Strtoul => "strtoul",
    Strtoull => "strtoull",
    Strxfrm => "strxfrm",
    Tolower => "tolower",
    Towlower => "towlower",
    Towupper => "towupper",
    Ungetc => "ungetc",
    Ungetwc => "ungetwc",
    Wcrtomb => "wcrtomb",
    Wcscmp => "wcscmp",
    Wcscoll => "wcscoll",
    Wcsftime => "wcsftime",
    Wcslen => "wcslen",
    Wcsnlen => "wcsnlen",
    Wcsxfrm => "wcsxfrm",
    Wctype => "wctype",
);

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
