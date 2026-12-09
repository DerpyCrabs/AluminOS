//! Incremental gzip member decoding. The caller owns the output budget.
use crate::Error;
use alloc::vec::Vec;
use miniz_oxide::{
    DataFormat, MZError, MZFlush, MZStatus,
    inflate::stream::{InflateState, inflate},
};

enum Phase {
    Header,
    ExtraLength,
    Extra,
    Name,
    Comment,
    HeaderCrc,
    Deflate,
    Trailer,
    End,
}

pub(crate) struct Decoder {
    stream: Vec<InflateState>,
    phase: Phase,
    flags: u8,
    field: [u8; 10],
    pos: usize,
    extra: usize,
    checksum: crc32fast::Hasher,
    size: u32,
}

impl Decoder {
    pub(crate) fn try_new() -> Result<Self, Error> {
        let mut stream = Vec::new();
        stream.try_reserve_exact(1).map_err(|_| Error::Limit)?;
        stream.push(InflateState::new(DataFormat::Raw));
        Ok(Self {
            stream,
            phase: Phase::Header,
            flags: 0,
            field: [0; 10],
            pos: 0,
            extra: 0,
            checksum: crc32fast::Hasher::new(),
            size: 0,
        })
    }

    fn next_field(&mut self) {
        self.pos = 0;
        for (bit, phase) in [
            (4, Phase::ExtraLength),
            (8, Phase::Name),
            (16, Phase::Comment),
            (2, Phase::HeaderCrc),
        ] {
            if self.flags & bit != 0 {
                self.flags &= !bit;
                self.phase = phase;
                return;
            }
        }
        self.checksum.reset();
        self.phase = Phase::Deflate;
    }

    pub(crate) fn read(
        &mut self,
        input: &[u8],
        output: &mut [u8],
    ) -> Result<(usize, usize), Error> {
        let mut used = 0;
        loop {
            if matches!(self.phase, Phase::Deflate) {
                let result = inflate(&mut self.stream[0], &input[used..], output, MZFlush::None);
                match result.status {
                    Ok(MZStatus::StreamEnd) => {
                        self.phase = Phase::Trailer;
                        self.pos = 0;
                    }
                    Ok(MZStatus::Ok) => {}
                    Err(MZError::Buf) if used == input.len() => return Ok((used, 0)),
                    _ => return Err(Error::Invalid),
                }
                used += result.bytes_consumed;
                self.checksum.update(&output[..result.bytes_written]);
                self.size = self.size.wrapping_add(result.bytes_written as u32);
                if result.bytes_written != 0 || used == input.len() {
                    return Ok((used, result.bytes_written));
                }
                if result.bytes_consumed == 0 && matches!(self.phase, Phase::Deflate) {
                    return Err(Error::Invalid);
                }
                continue;
            }
            let Some(&byte) = input.get(used) else {
                return Ok((used, 0));
            };
            if matches!(self.phase, Phase::End) {
                self.stream[0].reset(DataFormat::Raw);
                self.phase = Phase::Header;
                self.checksum.reset();
                self.pos = 0;
                self.size = 0;
            }
            used += 1;
            if !matches!(self.phase, Phase::HeaderCrc | Phase::Trailer) {
                self.checksum.update(&[byte]);
            }
            match self.phase {
                Phase::Header | Phase::ExtraLength | Phase::HeaderCrc | Phase::Trailer => {
                    self.field[self.pos] = byte;
                    self.pos += 1;
                    match self.phase {
                        Phase::Header if self.pos == 10 => {
                            if self.field[..3] != [31, 139, 8] || self.field[3] & 0xe0 != 0 {
                                return Err(Error::Invalid);
                            }
                            self.flags = self.field[3];
                            self.next_field();
                        }
                        Phase::ExtraLength if self.pos == 2 => {
                            self.extra =
                                u16::from_le_bytes([self.field[0], self.field[1]]) as usize;
                            if self.extra == 0 {
                                self.next_field();
                            } else {
                                self.phase = Phase::Extra;
                            }
                        }
                        Phase::HeaderCrc if self.pos == 2 => {
                            if self.checksum.clone().finalize() as u16
                                != u16::from_le_bytes([self.field[0], self.field[1]])
                            {
                                return Err(Error::Invalid);
                            }
                            self.next_field();
                        }
                        Phase::Trailer if self.pos == 8 => {
                            if self.field[..4] != self.checksum.clone().finalize().to_le_bytes()
                                || self.field[4..8] != self.size.to_le_bytes()
                            {
                                return Err(Error::Invalid);
                            }
                            self.phase = Phase::End;
                        }
                        _ => {}
                    }
                }
                Phase::Extra => {
                    self.extra -= 1;
                    if self.extra == 0 {
                        self.next_field();
                    }
                }
                Phase::Name | Phase::Comment => {
                    if byte == 0 {
                        self.next_field();
                    }
                }
                Phase::End | Phase::Deflate => unreachable!(),
            }
        }
    }

    pub(crate) fn finish(&self) -> Result<(), Error> {
        if matches!(self.phase, Phase::End) {
            Ok(())
        } else {
            Err(Error::Incomplete)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // gzip member for "hello", including CRC32 and the original size.
    const MEMBER: &[u8] = &[
        31, 139, 8, 0, 0, 0, 0, 0, 0, 3, 203, 72, 205, 201, 201, 7, 0, 134, 166, 16, 54, 5, 0, 0, 0,
    ];

    #[test]
    fn optional_header_fields_can_cross_network_records() {
        let mut member = MEMBER[..10].to_vec();
        member[3] = 0x1e;
        member.extend_from_slice(b"\x03\x00abcname\x00comment\x00");
        let crc = crc32fast::hash(&member) as u16;
        member.extend_from_slice(&crc.to_le_bytes());
        let end_header = member.len();
        member.extend_from_slice(&MEMBER[10..]);
        let mut decoder = Decoder::try_new().unwrap();
        let mut data = alloc::vec::Vec::new();
        for byte in &member {
            let mut input = core::slice::from_ref(byte);
            while !input.is_empty() {
                let mut output = [0; 8];
                let (used, written) = decoder.read(input, &mut output).unwrap();
                assert!(used != 0 || written != 0);
                input = &input[used..];
                data.extend_from_slice(&output[..written]);
            }
        }
        decoder.finish().unwrap();
        assert_eq!(data, b"hello");
        member[end_header - 1] ^= 1;
        assert_eq!(
            Decoder::try_new().unwrap().read(&member, &mut [0; 8]),
            Err(Error::Invalid)
        );
    }

    #[test]
    fn split_members_respect_output_credit_and_validate_the_trailer() {
        let mut decoder = Decoder::try_new().unwrap();
        let mut decoded = alloc::vec::Vec::new();
        for byte in MEMBER.iter().chain(MEMBER) {
            let mut input = core::slice::from_ref(byte);
            loop {
                let mut output = [0; 1];
                let (used, written) = decoder.read(input, &mut output).unwrap();
                input = &input[used..];
                decoded.extend_from_slice(&output[..written]);
                if written == 0 && input.is_empty() {
                    break;
                }
                assert!(used != 0 || written != 0);
            }
        }
        assert_eq!(decoded, b"hellohello");
        decoder.finish().unwrap();
        let mut corrupt = MEMBER.to_vec();
        corrupt[17] ^= 1;
        let (used, _) = decoder.read(&corrupt, &mut [0; 8]).unwrap();
        assert_eq!(
            decoder.read(&corrupt[used..], &mut [0; 8]),
            Err(Error::Invalid)
        );
        let mut truncated = Decoder::try_new().unwrap();
        truncated.read(&MEMBER[..24], &mut [0; 8]).unwrap();
        assert_eq!(truncated.finish(), Err(Error::Incomplete));
    }
}

/// Network sessions drain decoded data before reading another TLS batch.
/// This bounds retained compressed input and allows the HTTP owner to pause a
/// highly compressible response between output chunks.
pub(crate) struct ContentResponse {
    framing: crate::Response,
    pending: alloc::collections::VecDeque<crate::Event>,
    offset: usize,
    decoder: Option<Decoder>,
    remaining: usize,
    complete: bool,
    bodyless: bool,
}

impl ContentResponse {
    pub(crate) fn new(limit: usize, head: bool) -> Self {
        let mut framing = crate::Response::new(limit, head);
        framing.allow_gzip = true;
        Self {
            framing,
            pending: Default::default(),
            offset: 0,
            decoder: None,
            remaining: limit,
            complete: false,
            bodyless: head,
        }
    }

    pub(crate) fn feed(&mut self, input: &[u8]) -> Result<alloc::vec::Vec<crate::Event>, Error> {
        let events = self.framing.feed(input)?;
        self.pending.try_reserve(events.len()).map_err(|_| Error::Limit)?;
        self.pending.extend(events);
        self.drain()
    }

    pub(crate) fn needs_drain(&self) -> bool {
        !self.pending.is_empty()
    }
    pub(crate) fn complete(&self) -> bool {
        self.complete
    }
    pub(crate) fn framed(&self) -> bool {
        self.framing.complete()
    }
    pub(crate) fn eof(&mut self) -> Result<(), Error> {
        self.framing.eof()
    }

    pub(crate) fn drain(&mut self) -> Result<alloc::vec::Vec<crate::Event>, Error> {
        use crate::Event;
        let mut events = alloc::vec::Vec::new();
        while let Some(event) = self.pending.front() {
            match event {
                Event::Headers { status, headers } => {
                    if !self.bodyless
                        && !matches!(status, 204 | 304)
                        && headers.iter().any(|h| {
                            h.name.eq_ignore_ascii_case(b"content-encoding")
                                && (h.value.eq_ignore_ascii_case(b"gzip")
                                    || h.value.eq_ignore_ascii_case(b"x-gzip"))
                        })
                    {
                        self.decoder = Some(Decoder::try_new()?);
                    }
                }
                Event::Body(bytes) if self.decoder.is_some() => {
                    let mut output = Vec::new();
                    output.try_reserve_exact(aluminos_tls::MAX_PLAINTEXT).map_err(|_| Error::Limit)?;
                    output.resize(aluminos_tls::MAX_PLAINTEXT, 0);
                    let (used, written) = self
                        .decoder
                        .as_mut()
                        .unwrap()
                        .read(&bytes[self.offset..], &mut output)?;
                    self.offset += used;
                    self.remaining = self.remaining.checked_sub(written).ok_or(Error::Limit)?;
                    if self.offset == bytes.len() && written < output.len() {
                        self.pending.pop_front();
                        self.offset = 0;
                    } else if used == 0 && written == 0 {
                        return Err(Error::Invalid);
                    }
                    if written != 0 {
                        output.truncate(written);
                        crate::push(&mut events, Event::Body(output))?;
                        break;
                    }
                    continue;
                }
                Event::Complete => {
                    if let Some(decoder) = &self.decoder {
                        decoder.finish()?;
                    }
                    self.complete = true;
                }
                Event::Body(_) => {}
            }
            crate::push(&mut events, self.pending.pop_front().ok_or(Error::Invalid)?)?;
        }
        Ok(events)
    }
}
