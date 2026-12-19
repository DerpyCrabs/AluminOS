//! USB hub descriptors, interrupt bitmaps and class control requests.
use crate::{Error, Result, usbp_ffi as ffi};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interface {
    pub configuration: u8,
    pub endpoint: u8,
    pub packet: u16,
    pub interval: u8,
}
impl Interface {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let (configuration, channels) = crate::descriptors::channels(bytes, true, true)?;
        let c = channels[0];
        Ok(Self {
            configuration,
            endpoint: c.endpoint,
            packet: c.packet,
            interval: c.interval,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Descriptor {
    pub ports: u8,
    pub characteristics: u16,
    pub power_good_ns: u64,
}
impl Descriptor {
    fn header(bytes: &[u8], qemu: bool) -> Result<usize> {
        let h = ffi::usbp_hub(bytes, qemu, true);
        ffi::check(h.error)?;
        Ok(h.length.into())
    }
    fn decode(bytes: &[u8], qemu: bool) -> Result<Self> {
        let h = ffi::usbp_hub(bytes, qemu, false);
        ffi::check(h.error)?;
        Ok(Self {
            ports: h.slots,
            characteristics: h.characteristics,
            power_good_ns: h.power_good_ns.into(),
        })
    }
    /// Only enable QEMU's shorter mask after matching the device identity.
    pub fn qemu_length(header: &[u8]) -> Result<usize> {
        Self::header(header, true)
    }
    pub fn parse_qemu(bytes: &[u8]) -> Result<Self> {
        Self::decode(bytes, true)
    }
    pub fn length(header: &[u8]) -> Result<usize> {
        Self::header(header, false)
    }
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        Self::decode(bytes, false)
    }
    pub fn bitmap_bytes(self) -> usize {
        (usize::from(self.ports) + 1).div_ceil(8)
    }
    pub fn changes(self, bytes: &[u8]) -> Result<u16> {
        u16::try_from(ffi::usbp_changes(self.ports, bytes)).map_err(|_| Error::Descriptor)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortStatus {
    pub status: u16,
    pub changes: u16,
    superspeed: bool,
}
impl PortStatus {
    fn decode(bytes: &[u8], superspeed: bool) -> Result<Self> {
        let s = ffi::usbp_status(bytes, superspeed);
        ffi::check(s.error)?;
        Ok(Self {
            status: s.status,
            changes: s.changes,
            superspeed,
        })
    }
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        Self::decode(bytes, false)
    }
    pub fn parse_superspeed(bytes: &[u8]) -> Result<Self> {
        Self::decode(bytes, true)
    }

    // The public status word can change after parsing.
    fn state(self) -> ffi::UsbStatus {
        let [lo, hi] = self.status.to_le_bytes();
        ffi::usbp_status(&[lo, hi, 0, 0], self.superspeed)
    }
    pub fn connected(self) -> bool {
        self.state().connected
    }
    pub fn ready(self) -> bool {
        self.state().ready
    }
    pub fn speed(self) -> Result<u8> {
        let state = self.state();
        if !state.connected {
            return Err(Error::Disconnected);
        }
        if state.speed == 0 {
            return Err(Error::Unsupported);
        }
        Ok(state.speed)
    }
    pub fn clear_requests(self, slot: u8) -> Result<alloc::vec::Vec<[u8; 8]>> {
        status(slot)?;
        Ok((0..8)
            .filter_map(|bit| {
                let word = ffi::usbp_setup(4, slot, bit, self.changes, self.superspeed);
                (word != 0).then_some(word.to_le_bytes())
            })
            .collect())
    }
}
fn request(op: u8, slot: u8) -> Result<[u8; 8]> {
    let word = ffi::usbp_setup(op, slot, 0, 0, false);
    (word != 0)
        .then_some(word.to_le_bytes())
        .ok_or(Error::Bounds)
}
pub fn descriptor(length: u8) -> [u8; 8] {
    ffi::usbp_setup(0, 0, length, 0, false).to_le_bytes()
}
pub fn status(slot: u8) -> Result<[u8; 8]> {
    request(1, slot)
}
pub fn power(slot: u8) -> Result<[u8; 8]> {
    request(2, slot)
}
pub fn reset(slot: u8) -> Result<[u8; 8]> {
    request(3, slot)
}
