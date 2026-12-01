//! One outstanding SNTPv4 exchange to an explicitly configured IPv4 peer.
use super::{Error, Ipv4Address, SocketHandle, SocketSet};
use alloc::vec::Vec;
use smoltcp::{socket::udp, wire::IpEndpoint};

const RETRY_MS: u64 = 16_000;
const MAX_RTT_MS: u64 = 4_000;
const REFRESH_MS: u64 = 3_600_000;

pub(super) struct Client {
    handle: SocketHandle,
    peer: IpEndpoint,
    request: Option<(u64, u64)>,
    pub(super) next_ms: u64,
    nonce: fn() -> Option<u64>,
    publish: fn(u64, u64),
}

fn buffer() -> Result<udp::PacketBuffer<'static>, Error> {
    let mut metadata = Vec::new();
    metadata.try_reserve_exact(1).map_err(|_| Error::Capacity)?;
    metadata.push(udp::PacketMetadata::EMPTY);
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(512).map_err(|_| Error::Capacity)?;
    bytes.resize(512, 0);
    Ok(udp::PacketBuffer::new(metadata, bytes))
}

impl Client {
    pub(super) fn new(sockets: &mut SocketSet<'static>, server: [u8; 4], seed: u64,
        nonce: fn() -> Option<u64>, publish: fn(u64, u64)) -> Result<Self, Error> {
        if !super::unicast(server) { return Err(Error::InvalidEndpoint); }
        let mut socket = udp::Socket::new(buffer()?, buffer()?);
        socket.bind(49152 + (seed as u16 & 0x3fff)).map_err(|_| Error::InvalidEndpoint)?;
        Ok(Self {
            handle: sockets.add(socket), peer: IpEndpoint::new(Ipv4Address::from(server).into(), 123),
            request: None, next_ms: 0, nonce, publish,
        })
    }

    pub(super) fn poll(&mut self, sockets: &mut SocketSet<'static>, now: u64, configured: bool) {
        let socket = sockets.get_mut::<udp::Socket>(self.handle);
        if let Ok((packet, source)) = socket.recv()
            && source.endpoint == self.peer
            && let Some((cookie, sent)) = self.request
            && let Some(rtt) = now.checked_sub(sent).filter(|rtt| *rtt <= MAX_RTT_MS)
            && let Some(unix_ms) = reply(packet, cookie) {
            (self.publish)(unix_ms + rtt / 2, now);
            self.request = None;
            self.next_ms = now.saturating_add(REFRESH_MS);
        }
        if now < self.next_ms { return; }
        self.request = None;
        self.next_ms = now.saturating_add(RETRY_MS);
        if !configured { return; }
        let Some(cookie) = (self.nonce)().filter(|n| *n != 0) else { return; };
        let mut request = [0; 48];
        request[0] = 4 << 3 | 3;
        request[40..48].copy_from_slice(&cookie.to_be_bytes());
        if socket.send_slice(&request, self.peer).is_ok() { self.request = Some((cookie, now)); }
    }
}

fn reply(packet: &[u8], cookie: u64) -> Option<u64> {
    if packet.len() < 48 || packet[0] >> 6 == 3 || (packet[0] >> 3) & 7 != 4
        || packet[0] & 7 != 4 || !(1..=15).contains(&packet[1])
        || packet[24..32] != cookie.to_be_bytes() || packet[32..40] == [0; 8] { return None; }
    let timestamp = u64::from_be_bytes(packet[40..48].try_into().ok()?);
    if timestamp == 0 { return None; }
    // Unfold NTP eras over the representable Unix u32 seconds interval.
    let seconds = ((timestamp >> 32) as u32).wrapping_sub(2_208_988_800);
    Some(u64::from(seconds) * 1000 + ((u64::from(timestamp as u32) * 1000) >> 32))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn response_validates_mode_origin_stratum_and_era_rollover() {
        let mut reply_bytes = [0; 48];
        reply_bytes[0] = 0x24;
        reply_bytes[1] = 2;
        reply_bytes[24..32].copy_from_slice(&123u64.to_be_bytes());
        reply_bytes[32..40].copy_from_slice(&7u64.to_be_bytes());
        reply_bytes[40..48].copy_from_slice(&0x8000_0000u64.to_be_bytes());
        assert_eq!(reply(&reply_bytes, 123), Some(2_085_978_496_500));
        assert_eq!(reply(&reply_bytes, 124), None);
        for (byte, value) in [(0, 0xe4), (0, 0x23), (1, 0), (1, 16)] {
            let mut bad = reply_bytes;
            bad[byte] = value;
            assert_eq!(reply(&bad, 123), None);
        }
    }
}
