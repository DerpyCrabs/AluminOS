use aluminos_win64::{
    abi::{UcrtApi, Win32Api, is_crt_dll},
    loader::LoadedImagePlan,
    pe::*,
    printf::format_win64_printf,
};

// Unique DLL/name pairs from the four x64 release binaries' PE import tables.
#[test]
fn release_imports_resolve() {
    let imports = [
        (
            "advapi32.dll",
            "AllocateLocallyUniqueId
RegCloseKey
RegNotifyChangeKeyValue
RegOpenKeyA
RegOpenKeyExA
RegQueryValueExA
RegQueryValueExW",
        ),
        (
            "api-ms-win-core-path-l1-1-0.dll",
            "PathCchCombineEx
PathCchRemoveFileSpec",
        ),
        (
            "api-ms-win-crt-convert-l1-1-0.dll",
            "mbrtowc
mbsrtowcs
strtol
strtoll
strtoul
strtoull
wcrtomb",
        ),
        ("api-ms-win-crt-environment-l1-1-0.dll", "getenv"),
        (
            "api-ms-win-crt-filesystem-l1-1-0.dll",
            "_fstat64
_lock_file
_unlock_file",
        ),
        (
            "api-ms-win-crt-heap-l1-1-0.dll",
            "_aligned_free
_aligned_malloc
calloc
free
malloc
realloc",
        ),
        (
            "api-ms-win-crt-locale-l1-1-0.dll",
            "___mb_cur_max_func
localeconv
setlocale",
        ),
        (
            "api-ms-win-crt-math-l1-1-0.dll",
            "_fdopen
fmaxf
fminf
lroundf
powf
roundf",
        ),
        (
            "api-ms-win-crt-private-l1-1-0.dll",
            "__intrinsic_setjmp
longjmp
memchr
memcmp
memcpy
memmove
strchr
strrchr
strstr",
        ),
        (
            "api-ms-win-crt-runtime-l1-1-0.dll",
            "_assert
_beginthreadex
_endthreadex
_errno
_execute_onexit_table
_exit
_initialize_onexit_table
_initterm
_initterm_e
_register_onexit_function
abort
strerror",
        ),
        (
            "api-ms-win-crt-stdio-l1-1-0.dll",
            "__acrt_iob_func
__stdio_common_vfprintf
__stdio_common_vfwprintf
__stdio_common_vsprintf
_close
_fileno
_fseeki64
_ftelli64
_get_osfhandle
_lseeki64
_open
_read
_setmode
_wfopen
_wfopen_s
_write
fclose
fflush
fgets
fopen
fputc
fputs
fputwc
fread
fseek
ftell
fwrite
getc
getwc
putc
putwc
rewind
setvbuf
ungetc
ungetwc",
        ),
        (
            "api-ms-win-crt-string-l1-1-0.dll",
            "_strdup
_wcsicmp
isalnum
isalpha
isdigit
isprint
isspace
iswctype
isxdigit
mbrlen
memset
strcmp
strcoll
strcpy
strlen
strncat
strncmp
strncpy
strnlen
strxfrm
tolower
towlower
towupper
wcscmp
wcscoll
wcslen
wcsnlen
wcsxfrm
wctype",
        ),
        (
            "api-ms-win-crt-time-l1-1-0.dll",
            "strftime
wcsftime",
        ),
        (
            "api-ms-win-crt-utility-l1-1-0.dll",
            "qsort
rand_s",
        ),
        (
            "gdi32.dll",
            "CreateCompatibleDC
D3DKMTCloseAdapter
D3DKMTCreateDCFromMemory
D3DKMTCreateDevice
D3DKMTCreateKeyedMutex2
D3DKMTDestroyAllocation
D3DKMTDestroyDCFromMemory
D3DKMTDestroyDevice
D3DKMTDestroyKeyedMutex
D3DKMTDestroySynchronizationObject
D3DKMTEscape
D3DKMTOpenAdapterFromLuid
D3DKMTOpenKeyedMutex
D3DKMTOpenResource2
D3DKMTOpenResourceFromNtHandle
D3DKMTOpenSyncObjectFromNtHandle
D3DKMTOpenSynchronizationObject
D3DKMTQueryResourceInfo
D3DKMTQueryResourceInfoFromNtHandle
D3DKMTShareObjects
DeleteDC",
        ),
        (
            "kernel32.dll",
            "AcquireSRWLockExclusive
AcquireSRWLockShared
CloseHandle
CreateDirectoryW
CreateEventA
CreateFileA
CreateFileMappingA
CreateFileW
CreateSemaphoreA
CreateThread
DeleteCriticalSection
DeleteFileA
DeleteFileW
DeviceIoControl
DuplicateHandle
EnterCriticalSection
FindResourceW
FlushFileBuffers
FormatMessageA
FreeLibrary
FreeLibraryAndExitThread
GetCurrentProcess
GetCurrentProcessId
GetCurrentThread
GetCurrentThreadId
GetEnvironmentVariableA
GetEnvironmentVariableW
GetFileAttributesW
GetFileSize
GetFileSizeEx
GetLastError
GetModuleFileNameA
GetModuleFileNameW
GetModuleHandleA
GetModuleHandleExA
GetModuleHandleW
GetProcAddress
GetProcessAffinityMask
GetSystemDirectoryA
GetSystemInfo
GetSystemTimeAsFileTime
GetTempFileNameW
GetTempPathW
GetThreadContext
GetThreadPriority
GetTickCount
GetTickCount64
InitOnceExecuteOnce
InitializeConditionVariable
InitializeCriticalSection
InitializeSRWLock
LeaveCriticalSection
LoadLibraryA
LoadLibraryExW
LoadResource
LocalFree
LockResource
MapViewOfFile
MoveFileA
OpenProcess
OutputDebugStringA
ProcessIdToSessionId
QueryFullProcessImageNameW
QueryPerformanceCounter
QueryPerformanceFrequency
RaiseException
ReadFile
ReleaseSRWLockExclusive
ReleaseSRWLockShared
ReleaseSemaphore
ReplaceFileA
ResetEvent
ResumeThread
RtlCaptureContext
RtlLookupFunctionEntry
RtlUnwindEx
RtlVirtualUnwind
SetEnvironmentVariableA
SetEvent
SetFilePointerEx
SetLastError
SetProcessAffinityMask
SetThreadContext
SetThreadPriority
Sleep
SleepConditionVariableSRW
SuspendThread
SwitchToThread
TlsAlloc
TlsGetValue
TlsSetValue
TryEnterCriticalSection
UnmapViewOfFile
VirtualAlloc
VirtualFree
VirtualProtect
VirtualQuery
WaitForMultipleObjects
WaitForSingleObject
WaitForSingleObjectEx
WakeAllConditionVariable
WakeConditionVariable
WriteFile",
        ),
        (
            "setupapi.dll",
            "SetupDiEnumDeviceInterfaces
SetupDiGetClassDevsW
SetupDiGetDeviceInterfaceDetailW
SetupDiOpenDevRegKey",
        ),
        (
            "user32.dll",
            "AdjustWindowRectEx
ChangeDisplaySettingsExW
CreateWindowExW
DefWindowProcW
DestroyWindow
DisplayConfigGetDeviceInfo
EnumDisplayMonitors
EnumDisplaySettingsW
GetClientRect
GetDisplayConfigBufferSizes
GetForegroundWindow
GetMenu
GetMonitorInfoW
GetWindowLongPtrA
GetWindowLongW
GetWindowRect
IsWindow
MonitorFromPoint
MoveWindow
OffsetRect
QueryDisplayConfig
RegisterClassExW
SetRect
SetWindowLongW
SetWindowPos",
        ),
        (
            "version.dll",
            "GetFileVersionInfoA
GetFileVersionInfoSizeA
VerQueryValueA
VerQueryValueW",
        ),
    ];
    let mut count = 0;
    for (dll, names) in imports {
        for name in names.split_whitespace() {
            assert!(
                if is_crt_dll(dll) {
                    UcrtApi::lookup(name).is_some()
                } else {
                    Win32Api::lookup(dll, name).is_some()
                },
                "{dll}!{name}"
            );
            count += 1;
        }
    }
    assert_eq!(count, 281);
}

#[test]
fn dll_aliases() {
    for dll in [
        "UcRtBaSe.DlL",
        "MSVCRT.DLL",
        "API-MS-WIN-CRT-stdio-l1-1-0.DLL",
    ] {
        assert!(is_crt_dll(dll));
    }
    assert!(!is_crt_dll("api-ms-win-crt-test.dll.bak"));
    for name in [
        "CreateFileMappingW",
        "FormatMessageW",
        "GetModuleHandleExW",
        "GetSystemDirectoryW",
        "MoveFileW",
    ] {
        assert!(Win32Api::lookup("kernel32.dll", name).is_some());
    }
    assert_eq!(
        Win32Api::lookup("NTDLL.DLL", "RtlUnwindEx"),
        Some(Win32Api::RtlUnwindEx)
    );
    assert_eq!(
        Win32Api::lookup("KernelBase.dll", "PathCchCombineEx"),
        Some(Win32Api::PathCchCombineEx)
    );
}

#[test]
fn printf_slots() {
    let args = [
        u32::MAX as u64,
        u32::MAX as u64,
        42,
        42,
        1,
        3,
        1,
        2,
        1.125f64.to_bits(),
    ];
    let text = format_win64_printf(
        "%d %u %08x %p %s %.*s %ls %.2f %%",
        &args,
        &mut |p, n| {
            assert_eq!(p, 1);
            "hello"[..n.min(5)].into()
        },
        &mut |p, _| {
            assert_eq!(p, 2);
            "wide".into()
        },
    );
    assert_eq!(
        text,
        "-1 4294967295 0000002a 000000000000002A hello hel wide 1.12 %"
    );
    assert_eq!(
        format_win64_printf(
            "%#08x|%*hhd|%+.0e|%.3g|%#o|%I64u",
            &[
                42,
                (-4i32) as u64,
                255,
                1f64.to_bits(),
                999.9f64.to_bits(),
                8,
                u64::MAX
            ],
            &mut |_, _| unreachable!(),
            &mut |_, _| unreachable!()
        ),
        "0x00002a|-1  |+1e+00|1e+03|010|18446744073709551615"
    );
}

fn dll_fixture() -> Vec<u8> {
    let mut b = vec![0; 1024];
    b[..2].copy_from_slice(b"MZ");
    b[128..132].copy_from_slice(b"PE\0\0");
    for (at, v) in [
        (132, 0x8664u16),
        (134, 1),
        (148, 240),
        (150, 0x2000),
        (152, 0x20b),
    ] {
        b[at..at + 2].copy_from_slice(&v.to_le_bytes());
    }
    let opt = 152;
    b[opt + 24..opt + 32].copy_from_slice(&0x180000000u64.to_le_bytes());
    let section = opt + 240;
    let raw = 512;
    for (at, v) in [
        (60, 128u32),
        (opt + 32, 4096),
        (opt + 56, 8192),
        (opt + 60, 512),
        (opt + 108, 16),
        (opt + 112, 4096),
        (opt + 116, 128),
        (section + 8, 512),
        (section + 12, 4096),
        (section + 16, 512),
        (section + 20, 512),
        (raw + 12, 4192),
        (raw + 16, 7),
        (raw + 20, 3),
        (raw + 24, 1),
        (raw + 28, 4136),
        (raw + 32, 4148),
        (raw + 36, 4152),
        (raw + 40, 4352),
        (raw + 44, 4356),
        (raw + 48, 4160),
        (raw + 52, 4176),
    ] {
        b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    b[raw + 64..raw + 79].copy_from_slice(b"KERNEL32.Sleep\0");
    b[raw + 80..raw + 86].copy_from_slice(b"Named\0");
    b[raw + 96..raw + 104].copy_from_slice(b"lib.dll\0");
    b
}
#[test]
fn export_directory_and_entryless_dll() {
    let b = dll_fixture();
    let pe = PeImage::parse(&b).unwrap();
    let plan = LoadedImagePlan::prepare(&pe, pe.image_base, &mut |_, _| None).unwrap();
    assert!(plan.is_dll);
    assert_eq!(plan.entry_va, 0);
    let exports = plan.exports.unwrap();
    assert_eq!((&*exports.dll_name, exports.ordinal_base), ("lib.dll", 7));
    assert_eq!(
        exports.find_by_name("Named"),
        Some(&ExportTarget::Rva(4352))
    );
    assert_eq!(exports.find_by_ordinal(8), Some(&ExportTarget::Rva(4356)));
    assert_eq!(
        exports.find_by_ordinal(9),
        Some(&ExportTarget::Forwarder("KERNEL32.Sleep".into()))
    );
}

#[test]
fn dependencies_available_before_iat_resolution() {
    let mut bytes = dll_fixture();
    let raw = 512;
    for (offset, value) in [
        (152 + 120, 0x1100u32),
        (152 + 124, 40),
        (raw + 256 + 12, 0x1140),
        (raw + 256 + 16, 0x1150),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    bytes[raw + 320..raw + 330].copy_from_slice(b"other.dll\0");
    bytes[raw + 336..raw + 344].copy_from_slice(&((1u64 << 63) | 8).to_le_bytes());
    let pe = PeImage::parse(&bytes).unwrap();
    assert_eq!(pe.imported_dll_names(), ["other.dll"]);
    let plan = LoadedImagePlan::prepare(&pe, pe.image_base, &mut |dll, symbol| {
        assert_eq!((dll, symbol), ("other.dll", ImportSymbol::Ordinal(8)));
        Some(0x1234)
    })
    .unwrap();
    assert_eq!(&plan.image[0x1150..0x1158], &0x1234u64.to_le_bytes());
}
