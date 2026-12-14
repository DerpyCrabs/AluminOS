//! Local service registry and Win64 SCM wire layouts. The owning crate is no_std.
//! Running indicates a modeled service state, without launching a host process.
#![forbid(unsafe_code)]

extern crate alloc;
use alloc::{collections::BTreeMap, string::String, vec, vec::Vec};
use core::mem::{offset_of, size_of};

pub const ERROR_INVALID_HANDLE: u32 = 6;
pub const ERROR_INVALID_PARAMETER: u32 = 87;
pub const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
pub const ERROR_INVALID_LEVEL: u32 = 124;
pub const ERROR_INVALID_SERVICE_CONTROL: u32 = 1052;
pub const ERROR_SERVICE_ALREADY_RUNNING: u32 = 1056;
pub const ERROR_SERVICE_DOES_NOT_EXIST: u32 = 1060;
pub const ERROR_SERVICE_NOT_ACTIVE: u32 = 1062;
pub const SERVICE_STOPPED: u32 = 1;
pub const SERVICE_RUNNING: u32 = 4;
pub const SERVICE_CONTROL_STOP: u32 = 1;
pub const SERVICE_CONTROL_INTERROGATE: u32 = 4;
pub const SERVICE_WIN32_OWN_PROCESS: u32 = 0x10;
pub const SERVICE_DEMAND_START: u32 = 3;
pub const SERVICE_ERROR_NORMAL: u32 = 1;
pub const SERVICE_ACCEPT_STOP: u32 = 1;
pub const STEAM_SERVICE: &str = "Steam Client Service";

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServiceStatus {
    pub service_type: u32,
    pub current_state: u32,
    pub controls_accepted: u32,
    pub win32_exit_code: u32,
    pub service_specific_exit_code: u32,
    pub check_point: u32,
    pub wait_hint: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServiceStatusProcess {
    pub status: ServiceStatus,
    pub process_id: u32,
    pub service_flags: u32,
}

#[repr(C)]
pub struct QueryServiceConfigW {
    pub service_type: u32,
    pub start_type: u32,
    pub error_control: u32,
    _pad0: u32,
    pub binary_path_name: u64,
    pub load_order_group: u64,
    pub tag_id: u32,
    _pad1: u32,
    pub dependencies: u64,
    pub service_start_name: u64,
    pub display_name: u64,
}

const _: () = {
    assert!(size_of::<ServiceStatus>() == 28);
    assert!(offset_of!(ServiceStatus, service_type) == 0);
    assert!(offset_of!(ServiceStatus, current_state) == 4);
    assert!(offset_of!(ServiceStatus, controls_accepted) == 8);
    assert!(offset_of!(ServiceStatus, win32_exit_code) == 12);
    assert!(offset_of!(ServiceStatus, service_specific_exit_code) == 16);
    assert!(offset_of!(ServiceStatus, check_point) == 20);
    assert!(offset_of!(ServiceStatus, wait_hint) == 24);
    assert!(size_of::<ServiceStatusProcess>() == 36);
    assert!(offset_of!(ServiceStatusProcess, status) == 0);
    assert!(offset_of!(ServiceStatusProcess, process_id) == 28);
    assert!(offset_of!(ServiceStatusProcess, service_flags) == 32);
    assert!(size_of::<QueryServiceConfigW>() == 64);
    assert!(offset_of!(QueryServiceConfigW, service_type) == 0);
    assert!(offset_of!(QueryServiceConfigW, start_type) == 4);
    assert!(offset_of!(QueryServiceConfigW, error_control) == 8);
    assert!(offset_of!(QueryServiceConfigW, binary_path_name) == 16);
    assert!(offset_of!(QueryServiceConfigW, load_order_group) == 24);
    assert!(offset_of!(QueryServiceConfigW, tag_id) == 32);
    assert!(offset_of!(QueryServiceConfigW, dependencies) == 40);
    assert!(offset_of!(QueryServiceConfigW, service_start_name) == 48);
    assert!(offset_of!(QueryServiceConfigW, display_name) == 56);
};

pub struct Service {
    binary_path: String,
    display_name: String,
    running: bool,
}

impl Service {
    fn status(&self) -> ServiceStatus {
        ServiceStatus {
            service_type: SERVICE_WIN32_OWN_PROCESS,
            current_state: if self.running {
                SERVICE_RUNNING
            } else {
                SERVICE_STOPPED
            },
            controls_accepted: if self.running { SERVICE_ACCEPT_STOP } else { 0 },
            ..ServiceStatus::default()
        }
    }
}

/// Errors contain (GetLastError, pcbBytesNeeded). Pointers refer to guest memory.
pub fn encode_query_service_config_w(
    service: &Service,
    base_addr: u64,
    buf_size: u32,
) -> Result<Vec<u8>, (u32, u32)> {
    let strings = [
        (
            offset_of!(QueryServiceConfigW, binary_path_name),
            service.binary_path.as_str(),
        ),
        (
            offset_of!(QueryServiceConfigW, service_start_name),
            "LocalSystem",
        ),
        (
            offset_of!(QueryServiceConfigW, display_name),
            service.display_name.as_str(),
        ),
    ];
    let header = size_of::<QueryServiceConfigW>();
    let bytes = header
        + strings
            .iter()
            .map(|(_, s)| 2 * (s.encode_utf16().count() + 1))
            .sum::<usize>();
    let needed = u32::try_from(bytes).map_err(|_| (ERROR_INVALID_PARAMETER, 0))?;
    if buf_size < needed {
        return Err((ERROR_INSUFFICIENT_BUFFER, needed));
    }
    if base_addr == 0 || base_addr.checked_add(bytes as u64 - 1).is_none() {
        return Err((ERROR_INVALID_PARAMETER, 0));
    }
    let mut out = vec![0; header];
    out.reserve(bytes - header);
    out[..4].copy_from_slice(&SERVICE_WIN32_OWN_PROCESS.to_le_bytes());
    out[4..8].copy_from_slice(&SERVICE_DEMAND_START.to_le_bytes());
    out[8..12].copy_from_slice(&SERVICE_ERROR_NORMAL.to_le_bytes());
    for (field, text) in strings {
        let ptr = base_addr + out.len() as u64;
        out[field..field + 8].copy_from_slice(&ptr.to_le_bytes());
        for unit in text.encode_utf16().chain([0]) {
            out.extend_from_slice(&unit.to_le_bytes());
        }
    }
    Ok(out)
}

enum Handle {
    Manager,
    Service(String),
}

pub struct ScmState {
    next: u64,
    handles: BTreeMap<u64, Handle>,
    services: BTreeMap<String, Service>,
}

impl Default for ScmState {
    fn default() -> Self {
        Self::new()
    }
}

impl ScmState {
    pub fn new() -> Self {
        let steam = Service {
            binary_path: r"C:\Program Files (x86)\Common Files\Steam\SteamService.exe".into(),
            display_name: STEAM_SERVICE.into(),
            running: false,
        };
        Self {
            next: 0x5700_0001,
            handles: BTreeMap::new(),
            services: BTreeMap::from([(STEAM_SERVICE.to_ascii_lowercase(), steam)]),
        }
    }

    fn allocate(&mut self, value: Handle) -> u64 {
        let handle = self.next;
        self.next += 1;
        self.handles.insert(handle, value);
        handle
    }

    pub fn open_sc_manager(&mut self) -> u64 {
        self.allocate(Handle::Manager)
    }

    pub fn open_service(&mut self, manager: u64, name: &str) -> Result<u64, u32> {
        if !matches!(self.handles.get(&manager), Some(Handle::Manager)) {
            return Err(ERROR_INVALID_HANDLE);
        }
        let key = name.to_ascii_lowercase();
        if !self.services.contains_key(&key) {
            return Err(ERROR_SERVICE_DOES_NOT_EXIST);
        }
        Ok(self.allocate(Handle::Service(key)))
    }

    pub fn close_service_handle(&mut self, handle: u64) -> Result<(), u32> {
        self.handles
            .remove(&handle)
            .map(|_| ())
            .ok_or(ERROR_INVALID_HANDLE)
    }

    fn key(&self, handle: u64) -> Result<&str, u32> {
        match self.handles.get(&handle) {
            Some(Handle::Service(key)) => Ok(key),
            _ => Err(ERROR_INVALID_HANDLE),
        }
    }

    pub fn service(&self, handle: u64) -> Result<&Service, u32> {
        self.services
            .get(self.key(handle)?)
            .ok_or(ERROR_INVALID_HANDLE)
    }

    fn service_mut(&mut self, handle: u64) -> Result<&mut Service, u32> {
        let Some(Handle::Service(key)) = self.handles.get(&handle) else {
            return Err(ERROR_INVALID_HANDLE);
        };
        self.services.get_mut(key).ok_or(ERROR_INVALID_HANDLE)
    }

    pub fn set_binary_path(&mut self, handle: u64, path: &str) -> Result<(), u32> {
        let service = self.service_mut(handle)?;
        if path.contains('\0') || path.is_empty() {
            return Err(ERROR_INVALID_PARAMETER);
        }
        service.binary_path = path.into();
        Ok(())
    }

    pub fn set_running(&mut self, handle: u64, running: bool) -> Result<(), u32> {
        self.service_mut(handle)?.running = running;
        Ok(())
    }

    pub fn query_service_status(&self, handle: u64) -> Result<ServiceStatus, u32> {
        Ok(self.service(handle)?.status())
    }

    pub fn query_service_status_ex(
        &self,
        handle: u64,
        level: u32,
        size: u32,
    ) -> Result<ServiceStatusProcess, (u32, u32)> {
        let service = self.service(handle).map_err(|e| (e, 0))?;
        if level != 0 {
            return Err((ERROR_INVALID_LEVEL, 0));
        }
        let needed = size_of::<ServiceStatusProcess>() as u32;
        if size < needed {
            return Err((ERROR_INSUFFICIENT_BUFFER, needed));
        }
        Ok(ServiceStatusProcess {
            status: service.status(),
            process_id: if service.running { 4 } else { 0 },
            service_flags: 0,
        })
    }

    pub fn query_service_config_w(
        &self,
        handle: u64,
        base: u64,
        size: u32,
    ) -> Result<Vec<u8>, (u32, u32)> {
        encode_query_service_config_w(self.service(handle).map_err(|e| (e, 0))?, base, size)
    }

    pub fn start_service(&mut self, handle: u64) -> Result<(), u32> {
        let service = self.service_mut(handle)?;
        if service.running {
            return Err(ERROR_SERVICE_ALREADY_RUNNING);
        }
        service.running = true;
        Ok(())
    }

    pub fn control_service(&mut self, handle: u64, control: u32) -> Result<ServiceStatus, u32> {
        let service = self.service_mut(handle)?;
        match control {
            SERVICE_CONTROL_STOP if !service.running => return Err(ERROR_SERVICE_NOT_ACTIVE),
            SERVICE_CONTROL_STOP => service.running = false,
            SERVICE_CONTROL_INTERROGATE => (),
            _ => return Err(ERROR_INVALID_SERVICE_CONTROL),
        }
        Ok(service.status())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_handles_and_independent_lifetimes() {
        let mut scm = ScmState::new();
        let m = scm.open_sc_manager();
        assert_eq!(m, 0x5700_0001);
        assert_eq!(scm.open_service(m, "missing"), Err(1060));
        assert_eq!(scm.query_service_status(m), Err(6));
        let h = scm.open_service(m, "sTEAM cLIENT SERVICE").unwrap();
        assert_eq!(scm.open_service(h, STEAM_SERVICE), Err(6));
        scm.close_service_handle(m).unwrap();
        assert_eq!(scm.open_service(m, STEAM_SERVICE), Err(6));
        scm.start_service(h).unwrap();
        scm.close_service_handle(h).unwrap();
        assert_eq!(scm.close_service_handle(h), Err(6));
        assert_eq!(scm.query_service_status(h), Err(6));
        assert_eq!(scm.query_service_status_ex(h, 0, 0), Err((6, 0)));
        assert_eq!(scm.query_service_config_w(h, 0, 0), Err((6, 0)));
        assert_eq!(scm.start_service(h), Err(6));
        assert_eq!(scm.control_service(h, 1), Err(6));
    }

    #[test]
    fn status_and_controls_share_service_across_handles() {
        let mut scm = ScmState::new();
        let m = scm.open_sc_manager();
        let h = scm.open_service(m, STEAM_SERVICE).unwrap();
        let other = scm.open_service(m, STEAM_SERVICE).unwrap();
        assert_ne!(other, h);
        let stopped = scm.query_service_status(h).unwrap();
        assert_eq!(size_of_val(&stopped), 28);
        assert_eq!(
            (
                stopped.service_type,
                stopped.current_state,
                stopped.controls_accepted
            ),
            (16, 1, 0)
        );
        assert_eq!(scm.query_service_status_ex(h, 0, 36).unwrap().process_id, 0);
        assert_eq!(scm.query_service_status_ex(h, 1, 36), Err((124, 0)));
        assert_eq!(scm.query_service_status_ex(h, 0, 35), Err((122, 36)));
        scm.start_service(h).unwrap();
        assert_eq!(scm.start_service(other), Err(1056));
        let running = scm.query_service_status_ex(other, 0, 36).unwrap();
        assert_eq!(size_of_val(&running), 36);
        assert_eq!(
            (
                running.status.current_state,
                running.status.controls_accepted,
                running.process_id
            ),
            (4, 1, 4)
        );
        assert_eq!(scm.control_service(h, 4), Ok(running.status));
        assert_eq!(scm.control_service(h, 2), Err(1052));
        assert_eq!(scm.control_service(other, 1), Ok(stopped));
        assert_eq!(scm.control_service(h, 1), Err(1062));
        scm.set_running(other, true).unwrap();
        assert_eq!(scm.query_service_status(h), Ok(running.status));
    }

    #[test]
    fn config_probe_exact_utf16_and_guest_pointers() {
        let mut scm = ScmState::new();
        let m = scm.open_sc_manager();
        let h = scm.open_service(m, STEAM_SERVICE).unwrap();
        let base = 0x1_0000_1234;
        for path in [
            r"C:\Program Files (x86)\Common Files\Steam\SteamService.exe",
            r"D:\Игры🎮\svc.exe",
        ] {
            let strings = [path, "LocalSystem", STEAM_SERVICE];
            let needed = 64
                + strings
                    .iter()
                    .map(|s| 2 * (1 + s.encode_utf16().count() as u32))
                    .sum::<u32>();
            assert_eq!(scm.query_service_config_w(h, 0, 0), Err((122, needed)));
            assert_eq!(
                scm.query_service_config_w(h, base, needed - 1),
                Err((122, needed))
            );
            assert_eq!(
                scm.query_service_config_w(h, u64::MAX, needed),
                Err((87, 0))
            );
            let buf = scm.query_service_config_w(h, base, needed).unwrap();
            assert_eq!(buf.len(), needed as usize);
            assert_eq!(
                &buf[..16],
                &[16, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]
            );
            assert_eq!(&buf[24..48], &[0; 24]);
            let mut cursor = 64;
            for (field, text) in [16, 48, 56].into_iter().zip(strings) {
                assert_eq!(
                    &buf[field..field + 8],
                    &(base + cursor as u64).to_le_bytes()
                );
                for unit in text.encode_utf16().chain([0]) {
                    assert_eq!(&buf[cursor..cursor + 2], &unit.to_le_bytes());
                    cursor += 2;
                }
            }
            assert_eq!(cursor, buf.len());
            scm.set_binary_path(h, r"D:\Игры🎮\svc.exe").unwrap();
        }
    }
}
