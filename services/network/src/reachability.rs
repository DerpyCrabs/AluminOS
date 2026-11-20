//! Compare paths to the same destination using DNS and a TCP handshake.
//! A check sends no application data. Its socket and query belong to one Network.
use crate::{Connection, DnsQuery, Endpoint, Network, State};

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Resolving(DnsQuery),
    Connecting(Connection),
    Closing(Connection),
}

#[derive(Default)]
pub struct Reachability {
    phase: Phase,
    lease: Option<([u8; 4], [u8; 4])>,
    deadline: u64,
    reachable: Option<bool>,
}

impl Reachability {
    pub fn reachable(&self) -> Option<bool> { self.reachable }

    fn clear(&mut self, network: &mut Network) {
        match core::mem::take(&mut self.phase) {
            Phase::Resolving(id) => { let _ = network.cancel_resolve(id); }
            Phase::Connecting(id) | Phase::Closing(id) => { let _ = network.release(id); }
            Phase::Idle => {}
        }
    }

    /// Poll after the interface has processed packets. The caller retains the
    /// same target for both paths throughout the comparison.
    pub fn poll(&mut self, network: &mut Network, host: &str, port: u16, dns: [u8; 4], now: u64) -> Option<u64> {
        let lease = network.ipv4_configuration().and_then(|c| Some((c.address, c.gateway?)));
        if self.lease != lease {
            self.clear(network);
            self.lease = lease;
            self.reachable = None;
            self.deadline = now;
        }
        lease?;
        let result = match self.phase {
            Phase::Idle => {
                if now < self.deadline { return Some(self.deadline); }
                match network.start_resolve_ipv4(dns, host, now) {
                    Ok(id) => {
                        self.phase = Phase::Resolving(id);
                        self.deadline = now.saturating_add(5_000);
                        return Some(now);
                    }
                    Err(_) => false,
                }
            }
            Phase::Resolving(id) => match network.resolve_result(id, now) {
                Ok(None) if now < self.deadline => return Some(self.deadline),
                Ok(Some(address)) => {
                    self.phase = Phase::Idle; // resolve_result consumed the query
                    match network.connect(Endpoint { address, port }, now) {
                        Ok(id) => {
                            self.phase = Phase::Connecting(id);
                            self.deadline = now.saturating_add(5_000);
                            return Some(now);
                        }
                        Err(_) => false,
                    }
                }
                _ => false,
            },
            Phase::Connecting(id) => match network.state(id) {
                Ok(State::Connected) => {
                    self.reachable = Some(true);
                    if network.close(id).is_ok() {
                        self.phase = Phase::Closing(id);
                        self.deadline = now.saturating_add(1_000);
                        return Some(now);
                    }
                    true
                },
                Ok(State::Connecting) if now < self.deadline => return Some(self.deadline),
                _ => false,
            },
            Phase::Closing(id) => match network.state(id) {
                Ok(State::Closing) if now < self.deadline => return Some(self.deadline),
                _ => true,
            },
        };
        self.clear(network);
        self.reachable = Some(result);
        self.deadline = now.saturating_add(if result { 30_000 } else { 5_000 });
        Some(self.deadline)
    }
}
