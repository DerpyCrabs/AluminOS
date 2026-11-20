//! UVC VideoStreaming frame-based mode discovery for MJPEG and packed YUY2.
use alloc::vec::Vec;
use crate::{configuration::Interface, Error, Result};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Encoding { Mjpeg, Yuy2 }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mode {
    pub encoding: Encoding,
    pub format: u8,
    pub frame: u8,
    pub width: u16,
    pub height: u16,
    pub interval_100ns: u32,
}

impl Mode {
    fn packed_frame_bytes(self) -> Option<usize> {
        usize::from(self.width).checked_mul(usize::from(self.height))?.checked_mul(2)
    }

    pub fn complete_frame(self, frame: &[u8]) -> bool {
        match self.encoding {
            Encoding::Mjpeg => frame.starts_with(&[0xff, 0xd8]) && frame.ends_with(&[0xff, 0xd9]),
            Encoding::Yuy2 => self.packed_frame_bytes() == Some(frame.len()),
        }
    }
}

pub fn modes(stream: &Interface<'_>) -> Result<Vec<Mode>> {
    if (stream.class, stream.subclass, stream.alternate) != (14, 2, 0) {
        return Err(Error::Unsupported);
    }
    let mut modes = Vec::new();
    let mut format = None;
    for &d in &stream.extra {
        if d.len() < 3 || d[1] != 0x24 { continue; }
        match d[2] {
            4 | 6 => {
                let encoding = match d[2] {
                    6 if d.len() >= 11 => Some(Encoding::Mjpeg),
                    4 if d.len() >= 27 => (d[5..21] == *b"YUY2\x00\x00\x10\x00\x80\x00\x00\xaa\x00\x38\x9b\x71").then_some(Encoding::Yuy2),
                    _ => return Err(Error::Descriptor),
                };
                format = encoding.map(|e| {
                    let default_frame = d[if e == Encoding::Mjpeg { 6 } else { 22 }];
                    (e, d[3], default_frame, modes.len())
                });
            }
            5 | 7 => {
                let Some((encoding, index, default_frame, format_start)) = format else { continue };
                if (d[2] == 7) != (encoding == Encoding::Mjpeg) || d.len() < 26 {
                    return Err(Error::Descriptor);
                }
                let width = u16::from_le_bytes([d[5], d[6]]);
                let height = u16::from_le_bytes([d[7], d[8]]);
                if width == 0 || height == 0 || index == 0 || d[3] == 0 { return Err(Error::Descriptor); }
                let count = usize::from(d[25]);
                if count == 0 { continue; } // Continuous interval ranges require negotiation.
                if d.len() != 26 + count * 4 { return Err(Error::Descriptor); }
                for interval in d[26..].chunks_exact(4) {
                    let interval_100ns = u32::from_le_bytes(interval.try_into().unwrap());
                    if interval_100ns == 0 { return Err(Error::Descriptor); }
                    let mode = Mode { encoding, format: index, frame: d[3], width, height, interval_100ns };
                    modes.push(mode);
                    if mode.frame == default_frame && interval == &d[21..25] {
                        modes[format_start..].rotate_right(1);
                    }
                }
            }
            _ => format = None,
        }
    }
    Ok(modes)
}

/// Accumulate one UVC payload stream. Once an isochronous packet is lost,
/// discard that frame up to its next FID transition.
pub struct FrameAssembler {
    limit: usize,
    fid: Option<bool>,
    discard: bool,
    bytes: Vec<u8>,
}

impl FrameAssembler {
    pub fn new(max_frame_bytes: usize) -> Result<Self> {
        if max_frame_bytes == 0 { return Err(Error::Bounds); }
        // Enabling an alternate setting can join an already-started frame.
        // Its first observed FID transition establishes a complete frame boundary.
        Ok(Self { limit: max_frame_bytes, fid: None, discard: true, bytes: Vec::new() })
    }

    /// A transport gap can span a FID transition. The first FID observed
    /// afterwards belongs to a possibly partial frame.
    pub fn discontinuity(&mut self) {
        self.packet_lost();
        self.fid = None;
    }

    pub fn packet_lost(&mut self) {
        self.bytes.clear();
        self.discard = true;
    }

    // The controller calls this after the completed frame's transfers are rearmed.
    pub(crate) fn completed_bytes(&mut self) -> &mut Vec<u8> { &mut self.bytes }

    pub fn packet(&mut self, packet: &[u8]) -> Result<Option<Vec<u8>>> {
        Ok(self.assembled_packet(packet)?.map(core::mem::take))
    }

    /// Process a completed frame synchronously, keeping its allocation for
    /// subsequent packets unless the consumer takes ownership of it.
    pub(crate) fn assembled_packet(&mut self, packet: &[u8]) -> Result<Option<&mut Vec<u8>>> {
        if packet.is_empty() { return Ok(None); }
        let Some(&flags) = packet.get(1) else {
            self.discontinuity();
            return Err(Error::Descriptor);
        };
        let header = usize::from(packet[0]);
        let minimum = 2 + if flags & 4 != 0 { 4 } else { 0 }
                        + if flags & 8 != 0 { 6 } else { 0 };
        if header < minimum || header > packet.len() {
            self.discontinuity();
            return Err(Error::Descriptor);
        }
        let fid = flags & 1 != 0;
        if self.fid.is_some_and(|previous| previous != fid) {
            self.bytes.clear();
            self.discard = false;
        }
        self.fid = Some(fid);
        if flags & 0x40 != 0 { self.packet_lost(); }
        if self.discard { return Ok(None); }
        let payload = &packet[header..];
        if payload.len() > self.limit - self.bytes.len() ||
            self.bytes.try_reserve(payload.len()).is_err() {
            self.packet_lost();
            return Err(Error::Bounds);
        }
        self.bytes.extend_from_slice(payload);
        if flags & 2 == 0 { return Ok(None); }
        self.discard = true;
        if self.bytes.is_empty() { return Ok(None); }
        Ok(Some(&mut self.bytes))
    }
}

/// UVC 1.0 VS_PROBE_CONTROL and VS_COMMIT_CONTROL use the same 26-byte
/// payload. Commit the device's reply, including its transport parameters.
pub struct Probe(pub [u8; 26]);

impl Probe {
    pub fn request(mode: Mode) -> Self {
        let mut wire = [0; 26];
        wire[0] = 1; // dwFrameInterval is fixed by the application.
        wire[2] = mode.format;
        wire[3] = mode.frame;
        wire[4..8].copy_from_slice(&mode.interval_100ns.to_le_bytes());
        Self(wire)
    }

    pub fn negotiated(&self, mode: Mode) -> Result<(usize, usize)> {
        let expected = Self::request(mode);
        if self.0[2..8] != expected.0[2..8] { return Err(Error::Unsupported); }
        let frame = u32::from_le_bytes(self.0[18..22].try_into().unwrap()) as usize;
        let packet = u32::from_le_bytes(self.0[22..26].try_into().unwrap()) as usize;
        if frame == 0 || packet <= 2 { return Err(Error::Descriptor); }
        if mode.encoding == Encoding::Yuy2 {
            let required = mode.packed_frame_bytes().ok_or(Error::Bounds)?;
            if frame < required { return Err(Error::Descriptor); }
            return Ok((required, packet));
        }
        Ok((frame, packet))
    }
}

/// Resolve AE priority along the streaming interface's selected sensor path.
pub fn exposure_priority(config: &crate::configuration::Configuration<'_>, stream: u8) -> Option<(u8, u8)> {
    let streaming = config.interfaces.iter().find(|i| (i.number, i.class, i.subclass, i.alternate) == (stream, 14, 2, 0))?;
    let header = streaming.extra.iter().find(|d| d.len() >= 13 && d[1..3] == [0x24, 1])?;
    let control = config.interfaces.iter().find(|i| (i.class, i.subclass, i.alternate) == (14, 1, 0)
        && i.extra.iter().any(|d| d.len() >= 12 && d[1..3] == [0x24, 1]
            && d.len() == 12 + usize::from(d[11]) && d[12..].contains(&stream)))?;
    let mut id = header[8];
    for _ in 0..control.extra.len() {
        if id == 0 { return None; }
        let unit = control.extra.iter().find(|d| d.len() >= 4 && d[1] == 0x24
            && (2..=6).contains(&d[2]) && d[3] == id)?;
        id = match unit[2] {
            2 => return (unit.len() >= 16 && unit[4..6] == [1, 2] && unit[14] != 0
                && unit.len() >= 15 + usize::from(unit[14]) && unit[15] & 4 != 0)
                .then_some((control.number, id)),
            3 => *unit.get(7)?,
            5 => *unit.get(4)?,
            4 if unit.get(4) == Some(&1) => *unit.get(5)?,
            6 if unit.get(21) == Some(&1) => *unit.get(22)?,
            _ => return None,
        };
    }
    None
}

/// Select the least high-speed isochronous bandwidth that accommodates the
/// camera's negotiated payload at its advertised service interval.
pub fn alternate(config: &crate::configuration::Configuration<'_>, interface: u8,
                 address: u8, payload: usize) -> Result<(u8, crate::configuration::Endpoint)> {
    use crate::configuration::Transfer;
    if payload == 0 { return Err(Error::Bounds); }
    config.interfaces.iter()
        .filter(|i| i.number == interface && i.alternate != 0 && (i.class,i.subclass) == (14,2))
        .filter_map(|i| {
            let ep = *i.endpoints.iter().find(|ep| ep.address == address && ep.incoming()
                && ep.transfer == Transfer::Isochronous && ep.interval == 1 && ep.companion.is_none())?;
            let capacity = usize::from(ep.packet) * usize::from(ep.transactions);
            (capacity >= payload).then_some((capacity, i.alternate, ep))
        })
        .min_by_key(|&(capacity, alternate, _)| (capacity, alternate))
        .map(|(_, alternate, ep)| (alternate,ep)).ok_or(Error::Unsupported)
}

/// Negotiate a UVC 1.0 capture on the zero-bandwidth alternate setting.
/// Reject incompatible device replies before committing bus bandwidth.
pub fn negotiate(config: &crate::configuration::Configuration<'_>, interface: u8, mode: Mode,
                 mut control: impl FnMut([u8; 8], &mut [u8]) -> Result<usize>)
    -> Result<(u8, crate::configuration::Endpoint, usize, usize)> {
    let stream = config.interfaces.iter().find(|i| i.number == interface && i.alternate == 0)
        .ok_or(Error::Unsupported)?;
    if !modes(stream)?.contains(&mode) { return Err(Error::Unsupported); }
    let header = stream.extra.iter().find(|d| d.len() >= 13 && d[1..3] == [0x24, 1])
        .ok_or(Error::Descriptor)?;
    let control_header = config.interfaces.iter()
        .filter(|i| (i.class, i.subclass, i.alternate) == (14, 1, 0))
        .flat_map(|i| i.extra.iter())
        .find(|d| d.len() >= 12 && d[1..3] == [0x24, 1]
            && d.len() == 12 + usize::from(d[11]) && d[12..].contains(&interface))
        .ok_or(Error::Descriptor)?;
    if control_header[3..5] != [0, 1] { return Err(Error::Unsupported); }
    let mut probe = Probe::request(mode);
    for (kind, request) in [(0x21, 1), (0xa1, 0x81)] {
        if control([kind, request, 0, 1, interface, 0, 26, 0], &mut probe.0)? != 26 {
            return Err(Error::Descriptor);
        }
    }
    let (frame, payload) = probe.negotiated(mode)?;
    let (setting, endpoint) = alternate(config, interface, header[6], payload)?;
    if control([0x21, 1, 0, 2, interface, 0, 26, 0], &mut probe.0)? != 26 {
        return Err(Error::Descriptor);
    }
    Ok((setting, endpoint, frame, payload))
}

#[cfg(test)]
mod frame_tests {
    use super::FrameAssembler;

    #[test]
    fn borrowed_frames_reuse_storage_without_carrying_previous_payload() {
        let mut stream = FrameAssembler::new(32).unwrap();
        stream.packet(&[2, 2]).unwrap();
        let frame = stream.assembled_packet(&[2, 3, 1, 2, 3]).unwrap().unwrap();
        assert_eq!(frame.as_slice(), [1, 2, 3]);
        let first = frame.as_ptr();
        let frame = stream.assembled_packet(&[2, 2, 4]).unwrap().unwrap();
        assert_eq!(frame.as_slice(), [4]);
        let second = frame.as_ptr();
        assert_eq!(first, second);
    }
}
