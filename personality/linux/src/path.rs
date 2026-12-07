//! Pure POSIX path normalization, AT_FDCWD resolution, /native/linux rootfs
//! overlay mapping, and virtual /proc /dev /sys classification.

use alloc::{string::String, vec::Vec};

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
    fn push_segment<'a>(parts: &mut Vec<&'a str>, seg: &'a str) {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let mut parts: Vec<&str> = Vec::new();
    if !raw.starts_with('/') {
        for seg in base_dir.split('/') {
            push_segment(&mut parts, seg);
        }
    }
    for seg in raw.split('/') {
        push_segment(&mut parts, seg);
    }
    if parts.is_empty() {
        return String::from("/");
    }
    let mut out = String::with_capacity(raw.len() + base_dir.len() + 2);
    for seg in parts {
        out.push('/');
        out.push_str(seg);
    }
    out
}

/// Classify well-known Linux virtual filesystem paths (`/dev/*`, `/proc/*`, `/sys/*`).
pub fn classify_virtual_path(norm: &str) -> Option<VirtualPath> {
    match norm {
        "/dev/null" => Some(VirtualPath::DevNull),
        "/dev/zero" => Some(VirtualPath::DevZero),
        "/dev/urandom" | "/dev/random" => Some(VirtualPath::DevUrandom),
        "/dev/tty" | "/dev/console" => Some(VirtualPath::DevTty),
        "/proc/self/exe" => Some(VirtualPath::ProcSelfExe),
        "/proc/self/maps" => Some(VirtualPath::ProcSelfMaps),
        "/proc/self/stat" => Some(VirtualPath::ProcSelfStat),
        "/proc/self/status" => Some(VirtualPath::ProcSelfStatus),
        "/proc/self/cmdline" => Some(VirtualPath::ProcSelfCmdline),
        "/proc/self/limits" => Some(VirtualPath::ProcSelfLimits),
        "/proc/cpuinfo" => Some(VirtualPath::ProcCpuinfo),
        "/proc/meminfo" => Some(VirtualPath::ProcMeminfo),
        "/proc/stat" => Some(VirtualPath::ProcStat),
        "/proc/uptime" => Some(VirtualPath::ProcUptime),
        "/proc/sys/vm/overcommit_memory" => Some(VirtualPath::ProcSysVmOvercommitMemory),
        "/proc/sys/vm/max_map_count" => Some(VirtualPath::ProcSysVmMaxMapCount),
        "/sys/devices/system/cpu" => Some(VirtualPath::SysCpuDir),
        "/sys/devices/system/cpu/online" => Some(VirtualPath::SysCpuOnline),
        "/sys/devices/system/cpu/possible" => Some(VirtualPath::SysCpuPossible),
        "/sys/devices/system/cpu/present" => Some(VirtualPath::SysCpuPresent),
        "/etc/resolv.conf" => Some(VirtualPath::EtcResolvConf),
        "/etc/nsswitch.conf" => Some(VirtualPath::EtcNsswitchConf),
        "/etc/hosts" => Some(VirtualPath::EtcHosts),
        _ => {
            if let Some(rest) = norm.strip_prefix("/sys/devices/system/cpu/cpu") {
                let mut parts = rest.split('/');
                if let Some(cpu_str) = parts.next() {
                    if !cpu_str.is_empty() && cpu_str.bytes().all(|b| b.is_ascii_digit()) {
                        if let Ok(cpu) = cpu_str.parse::<u32>() {
                            match (parts.next(), parts.next(), parts.next()) {
                                (None, _, _) => return Some(VirtualPath::SysCpuItemDir(cpu)),
                                (Some("topology"), None, _) => {
                                    return Some(VirtualPath::SysCpuTopologyDir(cpu));
                                }
                                (Some("topology"), Some("core_id"), None) => {
                                    return Some(VirtualPath::SysCpuTopologyCoreId(cpu));
                                }
                                (Some("topology"), Some("physical_package_id"), None) => {
                                    return Some(VirtualPath::SysCpuTopologyPackageId(cpu));
                                }
                                (Some("topology"), Some("thread_siblings_list"), None) => {
                                    return Some(VirtualPath::SysCpuTopologyThreadSiblings(cpu));
                                }
                                (Some("topology"), Some("core_siblings_list"), None) => {
                                    return Some(VirtualPath::SysCpuTopologyCoreSiblings(cpu));
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            if let Some(rest) = norm.strip_prefix("/proc/self/fd/") {
                if let Ok(fd) = rest.parse::<i32>() {
                    return Some(VirtualPath::ProcSelfFd(fd));
                }
            }
            if let Some(rest) = norm.strip_prefix("/dev/fd/") {
                if let Ok(fd) = rest.parse::<i32>() {
                    return Some(VirtualPath::ProcSelfFd(fd));
                }
            }
            None
        }
    }
}

/// Redirect `/tmp`, `/var/tmp`, and `/usr/tmp` directly onto `/native/linux/tmp`
/// so temporary file creation, stats, and unlinks always land in the writable
/// Linux staging directory.
pub fn redirect_tmp_path(norm: &str) -> Option<String> {
    for prefix in ["/tmp", "/var/tmp", "/usr/tmp"] {
        if norm == prefix {
            return Some(String::from("/native/linux/tmp"));
        }
        if let Some(rest) = norm.strip_prefix(prefix) {
            if rest.starts_with('/') {
                let mut out = String::with_capacity("/native/linux/tmp".len() + rest.len());
                out.push_str("/native/linux/tmp");
                out.push_str(rest);
                return Some(out);
            }
        }
    }
    None
}

/// Return an optional fallback path under `/native/linux` for standard Linux
/// system library/config/binary prefixes (`/lib64`, `/lib`, `/usr/lib`, `/etc`, `/bin`, `/usr/bin`).
pub fn overlay_fallback(norm: &str) -> Option<String> {
    if norm.starts_with(LINUX_ROOTFS_PREFIX) {
        return None;
    }
    const PREFIXES: &[&str] = &[
        "/lib64",
        "/lib",
        "/usr/lib64",
        "/usr/lib",
        "/etc",
        "/bin",
        "/usr/bin",
        "/usr/share",
    ];
    for p in PREFIXES {
        if norm == *p || norm.starts_with(p) && norm.as_bytes().get(p.len()) == Some(&b'/') {
            let mut out = String::with_capacity(LINUX_ROOTFS_PREFIX.len() + norm.len());
            out.push_str(LINUX_ROOTFS_PREFIX);
            out.push_str(norm);
            return Some(out);
        }
    }
    None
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
