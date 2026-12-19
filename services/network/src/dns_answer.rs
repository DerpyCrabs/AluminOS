//! The canonical names and addresses used for a browser destination decision
//! must come from the same resolver response.
use alloc::{string::String, vec::Vec};
use crate::{DnsQuery, Error, net_ffi};
use smoltcp::{
    iface::{SocketHandle, SocketSet},
    socket::{Socket, udp},
    wire::{IpEndpoint, Ipv4Address},
};

#[derive(Debug, PartialEq, Eq)]
pub struct DestinationAnswer {
    pub aliases: Vec<String>,
    pub addresses: Vec<[u8; 4]>,
}

/// The caller matches the resolver endpoint and local UDP port. Mismatched
/// transactions and questions leave the query pending.
pub fn parse(bytes: &[u8], transaction: u16, requested: &str) -> Result<Option<DestinationAnswer>, Error> {
    let mut names = [0; 16 * 254];
    let mut ips = [[0; 4]; 256];
    let answer = net_ffi::np_dns_answer(bytes, transaction, requested.as_bytes(), &mut names, ips.as_flattened_mut());
    match answer.status {
        0 => return Ok(None),
        1 => {}
        3 => return Err(Error::Capacity),
        _ => return Err(Error::DnsFailed),
    }

    let mut aliases = Vec::new();
    aliases.try_reserve_exact(answer.aliases).map_err(|_| Error::Capacity)?;
    let mut remaining = names.as_slice();
    for _ in 0..answer.aliases {
        let (&len, rest) = remaining.split_first().ok_or(Error::DnsFailed)?;
        let (name, next) = rest.split_at_checked(usize::from(len)).ok_or(Error::DnsFailed)?;
        let mut alias = String::new();
        alias.try_reserve_exact(name.len()).map_err(|_| Error::Capacity)?;
        alias.push_str(core::str::from_utf8(name).map_err(|_| Error::DnsFailed)?);
        aliases.push(alias);
        remaining = next;
    }
    let mut addresses = Vec::new();
    addresses.try_reserve_exact(answer.addresses).map_err(|_| Error::Capacity)?;
    addresses.extend_from_slice(&ips[..answer.addresses]);
    Ok(Some(DestinationAnswer { aliases, addresses }))
}

pub(crate) struct Query {
    pub id: DnsQuery,
    pub socket: SocketHandle,
    timer: net_ffi::NpRetry,
    peer: IpEndpoint,
    question: Vec<u8>,
    host: String,
    transaction: u16,
    pub result: Option<Result<DestinationAnswer, Error>>,
}

impl Query {
    pub fn start(sockets: &mut SocketSet<'static>, id: DnsQuery, seed: u64, server: [u8; 4],
        host: &str, now: u64) -> Result<Self, Error> {
        let mut bound = Vec::new();
        for (_, socket) in sockets.iter() {
            if let Socket::Udp(udp) = socket {
                bound.try_reserve(1).map_err(|_| Error::Capacity)?;
                bound.push(udp.endpoint().port);
            }
        }
        let mut question = Vec::new();
        question.try_reserve_exact(host.len() + 18).map_err(|_| Error::Capacity)?;
        question.resize(host.len() + 18, 0);
        let query = net_ffi::np_dns_question(seed, id.0, host.as_bytes(), &bound, &mut question);
        if query.length == 0 { return Err(Error::Capacity); }
        question.truncate(query.length);
        let peer = IpEndpoint::new(Ipv4Address::from(server).into(), 53);
        let buffer = |size| udp::PacketBuffer::new(alloc::vec![udp::PacketMetadata::EMPTY; 2], alloc::vec![0; size]);
        let mut socket = udp::Socket::new(buffer(4096), buffer(question.len()));
        socket.bind(query.local).map_err(|_| Error::InvalidEndpoint)?;
        socket.send_slice(&question, peer).map_err(|_| Error::Capacity)?;
        Ok(Self { id, socket: sockets.add(socket), timer: net_ffi::np_dns_start(now), peer,
            question, host: host.into(), transaction: query.transaction, result: None })
    }

    pub fn deadline(&self) -> u64 { self.timer.deadline }

    pub fn poll(&mut self, sockets: &mut SocketSet<'static>, now: u64) {
        if self.result.is_some() || now >= self.timer.deadline { return; }
        let socket = sockets.get_mut::<udp::Socket>(self.socket);
        while let Ok((packet, source)) = socket.recv() {
            if source.endpoint != self.peer { continue; }
            match parse(packet, self.transaction, &self.host) {
                Ok(None) => continue,
                result => {
                    self.result = Some(result.and_then(|answer| answer.ok_or(Error::DnsFailed)));
                    return;
                }
            }
        }
        self.timer = net_ffi::np_dns_retry(self.timer, now, socket.send_queue() == 0, false);
        if self.timer.resend && socket.send_slice(&self.question, self.peer).is_ok() {
            self.timer = net_ffi::np_dns_retry(self.timer, now, false, true);
        }
    }

    pub fn next_wake(&self) -> Option<u64> {
        self.result.is_none().then_some(self.timer.wake)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cname_targets_with_underscores_are_accepted() {
        // Minimal DNS response: store.steampowered.com -> _edge.cdn.example -> 198.51.100.7
        let mut pkt = Vec::new();
        pkt.extend_from_slice(&0x1234u16.to_be_bytes()); // txid
        pkt.extend_from_slice(&0x8180u16.to_be_bytes()); // standard response, no error
        pkt.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT=1
        pkt.extend_from_slice(&2u16.to_be_bytes()); // ANCOUNT=2
        pkt.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT=0
        pkt.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT=0
        let qname_off = pkt.len() as u16;
        for label in ["store", "steampowered", "com"] {
            pkt.push(label.len() as u8);
            pkt.extend_from_slice(label.as_bytes());
        }
        pkt.push(0);
        pkt.extend_from_slice(&1u16.to_be_bytes()); // QTYPE=A
        pkt.extend_from_slice(&1u16.to_be_bytes()); // QCLASS=IN
        // Answer 1: CNAME -> _edge.cdn.example
        pkt.extend_from_slice(&(0xc000u16 | qname_off).to_be_bytes());
        pkt.extend_from_slice(&5u16.to_be_bytes()); // TYPE=CNAME
        pkt.extend_from_slice(&1u16.to_be_bytes()); // CLASS=IN
        pkt.extend_from_slice(&60u32.to_be_bytes()); // TTL
        let mut cname = Vec::new();
        for label in ["_edge", "cdn", "example"] {
            cname.push(label.len() as u8);
            cname.extend_from_slice(label.as_bytes());
        }
        cname.push(0);
        pkt.extend_from_slice(&(cname.len() as u16).to_be_bytes());
        let cname_off = pkt.len() as u16;
        pkt.extend_from_slice(&cname);
        // Answer 2: A for _edge.cdn.example -> 198.51.100.7
        pkt.extend_from_slice(&(0xc000u16 | cname_off).to_be_bytes());
        pkt.extend_from_slice(&1u16.to_be_bytes()); // TYPE=A
        pkt.extend_from_slice(&1u16.to_be_bytes()); // CLASS=IN
        pkt.extend_from_slice(&60u32.to_be_bytes()); // TTL
        pkt.extend_from_slice(&4u16.to_be_bytes()); // RDLENGTH
        pkt.extend_from_slice(&[198, 51, 100, 7]);

        let ans = parse(&pkt, 0x1234, "store.steampowered.com").unwrap().unwrap();
        assert_eq!(ans.aliases, alloc::vec!["_edge.cdn.example"]);
        assert_eq!(ans.addresses, alloc::vec![[198, 51, 100, 7]]);
    }
}
