//! QEMU PenPartner vendor mode (hw/usb/dev-wacom.c), not generic Wacom HID.
//! The emulated device exposes two pressure levels, no wheel in this mode.
use crate::{Result, hid, usbp_ffi as ffi};
use aluminos_input::InputSink;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sample {
    pub x: u16,
    pub y: u16,
    pub pressure: u16,
    pub eraser: bool,
    pub barrel: bool,
}
impl Sample {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let p = ffi::usbp_pen(
            Default::default(),
            bytes,
            false,
            &mut [ffi::UsbEvent::default(); 5],
        );
        ffi::check(p.error)?;
        Ok(Self {
            x: p.x,
            y: p.y,
            pressure: p.pressure,
            eraser: p.eraser,
            barrel: p.barrel,
        })
    }
}
#[derive(Default)]
pub struct Pen {
    last: ffi::UsbPen,
}
impl Pen {
    /// Admit the QEMU device revision whose vendor packet contract is known.
    pub fn matches(device: &[u8]) -> bool {
        ffi::usbp_pen_device(device)
    }
    fn update(&mut self, bytes: &[u8], off: bool, sink: &mut dyn InputSink) -> Result<()> {
        let mut events = [ffi::UsbEvent::default(); 5];
        let next = ffi::usbp_pen(self.last, bytes, off, &mut events);
        ffi::check(next.error)?;
        self.last = next;
        hid::deliver(&events[..next.count], sink);
        Ok(())
    }
    pub fn report(&mut self, bytes: &[u8], sink: &mut dyn InputSink) -> Result<()> {
        self.update(bytes, false, sink)
    }
    pub fn disconnect(&mut self, sink: &mut dyn InputSink) {
        let _ = self.update(&[], true, sink);
    }
}
