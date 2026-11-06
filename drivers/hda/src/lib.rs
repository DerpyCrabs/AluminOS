#![no_std]
#![forbid(unsafe_code)]
//! HDA codec command protocol, independent of PCI/MMIO/DMA authority.
//! Intel High Definition Audio Specification 1.0a, sections 3.6–3.7 and 4.4.
//! The caller retains ring memory and the device until a completed hardware stop.
pub mod controller;
pub mod codec;
pub mod pcm;
pub mod route;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error { Address, Verb, RingSize, Pointer, Busy, Response, Failed }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command { word: u32, codec: u8 }
impl Command {
    /// Address 15 is reserved by the link protocol. Node IDs are codec-local.
    pub fn new(codec: u8, node: u8, payload: u32) -> Result<Self, Error> {
        if codec >= 15 { return Err(Error::Address); }
        if payload >= 1 << 20 { return Err(Error::Verb); }
        Ok(Self { word: (u32::from(codec) << 28) | (u32::from(node) << 20) | payload, codec })
    }
    pub fn verb8(codec: u8, node: u8, verb: u16, value: u8) -> Result<Self, Error> {
        if verb > 0xfff { return Err(Error::Verb); }
        Self::new(codec, node, (u32::from(verb) << 8) | u32::from(value))
    }
    pub fn verb16(codec: u8, node: u8, verb: u8, value: u16) -> Result<Self, Error> {
        if verb > 0xf { return Err(Error::Verb); }
        Self::new(codec, node, (u32::from(verb) << 16) | u32::from(value))
    }
    pub fn parameter(codec: u8, node: u8, parameter: u8) -> Result<Self, Error> {
        Self::verb8(codec, node, 0xf00, parameter)
    }
    pub fn word(self) -> u32 { self.word }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Reply(u32),
    Unsolicited { codec: u8, response: u32 },
}

/// Single outstanding verb: an untagged codec reply can never be reassigned to
/// another request. Timeouts and transport loss poison this session until the
/// owner stops and resets hardware; constructing state alone does not reset DMA.
pub struct Commands {
    entries: u16,
    write: u16,
    pending: Option<u8>,
    failed: bool,
}
impl Commands {
    /// Use only after the caller has completed a hardware ring reset (RP=WP=0).
    pub fn after_reset(entries: u16) -> Result<Self, Error> {
        if !matches!(entries, 2 | 16 | 256) { return Err(Error::RingSize); }
        Ok(Self { entries, write: 0, pending: None, failed: false })
    }
    /// Reserve a CORB entry. Write its word to DMA memory, publish that write,
    /// then ring CORBWP. On any publication error call fail(), never reuse it.
    pub fn submit(&mut self, hardware_read: u16, command: Command) -> Result<(u16, u32), Error> {
        if self.failed { return Err(Error::Failed); }
        if hardware_read >= self.entries { self.fail(); return Err(Error::Pointer); }
        if self.pending.is_some() { return Err(Error::Busy); }
        let next = (self.write + 1) % self.entries;
        if next == hardware_read { return Err(Error::Busy); }
        self.write = next;
        self.pending = Some(command.codec);
        Ok((next, command.word))
    }
    /// Consume a complete RIRB entry only after the DMA acquire boundary.
    pub fn response(&mut self, response: u32, extended: u32) -> Result<Event, Error> {
        if self.failed { return Err(Error::Failed); }
        let codec = (extended & 0xf) as u8;
        if codec >= 15 || extended & !0x1f != 0 {
            self.fail(); return Err(Error::Response);
        }
        if extended & 0x10 != 0 { return Ok(Event::Unsolicited { codec, response }); }
        if self.pending != Some(codec) { self.fail(); return Err(Error::Response); }
        self.pending = None;
        Ok(Event::Reply(response))
    }
    /// Also used for controller memory errors, response overrun and timeout.
    pub fn fail(&mut self) { self.failed = true; }
}

/// RIRB cursor after hardware reset. The caller must check overrun status before
/// accepting entries: equal pointers alone cannot distinguish a full ring lap.
pub struct Responses { entries: u16, read: u16, failed: bool }
impl Responses {
    pub fn after_reset(entries: u16) -> Result<Self, Error> {
        if !matches!(entries, 2 | 16 | 256) { return Err(Error::RingSize); }
        Ok(Self { entries, read: 0, failed: false })
    }
    pub fn next(&mut self, hardware_write: u16, overrun: bool) -> Result<Option<u16>, Error> {
        if self.failed { return Err(Error::Failed); }
        if overrun || hardware_write >= self.entries {
            self.failed = true;
            return Err(if overrun { Error::Response } else { Error::Pointer });
        }
        if self.read == hardware_write { return Ok(None); }
        self.read = (self.read + 1) % self.entries;
        Ok(Some(self.read))
    }
}
