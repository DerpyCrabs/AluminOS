//! USB 2.0 chapter 9 and HID 1.11 interface/endpoint descriptor validation.
use crate::{Error, Result, usbp_ffi as ffi};
use alloc::vec::Vec;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HidInterface {
    pub configuration: u8,
    pub interface: u8,
    pub protocol: u8,
    pub boot: bool,
    pub endpoint: u8,
    pub packet: u16,
    pub interval: u8,
    pub report_bytes: u16,
}

pub(crate) fn channels(
    bytes: &[u8],
    hub: bool,
    single: bool,
) -> Result<(u8, Vec<ffi::UsbChannel>)> {
    let (config, records) = crate::configuration::records(bytes)?;
    let mut channels = alloc::vec![ffi::UsbChannel::default(); usize::from(config.interfaces)];
    let result = ffi::usbp_channels(bytes, &records, hub, single, &mut channels);
    ffi::check(result.error)?;
    channels.truncate(result.count);
    Ok((config.value, channels))
}

fn hid(configuration: u8, c: ffi::UsbChannel) -> HidInterface {
    HidInterface {
        configuration,
        interface: c.number,
        protocol: c.protocol,
        boot: c.boot,
        endpoint: c.endpoint,
        packet: c.packet,
        interval: c.interval,
        report_bytes: c.descriptor_bytes,
    }
}

/// Reject composite devices with multiple active HID channels.
pub fn hid_interface(bytes: &[u8]) -> Result<HidInterface> {
    let (value, selected) = channels(bytes, false, true)?;
    Ok(hid(value, selected[0]))
}

/// Validate the complete configuration before returning its active HID channels.
pub fn hid_interfaces(bytes: &[u8]) -> Result<Vec<HidInterface>> {
    let (value, selected) = channels(bytes, false, false)?;
    Ok(selected.into_iter().map(|c| hid(value, c)).collect())
}

/// xHCI 1.2 §6.2.3.6: LS/FS interrupt intervals are powers of two microframes.
pub fn interval(speed: u8, usb_interval: u8) -> Result<u8> {
    match ffi::usbp_interval(speed, usb_interval) {
        254 => Err(Error::Descriptor),
        255 => Err(Error::Unsupported),
        n => Ok(n),
    }
}
