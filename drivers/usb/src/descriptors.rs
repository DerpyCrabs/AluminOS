//! USB 2.0 chapter 9 and HID 1.11 interface/endpoint descriptor validation.
use crate::{Error, Result};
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
/// Compatibility entry point for callers that own exactly one HID channel.
/// Never silently choose the first interface of a composite device.
pub fn hid_interface(bytes: &[u8]) -> Result<HidInterface> {
    let mut interfaces=hid_interfaces(bytes)?;
    if interfaces.len()!=1{return Err(Error::Unsupported);}
    Ok(interfaces.remove(0))
}
/// Validate the complete configuration before returning its active HID channels.
/// Interface numbers and endpoint addresses are identities, not vector indices.
/// Alternate settings remain inactive until a separate SET_INTERFACE admission.
pub fn hid_interfaces(bytes: &[u8]) -> Result<alloc::vec::Vec<HidInterface>> {
    use crate::configuration::{Configuration,Transfer};
    let config=Configuration::parse(bytes)?;
    let mut selected=alloc::vec::Vec::new();
    for i in &config.interfaces {
        if i.alternate!=0 || i.class!=3 {continue;}
        if !((i.subclass==1 && matches!(i.protocol,1|2)) || (i.subclass==0 && i.protocol==0)) {continue;}
        let mut inputs = i.endpoints.iter().filter(|ep| ep.incoming());
        // A control-only HID function can share a configuration with an input device.
        let Some(ep) = inputs.next() else { continue; };
        if inputs.next().is_some() {return Err(Error::Unsupported);}
        if ep.transfer!=Transfer::Interrupt || ep.packet>64 || ep.transactions!=1 {return Err(Error::Unsupported);}
        let mut report_bytes=None;
        for d in i.extra.iter().filter(|d|d[1]==0x21) {
            if d.len()<9 || d[5]==0 || d.len()!=6+3*usize::from(d[5]) {return Err(Error::Descriptor);}
            for entry in d[6..].chunks_exact(3) {
                if entry[0]==0x22 {
                    if report_bytes.is_some() {return Err(Error::Descriptor);}
                    report_bytes=Some(u16::from_le_bytes([entry[1],entry[2]]));
                }
            }
        }
        let report_bytes=report_bytes.ok_or(Error::Descriptor)?;
        if report_bytes==0 || report_bytes>1024 {return Err(Error::Unsupported);}
        let hid=HidInterface {configuration:config.value,interface:i.number,protocol:i.protocol,boot:i.subclass==1,
            endpoint:ep.address,packet:ep.packet,interval:ep.interval,report_bytes};
        selected.push(hid);
    }
    if selected.is_empty(){return Err(Error::Unsupported);}
    Ok(selected)
}
/// xHCI 1.2 §6.2.3.6: LS/FS interrupt intervals are powers of two microframes.
pub fn interval(speed: u8, usb_interval: u8) -> Result<u8> {
    if usb_interval==0 {return Err(Error::Descriptor);}
    match speed {
        1|2=>Ok((7-usb_interval.leading_zeros() as u8)+3),
        3..=5 if usb_interval<=16=>Ok(usb_interval-1),
        _=>Err(Error::Unsupported),
    }
}
