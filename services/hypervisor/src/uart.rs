use alloc::collections::VecDeque;
pub const COM1: u16 = 0x3f8;
pub const TX_CAPACITY: usize = 4096;

#[derive(Default)]
pub struct Uart16550 {
    rx: VecDeque<u8>,
    tx: VecDeque<u8>,
    dll: u8,
    dlm: u8,
    ier: u8,
    lcr: u8,
    mcr: u8,
    scr: u8,
    fcr: u8,
    overrun: bool,
    thre_irq: bool,
    modem_delta: u8,
}
impl Uart16550 {
    pub fn pop_tx(&mut self) -> Option<u8> {
        self.tx.pop_front()
    }
    pub fn rx_space(&self) -> usize {
        let capacity: usize = if self.fcr & 1 != 0 { 16 } else { 1 };
        capacity.saturating_sub(self.rx.len())
    }
    pub fn push_rx(&mut self, byte: u8) -> bool {
        if self.rx_space() == 0 {
            self.overrun = true;
            return false;
        }
        self.rx.push_back(byte);
        true
    }
    fn modem(&self) -> u8 {
        if self.mcr & 16 == 0 {
            0xb0
        } else {
            (self.mcr & 2) << 3 | (self.mcr & 1) << 5 | (self.mcr & 12) << 4
        }
    }
    fn interrupt(&self) -> u8 {
        if self.ier & 4 != 0 && self.overrun {
            6
        } else if self.ier & 1 != 0 && !self.rx.is_empty() {
            if self.rx.len() >= [1, 4, 8, 14][(self.fcr >> 6) as usize] {
                4
            } else {
                12
            }
        } else if self.ier & 2 != 0 && self.thre_irq {
            2
        } else if self.ier & 8 != 0 && self.modem_delta != 0 {
            0
        } else {
            1
        }
    }
    pub fn irq_pending(&self) -> bool {
        self.interrupt() != 1
    }
    pub fn read(&mut self, offset: u8) -> u8 {
        match offset {
            0 if self.lcr & 128 != 0 => self.dll,
            1 if self.lcr & 128 != 0 => self.dlm,
            0 => self.rx.pop_front().unwrap_or(0),
            1 => self.ier,
            2 => {
                let i = self.interrupt();
                if i == 2 {
                    self.thre_irq = false
                }
                i | if self.fcr & 1 != 0 { 0xc0 } else { 0 }
            }
            3 => self.lcr,
            4 => self.mcr,
            5 => {
                let status = 0x60 | u8::from(!self.rx.is_empty()) | u8::from(self.overrun) << 1;
                self.overrun = false;
                status
            }
            6 => {
                let status = self.modem() | self.modem_delta;
                self.modem_delta = 0;
                status
            }
            7 => self.scr,
            _ => 0xff,
        }
    }
    pub fn write(&mut self, offset: u8, value: u8) {
        match offset {
            0 if self.lcr & 128 != 0 => self.dll = value,
            1 if self.lcr & 128 != 0 => self.dlm = value,
            0 => {
                if self.mcr & 16 != 0 {
                    self.push_rx(value);
                } else {
                    if self.tx.len() == TX_CAPACITY {
                        self.tx.pop_front();
                    }
                    self.tx.push_back(value);
                }
                self.thre_irq = true;
            }
            1 => {
                if value & 2 != 0 && self.ier & 2 == 0 {
                    self.thre_irq = true
                }
                self.ier = value & 15;
            }
            2 => {
                if (value ^ self.fcr) & 1 != 0 || value & 2 != 0 {
                    self.rx.clear();
                    self.overrun = false
                }
                self.fcr = value & 0xc1;
            }
            3 => self.lcr = value,
            4 => {
                let old = self.modem();
                self.mcr = value & 31;
                let new = self.modem();
                self.modem_delta |= ((old ^ new) & 0xb0 | old & !new & 0x40) >> 4;
            }
            7 => self.scr = value,
            _ => {}
        }
    }
}
