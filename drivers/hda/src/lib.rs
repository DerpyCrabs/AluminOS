#![no_std]
#![deny(unsafe_code)]
//! HDA codec command protocol, independent of PCI/MMIO/DMA authority.
//! Intel High Definition Audio Specification 1.0a, sections 3.6–3.7 and 4.4.
//! The caller retains ring memory and the device until a completed hardware stop.
mod hda_ffi;
use hda_ffi as ffi;

pub mod codec;
pub mod controller;
pub mod pcm;
pub mod route;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Address,
    Verb,
    RingSize,
    Pointer,
    Busy,
    Response,
    Failed,
}

fn protocol(status: u32) -> Result<(), Error> {
    match status {
        0 => Ok(()),
        1 => Err(Error::Address),
        2 => Err(Error::Verb),
        3 => Err(Error::RingSize),
        4 => Err(Error::Pointer),
        5 => Err(Error::Busy),
        6 => Err(Error::Response),
        _ => Err(Error::Failed),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    word: u32,
}
impl Command {
    fn checked(result: ffi::HdaWord) -> Result<Self, Error> {
        protocol(result.status)?;
        Ok(Self { word: result.value })
    }
    /// Address 15 is reserved by the link protocol. Node IDs are codec-local.
    pub fn new(codec: u8, node: u8, payload: u32) -> Result<Self, Error> {
        Self::checked(ffi::hda_command(codec, node, payload))
    }
    pub fn verb8(codec: u8, node: u8, verb: u16, value: u8) -> Result<Self, Error> {
        Self::checked(ffi::hda_verb8(codec, node, verb, value))
    }
    pub fn verb16(codec: u8, node: u8, verb: u8, value: u16) -> Result<Self, Error> {
        Self::checked(ffi::hda_verb16(codec, node, verb, value))
    }
    pub fn parameter(codec: u8, node: u8, parameter: u8) -> Result<Self, Error> {
        Self::checked(ffi::hda_parameter(codec, node, parameter))
    }
    pub fn word(self) -> u32 {
        self.word
    }
}

fn reset(entries: u16) -> Result<ffi::HdaRings, Error> {
    let mut rings = ffi::HdaRings::default();
    protocol(ffi::hda_reset(&mut rings, entries, entries))?;
    Ok(rings)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Reply(u32),
    Unsolicited { codec: u8, response: u32 },
}

/// Single outstanding verb: an untagged codec reply can never be reassigned to
/// another request. Timeouts and transport loss poison this session until the
/// owner stops and resets hardware; constructing state alone does not reset DMA.
pub struct Commands(ffi::HdaRings);
impl Commands {
    /// Use only after the caller has completed a hardware ring reset (RP=WP=0).
    pub fn after_reset(entries: u16) -> Result<Self, Error> {
        reset(entries).map(Self)
    }
    /// Reserve a CORB entry. Write its word to DMA memory, publish that write,
    /// then ring CORBWP. On any publication error call fail(), never reuse it.
    pub fn submit(&mut self, hardware_read: u16, command: Command) -> Result<(u16, u32), Error> {
        let slot = ffi::hda_submit(&mut self.0, hardware_read, command.word);
        protocol(slot.status)?;
        Ok((slot.value as u16, command.word))
    }
    /// Consume a complete RIRB entry only after the DMA acquire boundary.
    pub fn response(&mut self, response: u32, extended: u32) -> Result<Event, Error> {
        let event = ffi::hda_response(&mut self.0, response, extended);
        protocol(event.status)?;
        Ok(if event.unsolicited {
            Event::Unsolicited {
                codec: event.codec,
                response: event.value,
            }
        } else {
            Event::Reply(event.value)
        })
    }
    /// Also used for controller memory errors, response overrun and timeout.
    pub fn fail(&mut self) {
        ffi::hda_fail(&mut self.0);
    }
}

/// RIRB cursor after hardware reset. The caller must check overrun status before
/// accepting entries: equal pointers alone cannot distinguish a full ring lap.
pub struct Responses(ffi::HdaRings);
impl Responses {
    pub fn after_reset(entries: u16) -> Result<Self, Error> {
        reset(entries).map(Self)
    }
    pub fn next(&mut self, hardware_write: u16, overrun: bool) -> Result<Option<u16>, Error> {
        let slot = ffi::hda_next(&mut self.0, hardware_write, overrun);
        protocol(slot.status)?;
        Ok((slot.value != 256).then_some(slot.value as u16))
    }
}
