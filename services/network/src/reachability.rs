//! Compare paths to the same destination using DNS and a TCP handshake.
//! A check sends no application data. Its socket and query belong to one Network.
use crate::{Connection, DnsQuery, Endpoint, Network, State, net_ffi};

// Actions and results defined by np_probe in c_abi.derp.
const START: u32 = 1;
const LOOKUP: u32 = 2;
const CONNECT: u32 = 3;
const STATE: u32 = 4;
const CLOSE: u32 = 5;

const SUCCESS: u32 = 1;
const PENDING: u32 = 2;
const FAILED: u32 = 3;
const CLOSING: u32 = 4;

#[derive(Default)]
pub struct Reachability {
    probe: net_ffi::NpProbe,
}

impl Reachability {
    pub fn reachable(&self) -> Option<bool> {
        match self.probe.reachable {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        }
    }

    /// Poll after the interface has processed packets. The caller retains the
    /// same target for both paths throughout the comparison.
    pub fn poll(&mut self, network: &mut Network, host: &str, port: u16, dns: [u8; 4], now: u64) -> Option<u64> {
        let lease = network.ipv4_configuration().and_then(|c| {
            let address = u64::from(u32::from_be_bytes(c.address));
            let gateway = u64::from(u32::from_be_bytes(c.gateway?));
            Some((address << 32) | gateway)
        });
        let mut resolved = None;
        let mut status = 0;
        let mut id = 0;
        loop {
            self.probe = net_ffi::np_probe(self.probe, lease.is_some(), lease.unwrap_or_default(), now, status, id);
            let probe = self.probe;
            match probe.cleanup {
                1 => { let _ = network.cancel_resolve(DnsQuery(probe.retired)); }
                2 => { let _ = network.release(Connection(probe.retired)); }
                _ => {}
            }
            (status, id) = match probe.action {
                0 => return probe.configured.then_some(probe.wake),
                START => match network.start_resolve_ipv4(dns, host, now) {
                    Ok(query) => (SUCCESS, query.0),
                    Err(_) => (FAILED, 0),
                },
                LOOKUP => match network.resolve_result(DnsQuery(probe.handle), now) {
                    Ok(Some(address)) => {
                        resolved = Some(address);
                        (SUCCESS, 0)
                    }
                    Ok(None) => (PENDING, 0),
                    Err(_) => (FAILED, 0),
                },
                CONNECT => {
                    let address = resolved.expect("connect requires a DNS result");
                    match network.connect(Endpoint { address, port }, now) {
                        Ok(connection) => (SUCCESS, connection.0),
                        Err(_) => (FAILED, 0),
                    }
                }
                STATE => match network.state(Connection(probe.handle)) {
                    Ok(State::Connected) => (SUCCESS, 0),
                    Ok(State::Connecting) => (PENDING, 0),
                    Ok(State::Closing) => (CLOSING, 0),
                    _ => (FAILED, 0),
                },
                CLOSE => match network.close(Connection(probe.handle)) {
                    Ok(()) => (SUCCESS, 0),
                    Err(_) => (FAILED, 0),
                },
                _ => unreachable!("invalid np_probe action"),
            };
        }
    }
}
