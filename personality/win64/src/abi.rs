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
macro_rules! apis {
    ($($legacy:ident),* ; $($rtl:ident),* ; $($kernel:ident),*) => {
        #[derive(Debug, Copy, Clone, Eq, PartialEq)]
        pub enum Win32Api { $($legacy,)* $($rtl,)* $($kernel,)* BCryptGenRandom }
        impl Win32Api {
            pub fn lookup(dll: &str, name: &str) -> Option<Self> {
                let core = dll.eq_ignore_ascii_case("kernel32.dll")
                    || dll.eq_ignore_ascii_case("kernelbase.dll")
                    || (dll.get(..16).is_some_and(|s| s.eq_ignore_ascii_case("api-ms-win-core-"))
                        && dll.get(dll.len().saturating_sub(4)..).is_some_and(|s| s.eq_ignore_ascii_case(".dll")));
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
RtlCaptureContext,RtlLookupFunctionEntry,RtlVirtualUnwind;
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
GetTickCount64
);
impl Default for TlsTable {
    fn default() -> Self {
        Self::new()
    }
}
