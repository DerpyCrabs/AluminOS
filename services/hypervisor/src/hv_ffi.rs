#[allow(unsafe_code)]
mod ffi {
    include!(concat!(env!("OUT_DIR"), "/hypervisor_core_ffi.rs"));
}

#[allow(unused_imports)]
pub(crate) use ffi::*;

#[derive(Debug)]
pub(crate) struct Vm(u64);

impl Vm {
    pub(crate) fn new(sectors: u64) -> Self {
        let id = hv_open(sectors);
        assert_ne!(id, 0, "hypervisor VM pool exhausted");
        Self(id)
    }

    pub(crate) fn id(&self) -> u64 {
        self.0
    }
}

impl Default for Vm {
    fn default() -> Self {
        Self::new(0)
    }
}

impl Drop for Vm {
    fn drop(&mut self) {
        let status = hv_close(self.0);
        debug_assert_eq!(status, 0);
    }
}
