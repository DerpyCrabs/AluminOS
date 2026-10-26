#![no_std]
#![forbid(unsafe_code)]

/// Register accesses include the platform's MMIO/I/O ordering contract.
pub trait Registers {
    fn read(&mut self, offset: usize) -> u32;
    fn write(&mut self, offset: usize, value: u32);
}
#[derive(Clone, Copy)]
pub enum Kind {
    Pl011,
    Uart16550,
}
#[derive(Debug, PartialEq, Eq)]
pub struct TimedOut;

/// Polling firmware-initialized console. No divisor or line-control changes.
pub struct Serial<B> {
    bus: B,
    kind: Kind,
}
impl<B: Registers> Serial<B> {
    pub fn new(bus: B, kind: Kind) -> Self {
        Self { bus, kind }
    }
    pub fn into_inner(self) -> B {
        self.bus
    }
    pub fn put(&mut self, byte: u8) -> Result<(), TimedOut> {
        self.wait(false)?;
        self.bus.write(0, byte.into());
        Ok(())
    }
    pub fn drain(&mut self) -> Result<(), TimedOut> {
        self.wait(true)
    }
    fn wait(&mut self, drain: bool) -> Result<(), TimedOut> {
        for _ in 0..1_000_000 {
            let ready = match (self.kind, drain) {
                (Kind::Pl011, false) => self.bus.read(0x18) & (1 << 5) == 0,
                (Kind::Pl011, true) => self.bus.read(0x18) & (1 << 3) == 0,
                (Kind::Uart16550, false) => self.bus.read(5) & (1 << 5) != 0,
                (Kind::Uart16550, true) => self.bus.read(5) & (1 << 6) != 0,
            };
            if ready {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err(TimedOut)
    }
}
impl<B: Registers> core::fmt::Write for Serial<B> {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        for byte in text.bytes() {
            if byte == b'\n' {
                self.put(b'\r').map_err(|_| core::fmt::Error)?;
            }
            self.put(byte).map_err(|_| core::fmt::Error)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Bus {
        status: u32,
        writes: [(usize, u32); 8],
        count: usize,
    }
    impl Registers for Bus {
        fn read(&mut self, _: usize) -> u32 {
            self.status
        }
        fn write(&mut self, offset: usize, value: u32) {
            self.writes[self.count] = (offset, value);
            self.count += 1;
        }
    }
    fn bus(status: u32) -> Bus {
        Bus {
            status,
            writes: [(0, 0); 8],
            count: 0,
        }
    }
    #[test]
    fn pl011_waits_for_fifo_space_and_writes_data_register() {
        let mut serial = Serial::new(bus(0), Kind::Pl011);
        assert_eq!(serial.put(b'A'), Ok(()));
        assert_eq!(serial.into_inner().writes[0], (0, 65));
        assert_eq!(
            Serial::new(bus(1 << 5), Kind::Pl011).put(b'A'),
            Err(TimedOut)
        );
    }
    #[test]
    fn uart16550_requires_transmitter_empty() {
        let mut serial = Serial::new(bus(1 << 5), Kind::Uart16550);
        assert_eq!(serial.put(b'B'), Ok(()));
        assert_eq!(serial.into_inner().writes[0], (0, 66));
        assert_eq!(
            Serial::new(bus(0), Kind::Uart16550).put(b'B'),
            Err(TimedOut)
        );
    }
    #[test]
    fn drain_waits_for_last_bit_not_just_fifo_space() {
        assert_eq!(Serial::new(bus(1 << 3), Kind::Pl011).drain(), Err(TimedOut));
        assert_eq!(Serial::new(bus(0), Kind::Pl011).drain(), Ok(()));
        assert_eq!(
            Serial::new(bus(1 << 5), Kind::Uart16550).drain(),
            Err(TimedOut)
        );
        assert_eq!(Serial::new(bus(1 << 6), Kind::Uart16550).drain(), Ok(()));
    }
}
