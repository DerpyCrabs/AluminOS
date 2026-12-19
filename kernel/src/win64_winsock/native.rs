//! Only the network owner can operate on these instance-local handles.
use super::*;
use aluminos_network::{
    Connection, DnsQuery, Endpoint, Error as NetError, ReceiveStatus, State, UdpSocket,
};

#[derive(Clone, Copy)]
enum Handle {
    Tcp(Connection),
    Udp(UdpSocket),
}

struct Owner {
    next: u64,
    handles: BTreeMap<u64, Handle>,
    queries: BTreeMap<u64, DnsQuery>,
    scratch: Vec<u8>,
}
static OWNER: Mutex<Owner> = Mutex::new(Owner {
    next: 1,
    handles: BTreeMap::new(),
    queries: BTreeMap::new(),
    scratch: Vec::new(),
});

fn error(e: NetError) -> u32 {
    wws_native_error(match e {
        NetError::InvalidEndpoint => 1,
        NetError::InvalidConfig => 2,
        NetError::WouldBlock => 3,
        NetError::Capacity => 4,
        NetError::Exhausted => 5,
        NetError::Closed => 6,
        NetError::DnsTimeout => 7,
        NetError::InvalidName => 8,
        NetError::DnsFailed => 9,
        _ => 10,
    })
}

fn endpoint(a: WwsAction) -> Endpoint {
    Endpoint {
        address: a.ip.to_be_bytes(),
        port: a.service,
    }
}

impl Owner {
    fn open(&mut self, net: &mut Network, a: WwsAction, now: u64) -> Result<(), NetError> {
        let token = self.next;
        self.next = token.checked_add(1).ok_or(NetError::Exhausted)?;
        let (handle, ip, service) = match a.kind {
            1 => {
                let id = net.connect(endpoint(a), now)?;
                let (ip, n) = net.tcp_endpoints(id).map_or((0, 0), |(local, _)| {
                    (u32::from_be_bytes(local.address), local.port)
                });
                (Handle::Tcp(id), ip, n)
            }
            2 => {
                let (id, n) = net.open_udp(a.local)?;
                (Handle::Udp(id), 0, n)
            }
            _ => (Handle::Tcp(net.listen(a.local)?), 0, a.local),
        };
        if wws_native_register(a.id, token, ip, service).error == 0 {
            self.handles.insert(token, handle);
        } else {
            match handle {
                Handle::Tcp(id) => {
                    let _ = net.release(id);
                }
                Handle::Udp(id) => {
                    let _ = net.close_udp(id);
                }
            }
        }
        Ok(())
    }

    fn listeners(&self, net: &Network) {
        let mut at = 0;
        loop {
            let a = wws_native_listener(at);
            if a.ticket == 0 {
                break;
            }
            at = a.ticket as usize;
            if let Some(&Handle::Tcp(id)) = self.handles.get(&a.token) {
                match net.state(id) {
                    Ok(State::Connecting) => continue,
                    Ok(State::Connected | State::Closing) => {
                        if let Some((_, remote)) = net.tcp_endpoints(id) {
                            wws_native_incoming(
                                a.id,
                                a.token,
                                u32::from_be_bytes(remote.address),
                                remote.port,
                                true,
                            );
                            continue;
                        }
                    }
                    _ => {}
                }
            }
            wws_native_incoming(a.id, a.token, 0, 0, false);
        }
    }

    fn poll(&mut self, net: &mut Network, a: WwsAction) -> Result<(), NetError> {
        let handle = *self
            .handles
            .get(&a.token)
            .ok_or(NetError::InvalidConnection)?;
        let b = &mut self.scratch;
        if a.kind == 5
            && let Handle::Tcp(id) = handle
        {
            net.close(id)?;
            wws_native_sent(a.id, a.token, 0, true);
        }
        if a.size != 0 {
            let tx = wws_native_outbound(a.token, b);
            if tx.kind != 0 {
                let bytes = &b[..tx.size];
                let sent = match handle {
                    Handle::Tcp(id) => net.write_some(id, bytes),
                    Handle::Udp(id) => net
                        .udp_send_to(id, endpoint(tx), bytes)
                        .map(|_| bytes.len()),
                };
                match sent {
                    Ok(n) => {
                        wws_native_sent(a.id, a.token, n, false);
                    }
                    Err(NetError::WouldBlock) => {}
                    Err(e) => return Err(e),
                }
            }
        }
        match handle {
            Handle::Tcp(id) => {
                let state = net.state(id)?;
                let mut eof = false;
                if a.capacity > 0 && state != State::Connecting {
                    let received = net.receive_with(id, a.capacity.min(65536), |bytes| {
                        wws_native_receive(a.id, a.token, 0, 0, bytes).value as usize
                    })?;
                    eof = matches!(received, ReceiveStatus::End);
                }
                let phase = match state {
                    State::Connecting => 4,
                    State::Connected | State::Closing => 5,
                    State::Failed => 6,
                    State::Closed => 7,
                };
                wws_native_update(
                    a.id,
                    a.token,
                    phase,
                    0,
                    net.write_ready(id, 1).unwrap_or(false),
                    eof,
                );
            }
            Handle::Udp(id) => {
                if a.capacity > 0
                    && let Some((remote, n)) = net.udp_recv_from(id, &mut b[..a.capacity])?
                {
                    wws_native_receive(
                        a.id,
                        a.token,
                        u32::from_be_bytes(remote.address),
                        remote.port,
                        &b[..n],
                    );
                }
            }
        }
        Ok(())
    }

    fn drain(&mut self, net: &mut Network, now: u64) {
        // Claim once per lease before acknowledging, so a pending FIN cannot starve the others.
        let mut batch = Vec::new();
        for _ in 0..self.handles.len().min(32) {
            let a = wws_native_action(now, &mut self.scratch);
            if a.ticket == 0 {
                break;
            }
            let effect = match (a.kind, self.handles.get(&a.token).copied()) {
                (1, Some(Handle::Tcp(id))) => net.close(id).map(|_| (false, 0)),
                (2, Some(Handle::Tcp(id))) => net
                    .state(id)
                    .map(|s| (matches!(s, State::Closed | State::Failed), 0)),
                (3, Some(Handle::Tcp(id))) => net.release(id).map(|_| (true, 0)),
                (4, Some(Handle::Udp(id))) => net.close_udp(id).map(|_| (true, 0)),
                (5, Some(Handle::Tcp(id))) => net
                    .write_some(id, &self.scratch[..a.size])
                    .map(|n| (false, n)),
                _ => Err(NetError::InvalidConnection),
            };
            batch.push((a, effect));
        }
        for (a, effect) in batch {
            let (ok, done, n) = match effect {
                Ok((done, n)) => (true, done, n),
                Err(NetError::InvalidConnection | NetError::Closed) => (true, true, 0),
                Err(_) => (false, false, 0),
            };
            if wws_native_ack(a.ticket, now, ok, done, n).error == 0
                && ok
                && matches!(a.kind, 3 | 4)
            {
                self.handles.remove(&a.token);
            }
        }
    }

    fn dns(&mut self, net: &mut Network, now: u64) {
        let mut after = 0;
        loop {
            let q = wws_dns_poll(after, now, &mut self.scratch);
            if q.id == 0 {
                break;
            }
            after = q.id;
            if q.cancel {
                if let Some(query) = self.queries.remove(&q.id) {
                    let _ = net.cancel_resolve(query);
                }
                wws_dns_answer(q.pid, q.id, &[], &[], 995);
                continue;
            }
            if !q.started {
                let name = core::str::from_utf8(&self.scratch[..q.length]).unwrap_or_default();
                let server = net.dns_server().unwrap_or_else(|| {
                    if q.server == 0 {
                        browser_http::active_dns_server()
                    } else {
                        q.server.to_be_bytes()
                    }
                });
                match net.start_resolve_ipv4(server, name, now) {
                    Ok(id) => {
                        self.queries.insert(q.id, id);
                    }
                    Err(e) => {
                        wws_dns_answer(q.pid, q.id, &[], &[], error(e));
                        continue;
                    }
                }
            }
            let Some(&id) = self.queries.get(&q.id) else {
                wws_dns_answer(q.pid, q.id, &[], &[], error(NetError::DnsFailed));
                continue;
            };
            match net.resolve_destination(id, now) {
                Ok(None) | Err(NetError::WouldBlock) => continue,
                Ok(Some(answer)) => {
                    let alias = answer.aliases.last().map_or(&[][..], |s| s.as_bytes());
                    let ips: Vec<_> = answer
                        .addresses
                        .into_iter()
                        .map(u32::from_be_bytes)
                        .collect();
                    wws_dns_answer(q.pid, q.id, alias, &ips, 0);
                }
                Err(e) => {
                    wws_dns_answer(q.pid, q.id, &[], &[], error(e));
                }
            }
            self.queries.remove(&q.id);
        }
    }
}

pub(super) fn drive(net: &mut Network, now: u64) -> Option<u64> {
    let Some(mut owner) = OWNER.try_lock() else {
        return Some(now.saturating_add(1));
    };
    let config = net.ipv4_configuration().map(|cfg| Adapter {
        ip: cfg.address,
        prefix: cfg.prefix_len,
        gateway: cfg.gateway,
        dns: net.dns_server(),
    });
    adapters::publish(config);
    wws_tick(now);
    if !wws_has_pending_network_work() {
        return None;
    }
    owner.scratch.resize(65536, 0);
    owner.dns(net, now);
    owner.drain(net, now);
    owner.listeners(net);
    let mut after = 0;
    loop {
        let a = wws_native_next(after);
        if a.id == 0 {
            break;
        }
        after = a.id;
        let result = if a.kind <= 3 {
            owner.open(net, a, now)
        } else {
            owner.poll(net, a)
        };
        if let Err(e) = result {
            wws_native_update(a.id, a.token, 0, error(e), false, false);
        }
    }
    wws_has_pending_network_work().then(|| now.saturating_add(5))
}

pub(super) fn synchronized<R>(f: impl FnOnce() -> R) -> R {
    let _guard = OWNER.lock();
    f()
}
