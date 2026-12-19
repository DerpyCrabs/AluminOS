use crate::hv_ffi::{Vm, hv_io};

pub const COM1: u16 = 0x3f8;
pub const TX_CAPACITY: usize = 4096;

#[derive(Default)]
pub struct Uart16550 {
    pub(crate) vm: Vm,
}

impl Uart16550 {
    pub fn pop_tx(&mut self) -> Option<u8> {
        let result = hv_io(self.vm.id(), 8, 0, 0, 0);
        (result.status == 0).then_some(result.value as u8)
    }
    pub fn rx_space(&self) -> usize {
        hv_io(self.vm.id(), 6, 0, 0, 0).value as usize
    }
    pub fn push_rx(&mut self, byte: u8) -> bool {
        hv_io(self.vm.id(), 7, 0, 0, byte.into()).value != 0
    }
    pub fn irq_pending(&self) -> bool {
        hv_io(self.vm.id(), 9, 0, 0, 0).value != 0
    }
    pub fn read(&mut self, offset: u8) -> u8 {
        hv_io(self.vm.id(), 0, u32::from(COM1) + u32::from(offset), 1, 0).value as u8
    }
    pub fn write(&mut self, offset: u8, value: u8) {
        hv_io(
            self.vm.id(),
            1,
            u32::from(COM1) + u32::from(offset),
            1,
            value.into(),
        );
    }
}
