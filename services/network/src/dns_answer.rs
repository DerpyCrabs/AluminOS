//! The canonical names and addresses used for a browser destination decision
//! must come from the same resolver response.
use alloc::{string::String, vec::Vec};
use smoltcp::wire::{
    DnsFlags, DnsOpcode, DnsPacket, DnsQueryType, DnsQuestion, DnsRcode, DnsRecord, DnsRecordData,
};
use crate::Error;

#[derive(Debug, PartialEq, Eq)]
pub struct DestinationAnswer {
    pub aliases: Vec<String>,
    pub addresses: Vec<[u8; 4]>,
}

fn hostname(packet: &DnsPacket<&[u8]>, encoded: &[u8]) -> Result<String, Error> {
    let mut name = String::new();
    for label in packet.parse_name(encoded) {
        let label = label.map_err(|_| Error::DnsFailed)?;
        if !label.first().is_some_and(u8::is_ascii_alphanumeric)
            || !label.last().is_some_and(u8::is_ascii_alphanumeric)
            || !label.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
            || name.len() + usize::from(!name.is_empty()) + label.len() > 253
        {
            return Err(Error::DnsFailed);
        }
        name.try_reserve(label.len() + 1).map_err(|_| Error::Capacity)?;
        if !name.is_empty() { name.push('.'); }
        for c in label { name.push(char::from(c.to_ascii_lowercase())); }
    }
    if name.is_empty() { return Err(Error::DnsFailed); }
    Ok(name)
}

/// The caller matches the resolver endpoint and local UDP port. Mismatched
/// transactions and questions leave the query pending.
pub fn parse(bytes: &[u8], transaction: u16, requested: &str) -> Result<Option<DestinationAnswer>, Error> {
    let packet = DnsPacket::new_checked(bytes).map_err(|_| Error::DnsFailed)?;
    if packet.transaction_id() != transaction || !packet.flags().contains(DnsFlags::RESPONSE)
        || packet.opcode() != DnsOpcode::Query || packet.question_count() != 1
    {
        return Ok(None);
    }
    let (records, question) = DnsQuestion::parse(packet.payload()).map_err(|_| Error::DnsFailed)?;
    let original = hostname(&packet, question.name)?;
    if question.type_ != DnsQueryType::A || !original.eq_ignore_ascii_case(requested.trim_end_matches('.')) {
        return Ok(None);
    }
    if packet.flags().contains(DnsFlags::TRUNCATED) || packet.rcode() != DnsRcode::NoError {
        return Err(Error::DnsFailed);
    }
    let mut result = DestinationAnswer { aliases: Vec::new(), addresses: Vec::new() };
    loop {
        let current = result.aliases.last().unwrap_or(&original);
        let mut alias = None;
        let mut remaining = records;
        for _ in 0..packet.answer_record_count() {
            let (rest, record) = DnsRecord::parse(remaining).map_err(|_| Error::DnsFailed)?;
            remaining = rest;
            if hostname(&packet, record.name)? != *current { continue; }
            match record.data {
                DnsRecordData::Cname(encoded) => {
                    let target = hostname(&packet, encoded)?;
                    if alias.as_ref().is_some_and(|existing| existing != &target) { return Err(Error::DnsFailed); }
                    alias = Some(target);
                }
                DnsRecordData::A(ip) if super::unicast(ip.octets()) && !result.addresses.contains(&ip.octets()) => {
                    if result.addresses.len() == 256 { return Err(Error::DnsFailed); }
                    result.addresses.try_reserve(1).map_err(|_| Error::Capacity)?;
                    result.addresses.push(ip.octets());
                }
                _ => {}
            }
        }
        let Some(target) = alias else {
            return if result.addresses.is_empty() { Err(Error::DnsFailed) } else { Ok(Some(result)) };
        };
        if !result.addresses.is_empty() || result.aliases.len() == 16 || original == target || result.aliases.contains(&target) {
            return Err(Error::DnsFailed);
        }
        result.aliases.try_reserve(1).map_err(|_| Error::Capacity)?;
        result.aliases.push(target);
    }
}

use crate::{DnsQuery, DNS_TIMEOUT_MS};
use hmac::{Hmac, Mac};
use sha1::Sha1;
use smoltcp::{
    iface::{SocketHandle, SocketSet},
    socket::{Socket, udp},
    wire::{DnsRepr, IpEndpoint, Ipv4Address},
};

pub(crate) struct Query {
    pub id: DnsQuery,
    pub socket: SocketHandle,
    pub deadline: u64,
    peer: IpEndpoint,
    question: Vec<u8>,
    host: String,
    transaction: u16,
    retry_at: Option<u64>,
    interval: u64,
    pub result: Option<Result<DestinationAnswer, Error>>,
}

impl Query {
    pub fn start(sockets: &mut SocketSet<'static>, id: DnsQuery, seed: u64, server: [u8; 4],
        host: &str, now: u64) -> Result<Self, Error> {
        let mut mac = Hmac::<Sha1>::new_from_slice(&seed.to_ne_bytes()).expect("valid HMAC key");
        mac.update(b"AluminOS DNS query");
        mac.update(&id.0.to_be_bytes());
        let hash = mac.finalize().into_bytes();
        let transaction = u16::from_be_bytes([hash[0], hash[1]]);
        let start = u16::from_be_bytes([hash[2], hash[3]]) as usize;
        let port = (0..64511).map(|i| (1025 + (start + i) % 64511) as u16)
            .find(|port| !sockets.iter().any(|(_, s)| matches!(s, Socket::Udp(u) if u.endpoint().port == *port)))
            .ok_or(Error::Capacity)?;
        let mut encoded = Vec::new();
        encoded.try_reserve_exact(host.len() + 2).map_err(|_| Error::Capacity)?;
        for label in host.split('.') {
            encoded.push(label.len() as u8);
            encoded.extend_from_slice(label.as_bytes());
        }
        encoded.push(0);
        let repr = DnsRepr { transaction_id: transaction, opcode: DnsOpcode::Query,
            flags: DnsFlags::RECURSION_DESIRED, question: DnsQuestion { name: &encoded, type_: DnsQueryType::A } };
        let mut question = alloc::vec![0; repr.buffer_len()];
        repr.emit(&mut DnsPacket::new_unchecked(question.as_mut_slice()));
        let peer = IpEndpoint::new(Ipv4Address::from(server).into(), 53);
        let buffer = |size| udp::PacketBuffer::new(alloc::vec![udp::PacketMetadata::EMPTY; 2], alloc::vec![0; size]);
        let mut socket = udp::Socket::new(buffer(4096), buffer(question.len()));
        socket.bind(port).map_err(|_| Error::InvalidEndpoint)?;
        socket.send_slice(&question, peer).map_err(|_| Error::Capacity)?;
        Ok(Self { id, socket: sockets.add(socket), deadline: now + DNS_TIMEOUT_MS, peer,
            question, host: host.into(), transaction, retry_at: None, interval: 1000, result: None })
    }

    pub fn poll(&mut self, sockets: &mut SocketSet<'static>, now: u64) {
        if self.result.is_some() || now >= self.deadline { return; }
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
        // ARP and device backpressure can delay transmission. Start each
        // interval when the interface has actually consumed this datagram.
        if socket.send_queue() == 0 {
            match self.retry_at {
                None => self.retry_at = Some(now.saturating_add(self.interval)),
                Some(at) if now >= at => {
                    if socket.send_slice(&self.question, self.peer).is_ok() {
                        self.interval *= 2;
                        self.retry_at = None;
                    }
                }
                _ => {}
            }
        }
    }

    pub fn next_wake(&self) -> Option<u64> {
        self.result.is_none().then_some(self.retry_at.unwrap_or(self.deadline).min(self.deadline))
    }
}
