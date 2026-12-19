//! Validated configuration topology shared by USB class drivers.
//! Descriptor bytes stay borrowed; bounded metadata owns no device resources.
use crate::{Error, Result, usbp_ffi as ffi};
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transfer {
    Control,
    Isochronous,
    Bulk,
    Interrupt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Companion {
    pub burst: u8,
    pub attributes: u8,
    pub bytes_per_interval: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub address: u8,
    pub transfer: Transfer,
    pub attributes: u8,
    pub packet: u16,
    pub transactions: u8,
    pub interval: u8,
    pub refresh: u8,
    pub sync_address: u8,
    pub companion: Option<Companion>,
}
impl Endpoint {
    pub fn incoming(self) -> bool {
        self.address & 0x80 != 0
    }
    pub fn context_index(self) -> u8 {
        (self.address & 15) * 2 + u8::from(self.incoming())
    }
}

#[derive(Debug)]
pub struct Interface<'a> {
    pub number: u8,
    pub alternate: u8,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub endpoints: Vec<Endpoint>,
    /// Class-specific descriptors, including HID, CDC and audio descriptors.
    /// Unknown descriptors remain available to the owning class driver.
    pub extra: Vec<&'a [u8]>,
    /// Unknown descriptors following an endpoint, with its actual address.
    pub endpoint_extra: Vec<(u8, &'a [u8])>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Association {
    pub first: u8,
    pub count: u8,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
}
#[derive(Debug)]
pub struct Configuration<'a> {
    pub value: u8,
    pub attributes: u8,
    pub max_power: u8,
    pub interfaces: Vec<Interface<'a>>,
    pub associations: Vec<Association>,
}
pub(crate) fn records(bytes: &[u8]) -> Result<(ffi::UsbConfig, Vec<ffi::UsbRecord>)> {
    let size = ffi::usbp_config(bytes, &mut []);
    ffi::check(size.error)?;
    let mut records = alloc::vec![ffi::UsbRecord::default(); size.records];
    let config = ffi::usbp_config(bytes, &mut records);
    ffi::check(config.error)?;
    Ok((config, records))
}

impl<'a> Configuration<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self> {
        let (header, records) = records(bytes)?;
        let mut config = Self {
            value: header.value,
            attributes: header.attributes,
            max_power: header.power,
            interfaces: Vec::with_capacity(header.interfaces.into()),
            associations: Vec::with_capacity(header.associations.into()),
        };
        for r in records {
            match r.kind {
                4 => config.interfaces.push(Interface {
                    number: r.number,
                    alternate: r.alternate,
                    class: r.class,
                    subclass: r.subclass,
                    protocol: r.protocol,
                    endpoints: Vec::with_capacity(r.count.into()),
                    extra: Vec::new(),
                    endpoint_extra: Vec::new(),
                }),
                11 => config.associations.push(Association {
                    first: r.number,
                    count: r.count,
                    class: r.class,
                    subclass: r.subclass,
                    protocol: r.protocol,
                }),
                // Companion data is already attached to the preceding endpoint.
                48 => {}
                5 => config
                    .interfaces
                    .last_mut()
                    .ok_or(Error::Descriptor)?
                    .endpoints
                    .push(Endpoint {
                        address: r.address,
                        transfer: match r.transfer {
                            0 => Transfer::Control,
                            1 => Transfer::Isochronous,
                            2 => Transfer::Bulk,
                            3 => Transfer::Interrupt,
                            _ => return Err(Error::Descriptor),
                        },
                        attributes: r.attributes,
                        packet: r.packet,
                        transactions: r.transactions,
                        interval: r.interval,
                        refresh: r.refresh,
                        sync_address: r.sync_address,
                        companion: r.companion.then_some(Companion {
                            burst: r.burst,
                            attributes: r.flags,
                            bytes_per_interval: r.bytes_per_interval,
                        }),
                    }),
                _ => {
                    let i = config.interfaces.last_mut().ok_or(Error::Descriptor)?;
                    let start = usize::from(r.offset);
                    let d = &bytes[start..start + usize::from(r.length)];
                    i.extra.push(d);
                    if r.address != 0 {
                        i.endpoint_extra.push((r.address, d));
                    }
                }
            }
        }
        Ok(config)
    }
    pub fn interface(&self, number: u8, alternate: u8) -> Option<&Interface<'a>> {
        self.interfaces
            .iter()
            .find(|i| i.number == number && i.alternate == alternate)
    }
}
