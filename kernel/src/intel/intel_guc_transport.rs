//! GuC CTB/HXG wire encoding, independent of scheduler and memory ownership.
//! Reference: Intel MIT guc_communication_ctb_abi.h / guc_messages_abi.h,
//! Linux 7.3.1. Descriptor offsets and ring positions are measured in dwords.
//! These helpers operate on CPU snapshots/staging, never live DMA references.
//! The device owner must acquire before snapshotting, publish data before tail,
//! and release head only after copying a complete message into owned storage.
#![forbid(unsafe_code)]

#[cfg(test)]
pub const DESCRIPTOR_BYTES: usize = 64;
pub const MAX_MESSAGE_WORDS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error { Geometry, Status, Ownership, Full, Truncated, Header, Bounds }

#[derive(Debug, Clone, Copy)]
pub struct Descriptor { pub head: u32, pub tail: u32, pub status: u32 }

impl Descriptor {
    /// Read only protocol fields. Reserved descriptor bytes are not host state.
    #[cfg(test)]
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() != DESCRIPTOR_BYTES { return Err(Error::Bounds); }
        let word = |offset| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
        Ok(Self { head: word(0), tail: word(4), status: word(8) })
    }

    fn used(self, words: usize) -> Result<usize, Error> {
        if words < 3 || words > u32::MAX as usize
            || self.head as usize >= words || self.tail as usize >= words {
            return Err(Error::Geometry);
        }
        if self.status != 0 { return Err(Error::Status); }
        Ok((self.tail as usize + words - self.head as usize) % words)
    }
}

/// Build an H2G request in caller-owned storage; no fence allocation or waiting.
/// The owner must keep fence IDs unique among outstanding requests.
pub fn request(out: &mut [u32], fence: u16, action: u16, data0: u16,
               payload: &[u32], fast: bool) -> Result<usize, Error> {
    let count = payload.len().checked_add(2).ok_or(Error::Bounds)?;
    if count > MAX_MESSAGE_WORDS || out.len() < count { return Err(Error::Bounds); }
    if data0 > 0xfff { return Err(Error::Header); }
    out[0] = (u32::from(fence) << 16) | (count as u32 - 1);
    out[1] = (if fast { 2 << 28 } else { 0 }) | (u32::from(data0) << 16) | u32::from(action);
    out[2..count].copy_from_slice(payload);
    Ok(count)
}

fn message_size(header: u32) -> Result<usize, Error> {
    // Only HXG format 0, reserved bits zero, at least one HXG header.
    if header & 0xff00 != 0 || header & 0xff == 0 { return Err(Error::Header); }
    Ok((header & 0xff) as usize + 1)
}

/// Stage a complete H2G packet. Returns the tail to publish after DMA visibility.
/// One dword remains unused so head == tail always means empty. On any error
/// the ring is unchanged. The local tail guards our exclusively owned field.
#[cfg(test)]
pub fn stage(ring: &mut [u32], descriptor: Descriptor, local_tail: u32,
             packet: &[u32]) -> Result<u32, Error> {
    let used = descriptor.used(ring.len())?;
    if descriptor.tail != local_tail { return Err(Error::Ownership); }
    let header = *packet.first().ok_or(Error::Header)?;
    if message_size(header)? != packet.len() { return Err(Error::Header); }
    let hxg = packet[1];
    if hxg >> 28 != 0 && hxg >> 28 != 2 { return Err(Error::Header); }
    if packet.len() > ring.len() - used - 1 { return Err(Error::Full); }
    for (i, word) in packet.iter().enumerate() {
        let index = (local_tail as usize + i) % ring.len();
        ring[index] = *word;
    }
    Ok(((local_tail as usize + packet.len()) % ring.len()) as u32)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyKind { Event, Busy, Retry, Failure, Success }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reply {
    pub fence: u16,
    pub kind: ReplyKind,
    /// HXG data0 or event action/data0; interpretation belongs to the action.
    pub data: u32,
    pub words: usize,
    pub next_head: u32,
}

/// Decode a G2H snapshot without consuming anything on empty/error. Returns
/// the head the owner may publish once the copied packet has been handled.
/// Busy and Retry are distinct from successful completion; events need not
/// correspond to a pending request fence.
pub fn receive(ring: &[u32], descriptor: Descriptor, local_head: u32,
               out: &mut [u32]) -> Result<Option<Reply>, Error> {
    let used = descriptor.used(ring.len())?;
    if descriptor.head != local_head { return Err(Error::Ownership); }
    if used == 0 { return Ok(None); }
    let at = |i| ring[(local_head as usize + i) % ring.len()];
    let header = at(0);
    let count = message_size(header)?;
    if count > used { return Err(Error::Truncated); }
    if out.len() < count { return Err(Error::Bounds); }
    let hxg = at(1);
    if hxg & (1 << 31) == 0 { return Err(Error::Header); }
    let kind = match (hxg >> 28) & 7 {
        1 => ReplyKind::Event, 3 => ReplyKind::Busy, 5 => ReplyKind::Retry,
        6 => ReplyKind::Failure, 7 => ReplyKind::Success,
        _ => return Err(Error::Header),
    };
    if matches!(kind, ReplyKind::Busy | ReplyKind::Retry | ReplyKind::Failure) && count != 2 {
        return Err(Error::Header);
    }
    for (i, word) in out[..count].iter_mut().enumerate() { *word = at(i); }
    Ok(Some(Reply { fence: (header >> 16) as u16, kind, data: hxg & 0x0fff_ffff,
        words: count, next_head: ((local_head as usize + count) % ring.len()) as u32 }))
}
