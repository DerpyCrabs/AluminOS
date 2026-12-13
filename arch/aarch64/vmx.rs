//! The Intel VMCS data contract is shared with architecture-independent callers.
#[path = "../x86_64/vmx.rs"]
mod contract;
pub use contract::*;
pub const VMX_ARCH_SUPPORTED: bool = false;
pub fn read_feature_control() -> u64 {
    0
}
pub fn run_v0_guest(
    _caps: &VmxCapabilities,
    _base: u64,
    _eptp: u64,
) -> Result<(u64, u64), VmxRunFailure> {
    Err((VmxError::Unsupported, None))
}
pub fn probe_vmx_capabilities() -> Result<VmxCapabilities, VmxError> {
    Err(VmxError::Unsupported)
}
pub fn vmxon(_phys_addr: u64) -> Result<(), VmxError> {
    Err(VmxError::Unsupported)
}
pub fn vmxoff() -> Result<(), VmxError> {
    Err(VmxError::Unsupported)
}
pub fn vmclear(_phys_addr: u64) -> Result<(), VmxError> {
    Err(VmxError::Unsupported)
}
pub fn vmptrld(_phys_addr: u64) -> Result<(), VmxError> {
    Err(VmxError::Unsupported)
}
pub fn vmread(_field: u32) -> Result<u64, VmxError> {
    Err(VmxError::Unsupported)
}
pub fn vmwrite(_field: u32, _value: u64) -> Result<(), VmxError> {
    Err(VmxError::Unsupported)
}
pub fn invept_single_context(_eptp: u64) -> Result<(), VmxError> {
    Err(VmxError::Unsupported)
}
pub fn invept_all_context() -> Result<(), VmxError> {
    Err(VmxError::Unsupported)
}
pub fn vmx_run(_regs: &mut VmxGuestRegs) -> Result<(), VmxError> {
    Err(VmxError::Unsupported)
}
impl UserCpu {
    pub fn run(
        &mut self,
        _caps: &VmxCapabilities,
        _base: u64,
        _eptp: u64,
        _cr3: u64,
    ) -> Result<UserExit, VmxRunFailure> {
        Err((VmxError::Unsupported, None))
    }
}
pub fn run_linux_guest(
    _caps: &VmxCapabilities,
    _base: u64,
    _eptp: u64,
    _entry: &aluminos_hypervisor::boot::EntryState,
    _ram: &mut [u8],
    _disk: Option<&mut [u8]>,
    _serial: impl FnMut(&[u8]),
    _input: impl FnMut(bool, &mut [u8]) -> usize,
) -> Result<LinuxStop, VmxRunFailure> {
    Err((VmxError::Unsupported, None))
}
