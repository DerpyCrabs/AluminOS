//! Pure POSIX path normalization, AT_FDCWD resolution, /native/linux rootfs
//! overlay mapping, and virtual /proc /dev /sys classification.

use crate::levm_ffi;
use alloc::string::String;

pub const LINUX_ROOTFS_PREFIX: &str = "/native/linux";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VirtualPath {
    DevNull,
    DevZero,
    DevUrandom,
    DevTty,
    ProcSelfExe,
    ProcSelfMaps,
    ProcSelfStat,
    ProcSelfStatus,
    ProcSelfCmdline,
    ProcSelfLimits,
    ProcSelfFd(i32),
    ProcCpuinfo,
    ProcMeminfo,
    ProcStat,
    ProcUptime,
    ProcSysVmOvercommitMemory,
    ProcSysVmMaxMapCount,
    SysCpuDir,
    SysCpuOnline,
    SysCpuPossible,
    SysCpuPresent,
    SysCpuItemDir(u32),
    SysCpuTopologyDir(u32),
    SysCpuTopologyCoreId(u32),
    SysCpuTopologyPackageId(u32),
    SysCpuTopologyThreadSiblings(u32),
    SysCpuTopologyCoreSiblings(u32),
    EtcResolvConf,
    EtcNsswitchConf,
    EtcHosts,
}

/// Normalize a POSIX path (collapsing `//`, `.`, and `..` without escaping `/`).
pub fn normalize_posix_path(base_dir: &str, raw: &str) -> String {
    levm_ffi::resolve(base_dir, raw)
}

/// Classify well-known Linux virtual filesystem paths (`/dev/*`, `/proc/*`, `/sys/*`).
pub fn classify_virtual_path(norm: &str) -> Option<VirtualPath> {
    let path = levm_ffi::classify(norm);
    Some(match path.kind {
        1 => VirtualPath::DevNull,
        2 => VirtualPath::DevZero,
        3 => VirtualPath::DevUrandom,
        4 => VirtualPath::DevTty,
        5 => VirtualPath::ProcSelfExe,
        6 => VirtualPath::ProcSelfMaps,
        7 => VirtualPath::ProcSelfStat,
        8 => VirtualPath::ProcSelfStatus,
        9 => VirtualPath::ProcSelfCmdline,
        10 => VirtualPath::ProcSelfLimits,
        11 => VirtualPath::ProcSelfFd(i32::try_from(path.value).ok()?),
        12 => VirtualPath::ProcCpuinfo,
        13 => VirtualPath::ProcMeminfo,
        14 => VirtualPath::ProcStat,
        15 => VirtualPath::ProcUptime,
        16 => VirtualPath::ProcSysVmOvercommitMemory,
        17 => VirtualPath::ProcSysVmMaxMapCount,
        18 => VirtualPath::SysCpuDir,
        19 => VirtualPath::SysCpuOnline,
        20 => VirtualPath::SysCpuPossible,
        21 => VirtualPath::SysCpuPresent,
        22 => VirtualPath::SysCpuItemDir(u32::try_from(path.value).ok()?),
        23 => VirtualPath::SysCpuTopologyDir(u32::try_from(path.value).ok()?),
        24 => VirtualPath::SysCpuTopologyCoreId(u32::try_from(path.value).ok()?),
        25 => VirtualPath::SysCpuTopologyPackageId(u32::try_from(path.value).ok()?),
        26 => VirtualPath::SysCpuTopologyThreadSiblings(u32::try_from(path.value).ok()?),
        27 => VirtualPath::SysCpuTopologyCoreSiblings(u32::try_from(path.value).ok()?),
        28 => VirtualPath::EtcResolvConf,
        29 => VirtualPath::EtcNsswitchConf,
        30 => VirtualPath::EtcHosts,
        _ => return None,
    })
}

/// Redirect `/tmp`, `/var/tmp`, and `/usr/tmp` directly onto `/native/linux/tmp`
/// so temporary file creation, stats, and unlinks always land in the writable
/// Linux staging directory.
pub fn redirect_tmp_path(norm: &str) -> Option<String> {
    levm_ffi::rewrite(norm, false)
}

/// Return an optional fallback path under `/native/linux` for standard Linux
/// system library/config/binary prefixes (`/lib64`, `/lib`, `/usr/lib`, `/etc`, `/bin`, `/usr/bin`).
pub fn overlay_fallback(norm: &str) -> Option<String> {
    levm_ffi::rewrite(norm, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_relative_and_dotdot() {
        assert_eq!(normalize_posix_path("/work/app", "src/../lib//a.rs"), "/work/app/lib/a.rs");
        assert_eq!(normalize_posix_path("/work", "/usr/lib/../lib64/ld.so"), "/usr/lib64/ld.so");
        assert_eq!(normalize_posix_path("/", "../../.."), "/");
    }

    #[test]
    fn virtual_path_numeric_limits() {
        assert_eq!(
            classify_virtual_path("/proc/self/fd/-2147483648"),
            Some(VirtualPath::ProcSelfFd(i32::MIN))
        );
        assert_eq!(classify_virtual_path("/dev/fd/2147483648"), None);
        assert_eq!(
            classify_virtual_path("/sys/devices/system/cpu/cpu4294967295/topology/core_siblings_list"),
            Some(VirtualPath::SysCpuTopologyCoreSiblings(u32::MAX))
        );
        assert_eq!(classify_virtual_path("/sys/devices/system/cpu/cpu4294967296"), None);
    }

    #[test]
    fn overlay_and_virtual_paths() {
        assert_eq!(
            overlay_fallback("/lib64/ld-linux-x86-64.so.2").as_deref(),
            Some("/native/linux/lib64/ld-linux-x86-64.so.2")
        );
        assert_eq!(
            overlay_fallback("/usr/lib/libc.so.6").as_deref(),
            Some("/native/linux/usr/lib/libc.so.6")
        );
        assert_eq!(overlay_fallback("/native/linux/bin/rg"), None);
        assert_eq!(overlay_fallback("/native/win64/apps/bench/corpus"), None);
        assert_eq!(classify_virtual_path("/proc/self/exe"), Some(VirtualPath::ProcSelfExe));
        assert_eq!(
            classify_virtual_path("/proc/sys/vm/overcommit_memory"),
            Some(VirtualPath::ProcSysVmOvercommitMemory)
        );
        assert_eq!(
            classify_virtual_path("/proc/sys/vm/max_map_count"),
            Some(VirtualPath::ProcSysVmMaxMapCount)
        );
        assert_eq!(classify_virtual_path("/dev/fd/2"), Some(VirtualPath::ProcSelfFd(2)));
        assert_eq!(classify_virtual_path("/sys/devices/system/cpu"), Some(VirtualPath::SysCpuDir));
        assert_eq!(classify_virtual_path("/sys/devices/system/cpu/cpu5"), Some(VirtualPath::SysCpuItemDir(5)));
        assert_eq!(
            classify_virtual_path("/sys/devices/system/cpu/cpu5/topology/core_id"),
            Some(VirtualPath::SysCpuTopologyCoreId(5))
        );
        assert_eq!(redirect_tmp_path("/tmp").as_deref(), Some("/native/linux/tmp"));
        assert_eq!(redirect_tmp_path("/var/tmp/etilqs_1").as_deref(), Some("/native/linux/tmp/etilqs_1"));
        assert_eq!(redirect_tmp_path("/native/linux/tmp/a"), None);
    }
}
