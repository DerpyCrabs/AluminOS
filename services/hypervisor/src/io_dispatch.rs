//! Polling-oriented legacy devices. PIT time is supplied by the VMM in 1193182 Hz ticks.
use crate::hv_ffi::{Vm, hv_io};
use crate::uart::Uart16550;
#[derive(Clone, Copy)]
pub enum Width {
    Byte = 1,
    Word = 2,
    Dword = 4,
}
#[derive(Default)]
pub struct IoBus {
    pub uart: Uart16550,
    pub shutdown_requested: bool,
    pub reset_requested: bool,
}

impl IoBus {
    pub fn advance_pit(&mut self, ticks: u32) {
        hv_io(self.uart.vm.id(), 2, 0, 0, ticks.into());
    }
    pub fn read(&mut self, addr: u16, width: Width) -> u32 {
        hv_io(self.uart.vm.id(), 0, addr.into(), width as u32, 0).value as u32
    }
    pub fn write(&mut self, addr: u16, width: Width, value: u32) {
        let id = self.uart.vm.id();
        hv_io(id, 1, addr.into(), width as u32, value.into());
        let flags = hv_io(id, 3, 0, 0, 0).value;
        self.shutdown_requested = flags & 1 != 0;
        self.reset_requested = flags & 2 != 0;
    }
}

/// Shadow state only. Unknown MSRs return None/false for guest #GP injection.
/// KVM paravirtual features and APIC timer delivery must stay hidden in CPUID.
#[derive(Default)]
pub struct MsrState {
    vm: Vm,
}
impl MsrState {
    pub fn read(&self, id: u32) -> Option<u64> {
        let result = hv_io(self.vm.id(), 4, id, 0, 0);
        (result.status == 0).then_some(result.value)
    }
    pub fn write(&mut self, id: u32, value: u64) -> bool {
        hv_io(self.vm.id(), 5, id, 0, value).status == 0
    }
}
