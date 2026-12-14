use aluminos_net::{Error as DriverError, Frame, FrameRef, FrameSink, MacAddress, NetworkDevice};
use aluminos_network::*;
use smoltcp::{
    iface::{Config as IfConfig, Interface, SocketSet},
    phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken},
    socket::tcp,
    time::Instant,
    wire::{EthernetAddress, IpCidr, Ipv4Address},
};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};
type Queue = Rc<RefCell<VecDeque<Vec<u8>>>>;
struct Wire {
    input: Queue,
    output: Queue,
    busy: bool,
    fault: bool,
    sent: usize,
}
impl NetworkDevice for Wire {
    fn mac_address(&self) -> MacAddress {
        MacAddress([2, 0, 0, 0, 0, 1])
    }
    fn transmit(&mut self, frame: FrameRef<'_>) -> Result<(), DriverError> {
        if self.fault {
            return Err(DriverError::Device);
        }
        if self.busy {
            return Err(DriverError::Busy);
        }
        self.output.borrow_mut().push_back(frame.bytes().to_vec());
        self.sent += 1;
        Ok(())
    }
    fn poll(&mut self, budget: usize, sink: &mut dyn FrameSink) -> Result<usize, DriverError> {
        let mut count = 0;
        for _ in 0..budget {
            if !sink.can_receive() { break; }
            let Some(bytes) = self.input.borrow_mut().pop_front() else {
                break;
            };
            sink.receive(Frame::copy_from(FrameRef::new(&bytes).unwrap()).as_ref());
            count += 1;
        }
        Ok(count)
    }
}
struct Peer {
    input: Queue,
    output: Queue,
}
struct Rx(Vec<u8>);
struct Tx(Queue);
impl RxToken for Rx {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}
impl TxToken for Tx {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut b = vec![0; len];
        let r = f(&mut b);
        self.0.borrow_mut().push_back(b);
        r
    }
}
impl Device for Peer {
    type RxToken<'a> = Rx;
    type TxToken<'a> = Tx;
    fn receive(&mut self, _: Instant) -> Option<(Rx, Tx)> {
        self.input
            .borrow_mut()
            .pop_front()
            .map(|b| (Rx(b), Tx(self.output.clone())))
    }
    fn transmit(&mut self, _: Instant) -> Option<Tx> {
        Some(Tx(self.output.clone()))
    }
    fn capabilities(&self) -> DeviceCapabilities {
        let mut c = DeviceCapabilities::default();
        c.medium = Medium::Ethernet;
        c.max_transmission_unit = 1514;
        c
    }
}
fn setup() -> (Network, Wire, Peer, Interface, SocketSet<'static>, smoltcp::iface::SocketHandle) { setup_policy(true) }
fn setup_policy(bounded: bool) -> (Network, Wire, Peer, Interface, SocketSet<'static>, smoltcp::iface::SocketHandle) { setup_config(bounded,1000) }
fn setup_config(bounded: bool, timeout_ms: u32) -> (
    Network,
    Wire,
    Peer,
    Interface,
    SocketSet<'static>,
    smoltcp::iface::SocketHandle,
) {
    let a = Queue::default();
    let b = Queue::default();
    let wire = Wire {
        input: a.clone(),
        output: b.clone(),
        busy: false,
        fault: false,
        sent: 0,
    };
    let mut peer = Peer {
        input: b,
        output: a,
    };
    let mut cfg = IfConfig::new(EthernetAddress([2, 0, 0, 0, 0, 2]).into());
    cfg.random_seed = 456;
    let mut iface = Interface::new(cfg, &mut peer, Instant::from_millis(0));
    iface.update_ip_addrs(|a| {
        a.push(IpCidr::new(Ipv4Address::new(10, 0, 2, 2).into(), 24))
            .unwrap();
    });
    let mut sockets = SocketSet::new(vec![]);
    let mut socket = tcp::Socket::new(
        tcp::SocketBuffer::new(vec![0; BUFFER_BYTES.max(8192) + 4096]),
        tcp::SocketBuffer::new(vec![0; BUFFER_BYTES.max(8192) + 4096]),
    );
    socket.listen(443).unwrap();
    let handle = sockets.add(socket);
    let constructor = if bounded { Network::new_bounded } else { Network::new };
    let net = constructor(
        Config {
            address: [10, 0, 2, 15],
            prefix_len: 24,
            gateway: Some([10, 0, 2, 2]),
            random_seed: 123,
            connect_timeout_ms: timeout_ms,
        },
        &wire,
        0,
    )
    .unwrap();
    (net, wire, peer, iface, sockets, handle)
}
fn endpoint() -> Endpoint {
    Endpoint {
        address: [10, 0, 2, 2],
        port: 443,
    }
}
#[test]
fn incoming_tls_record_fits_without_an_intermediate_application_read() {
    let (mut network, mut wire, mut peer, mut iface, mut sockets, server) = setup();
    let connection = network.connect(endpoint(), 0).unwrap();
    let payload = vec![0x75; 16 * 1024 + 22];
    let mut queued = 0;
    for ms in 0..500 {
        network.poll(&mut wire, ms).unwrap();
        iface.poll(Instant::from_millis(ms as i64), &mut peer, &mut sockets);
        let socket = sockets.get_mut::<tcp::Socket>(server);
        if socket.can_send() && queued < payload.len() {
            queued += socket.send_slice(&payload[queued..]).unwrap();
        }
    }
    let (local, peer) = network.tcp_endpoints(connection).unwrap();
    assert_eq!(peer, endpoint());
    assert_eq!(local.port, sockets.get::<tcp::Socket>(server).remote_endpoint().unwrap().port);
    assert_ne!(local.address, [0; 4]);
    assert_eq!(queued, payload.len());
    assert_eq!(sockets.get::<tcp::Socket>(server).send_queue(), 0);
    let mut snapshot = String::new();
    network.describe_connections(&mut snapshot).unwrap();
    assert!(snapshot.contains("peer=10.0.2.2:443"));
    assert!(snapshot.contains(&format!("rx-queued={} ", payload.len())));
    let split = 7;
    assert_eq!(network.receive_up_to(connection, split), Ok(Received::Bytes(payload[..split].to_vec())));
    assert_eq!(network.read_ready(connection), Ok(true));
    assert_eq!(network.receive(connection), Ok(Received::Bytes(payload[split..].to_vec())));
    assert_eq!(network.read_ready(connection), Ok(false));
}

#[test]
fn actual_arp_tcp_handshake_bytes_backpressure_and_close() {
    let (mut n, mut w, mut p, mut iface, mut sockets, server) = setup();
    let c = n.connect(endpoint(), 0).unwrap();
    assert_eq!(n.state(c), Ok(State::Connecting));
    assert_eq!(n.receive(c), Ok(Received::Pending));
    // A perpetually busy NIC must neither claim connection success nor lose ARP.
    w.busy = true;
    for t in 0..10 {
        n.poll(&mut w, t).unwrap();
    }
    assert_eq!(w.sent, 0);
    for _ in 0..100 {
        assert!(n.poll_at(9).unwrap().is_some_and(|at| at <= 9));
    }
    assert_eq!(w.sent, 0, "readiness must not transmit behind a busy driver");
    assert_eq!(n.state(c), Ok(State::Connecting));
    w.busy = false;
    for t in 10..50 {
        n.poll(&mut w, t).unwrap();
        iface.poll(Instant::from_millis(t as i64), &mut p, &mut sockets);
    }
    assert_eq!(n.state(c), Ok(State::Connected));
    assert_eq!(
        sockets.get::<tcp::Socket>(server).state(),
        tcp::State::Established
    );
    let request = vec![0x5a; BUFFER_BYTES];
    assert_eq!(n.write_ready(c, request.len()), Ok(true));
    n.write(c, request[..3].to_vec()).unwrap();
    assert_eq!(n.write_some(c, &request), Ok(BUFFER_BYTES - 3));
    assert_eq!(n.write_some(c, &request), Ok(0));
    assert_eq!(n.write_ready(c, 1), Ok(false));
    assert!(n.poll_at(49).unwrap().is_some_and(|at| at <= 49));
    let rejected = n.write(c, vec![1, 2, 3]).unwrap_err();
    assert_eq!(rejected.error, Error::WouldBlock);
    assert_eq!(rejected.bytes, vec![1, 2, 3]);
    for t in 50..400 {
        n.poll(&mut w, t).unwrap();
        iface.poll(Instant::from_millis(t as i64), &mut p, &mut sockets);
    }
    let s = sockets.get_mut::<tcp::Socket>(server);
    let mut received = vec![0; s.recv_queue()];
    s.recv_slice(&mut received).unwrap();
    assert_eq!(received, request);
    s.send_slice(b"real peer response").unwrap();
    for t in 400..500 {
        n.poll(&mut w, t).unwrap();
        iface.poll(Instant::from_millis(t as i64), &mut p, &mut sockets);
    }
    assert_eq!(
        n.receive(c).unwrap(),
        Received::Bytes(b"real peer response".to_vec())
    );
    assert_eq!(n.receive(c).unwrap(), Received::Pending);
    sockets.get_mut::<tcp::Socket>(server).close();
    n.close(c).unwrap();
    for t in 500..1500 {
        n.poll(&mut w, t).unwrap();
        iface.poll(Instant::from_millis(t as i64), &mut p, &mut sockets);
    }
    assert!(matches!(
        n.state(c).unwrap(),
        State::Closing | State::Closed
    ));
    assert_eq!(n.receive(c).unwrap(), Received::End);
}
#[test]
fn failed_tcp_buffer_reservation_preserves_connection_capacity() {
    let (mut network, _, _, _, _, _) = setup();
    network.set_tcp_buffer_allocator(|_| None);
    assert_eq!(network.listen(443), Err(Error::Capacity));
    assert_eq!(network.connect(endpoint(), 0), Err(Error::Capacity));
    network.set_tcp_buffer_allocator(|len| Some(vec![0; len]));
    for _ in 0..MAX_CONNECTIONS {
        network.connect(endpoint(), 0).unwrap();
    }
    assert_eq!(network.connect(endpoint(), 0), Err(Error::Capacity));
}

#[test]
fn listener_reuses_a_timed_out_slot_without_evicting_an_active_listener() {
    let (mut network, mut wire, _, _, _, _) = setup();
    wire.busy = true;
    let listener = network.listen(443).unwrap();
    let first = network.connect(endpoint(), 0).unwrap();
    for _ in 2..MAX_CONNECTIONS {
        network.connect(endpoint(), 0).unwrap();
    }
    assert_eq!(network.listen(8443), Err(Error::Capacity));
    network.poll(&mut wire, 1001).unwrap();
    let replacement = network.listen(8443).unwrap();
    assert_eq!(network.state(first), Err(Error::InvalidConnection));
    assert!(network.state(listener).is_ok());
    assert!(network.state(replacement).is_ok());
}

#[test]
fn bounded_capacity_timeout_stale_handles_and_driver_error() {
    let (mut n, mut w, _, _, _, _) = setup();
    w.busy = true;
    let first = n.connect(endpoint(), 0).unwrap();
    for _ in 1..MAX_CONNECTIONS {
        n.connect(endpoint(), 0).unwrap();
    }
    assert_eq!(n.connect(endpoint(), 0), Err(Error::Capacity));
    n.poll(&mut w, 1001).unwrap();
    assert_eq!(n.state(first), Ok(State::Failed));
    assert_eq!(n.receive(first), Err(Error::Closed));
    n.connect(endpoint(), 1001).unwrap();
    assert_eq!(n.state(first), Err(Error::InvalidConnection));
    assert_eq!(n.poll(&mut w, 1000), Err(Error::InvalidTime));
    w.busy = false;
    w.fault = true;
    assert_eq!(
        n.poll(&mut w, 1002),
        Err(Error::Device(DriverError::Device))
    );
}
#[test]
fn actual_peer_reset_is_failure() {
    let (mut n, mut w, mut p, mut iface, mut sockets, server) = setup();
    sockets.remove(server); // Real peer stack responds to a closed port with RST.
    let c = n.connect(endpoint(), 0).unwrap();
    for t in 0..50 {
        n.poll(&mut w, t).unwrap();
        iface.poll(Instant::from_millis(t as i64), &mut p, &mut sockets);
    }
    assert_eq!(n.state(c), Ok(State::Failed));
}

#[test]
fn release_invalidates_handle_and_reclaims_connecting_slots() {
    let (mut network, ..) = setup();
    let ids: Vec<_> = (0..MAX_CONNECTIONS)
        .map(|_| network.connect(endpoint(), 0).unwrap())
        .collect();
    for id in ids {
        network.release(id).unwrap();
        assert_eq!(network.state(id), Err(Error::InvalidConnection));
        assert_eq!(network.release(id), Err(Error::InvalidConnection));
    }
    for _ in 0..12 {
        let id = network.connect(endpoint(), 0).unwrap();
        network.release(id).unwrap();
    }
}

// Synthetic Ethernet/ARP/UDP peer exercise: no host DNS or real guest claim.
fn dns_server(sockets: &mut SocketSet<'static>) -> smoltcp::iface::SocketHandle {
    use smoltcp::socket::udp;
    let mut socket = udp::Socket::new(
        udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 4], vec![0; 4096]),
        udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 4], vec![0; 4096]),
    );
    socket.bind(53).unwrap();
    sockets.add(socket)
}

#[test]
fn synthetic_dns_query_response_same_poll_owner_and_stale_result() {
    use smoltcp::socket::udp;
    let (mut network, mut wire, mut peer, mut iface, mut sockets, _) = setup();
    let server = dns_server(&mut sockets);
    let query = network
        .start_resolve_ipv4([10, 0, 2, 2], "www.google.com", 0)
        .unwrap();
    let tcp = network.connect(endpoint(), 0).unwrap();
    assert_eq!(network.resolve_result(query, 0), Ok(None));
    let mut answered = false;
    for t in 0..100 {
        network.poll(&mut wire, t).unwrap();
        iface.poll(Instant::from_millis(t as i64), &mut peer, &mut sockets);
        let socket = sockets.get_mut::<udp::Socket>(server);
        if socket.can_recv() {
            let (packet, metadata) = socket.recv().unwrap();
            assert_eq!(&packet[12..], b"\x03www\x06google\x03com\0\0\x01\0\x01");
            let mut response = packet.to_vec();
            response[2..12].copy_from_slice(&[0x81, 0x80, 0, 1, 0, 3, 0, 0, 0, 0]);
            for last in [4, 4, 7] {
                response.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 30, 0, 4, 142, 250, 74, last]);
            }
            socket.send_slice(&response, metadata.endpoint).unwrap();
            answered = true;
        }
    }
    assert!(answered);
    assert_eq!(network.state(tcp), Ok(State::Connected));
    assert_eq!(
        network.resolve_addresses(query, 100),
        Ok(Some(vec![[142, 250, 74, 4], [142, 250, 74, 7]]))
    );
    assert_eq!(network.resolve_result(query, 100), Err(Error::InvalidQuery));
    assert_eq!(network.cancel_resolve(query), Err(Error::InvalidQuery));
}

#[test]
fn dns_capacity_timeout_cancel_validation_and_monotonic_time() {
    let (mut network, ..) = setup();
    for name in [
        "",
        ".",
        "a..b",
        "-bad.test",
        "bad-.test",
        "http://google.com",
        "你好.test",
    ] {
        assert_eq!(
            network.start_resolve_ipv4([10, 0, 2, 3], name, 0),
            Err(Error::InvalidName)
        );
    }
    assert_eq!(
        network.start_resolve_ipv4([127, 0, 0, 1], "google.com", 0),
        Err(Error::InvalidEndpoint)
    );
    let first = network
        .start_resolve_ipv4([10, 0, 2, 3], "google.com.", 0)
        .unwrap();
    for _ in 1..MAX_DNS_QUERIES {
        network
            .start_resolve_ipv4([10, 0, 2, 2], "google.com", 0)
            .unwrap();
    }
    assert_eq!(
        network.start_resolve_ipv4([10, 0, 2, 3], "google.com", 0),
        Err(Error::Capacity)
    );
    network.cancel_resolve(first).unwrap();
    let replacement = network
        .start_resolve_ipv4([10, 0, 2, 3], "google.com", 0)
        .unwrap();
    assert_ne!(first, replacement);
    assert_eq!(network.resolve_result(first, 0), Err(Error::InvalidQuery));
    assert_eq!(
        network.resolve_result(replacement, DNS_TIMEOUT_MS - 1),
        Ok(None)
    );
    assert_eq!(
        network.resolve_result(replacement, DNS_TIMEOUT_MS),
        Err(Error::DnsTimeout)
    );
    assert_eq!(
        network.resolve_result(replacement, DNS_TIMEOUT_MS),
        Err(Error::InvalidQuery)
    );
    assert_eq!(
        network.start_resolve_ipv4([10, 0, 2, 3], "google.com", 0),
        Err(Error::InvalidTime)
    );
}

#[test]
fn synthetic_dns_nxdomain_is_failure_and_frees_slot() {
    use smoltcp::socket::udp;
    let (mut network, mut wire, mut peer, mut iface, mut sockets, _) = setup();
    let server = dns_server(&mut sockets);
    let query = network
        .start_resolve_ipv4([10, 0, 2, 2], "missing.example", 0)
        .unwrap();
    for t in 0..100 {
        network.poll(&mut wire, t).unwrap();
        iface.poll(Instant::from_millis(t as i64), &mut peer, &mut sockets);
        let socket = sockets.get_mut::<udp::Socket>(server);
        if socket.can_recv() {
            let (packet, metadata) = socket.recv().unwrap();
            let mut response = packet.to_vec();
            response[2..12].copy_from_slice(&[0x81, 0x83, 0, 1, 0, 0, 0, 0, 0, 0]);
            socket.send_slice(&response, metadata.endpoint).unwrap();
        }
    }
    assert_eq!(network.resolve_result(query, 100), Err(Error::DnsFailed));
    assert_eq!(network.cancel_resolve(query), Err(Error::InvalidQuery));
}

#[test]
fn concurrent_dns_answers_are_demultiplexed_before_completion_is_consumed() {
    use smoltcp::socket::udp;
    let (mut network, mut wire, mut peer, mut iface, mut sockets, _) = setup();
    let server = dns_server(&mut sockets);
    let first = network.start_resolve_ipv4([10,0,2,2], "first.example", 0).unwrap();
    let second = network.start_resolve_ipv4([10,0,2,2], "second.example", 0).unwrap();
    let mut requests = Vec::new();
    let mut answered = false;
    for t in 0..200 {
        network.poll(&mut wire, t).unwrap();
        iface.poll(Instant::from_millis(t as i64), &mut peer, &mut sockets);
        let socket = sockets.get_mut::<udp::Socket>(server);
        while socket.can_recv() {
            let (packet, metadata) = socket.recv().unwrap();
            requests.push((packet.to_vec(), metadata.endpoint));
        }
        if requests.len() == 2 && !answered {
            // Deliver the later query first, while both slots remain live.
            for (packet, endpoint) in requests.iter().rev() {
                let mut response = packet.clone();
                response[2..12].copy_from_slice(&[0x81,0x80,0,1,0,1,0,0,0,0]);
                let octet = if packet[12] == 5 { 1 } else { 2 };
                response.extend_from_slice(&[0xc0,0x0c,0,1,0,1,0,0,0,30,0,4,192,0,2,octet]);
                socket.send_slice(&response, *endpoint).unwrap();
            }
            answered = true;
        }
    }
    assert!(answered);
    assert_eq!(network.resolve_result(second, 200), Ok(Some([192,0,2,2])));
    assert_eq!(network.resolve_result(first, 200), Ok(Some([192,0,2,1])));
}

#[test]
fn cancelling_or_expiring_one_dns_query_preserves_its_siblings() {
    use smoltcp::socket::udp;
    for timeout in [false, true] {
        let (mut network, mut wire, mut peer, mut iface, mut sockets, _) = setup();
        let server = dns_server(&mut sockets);
        let first = network.start_resolve_ipv4([10,0,2,2], "first.example", 0).unwrap();
        let second = network.start_resolve_ipv4([10,0,2,2], "second.example", DNS_TIMEOUT_MS/2).unwrap();
        let base = if timeout { DNS_TIMEOUT_MS } else { DNS_TIMEOUT_MS/2 };
        if timeout { assert_eq!(network.resolve_result(first, base), Err(Error::DnsTimeout)); }
        else { network.cancel_resolve(first).unwrap(); }
        let mut answers = 0;
        for t in base..base+100 {
            network.poll(&mut wire, t).unwrap();
            iface.poll(Instant::from_millis(t as i64), &mut peer, &mut sockets);
            let socket = sockets.get_mut::<udp::Socket>(server);
            while socket.can_recv() {
                let (packet, metadata) = socket.recv().unwrap();
                assert_eq!(&packet[12..], b"\x06second\x07example\0\0\x01\0\x01");
                let mut response = packet.to_vec();
                response[2..12].copy_from_slice(&[0x81,0x80,0,1,0,1,0,0,0,0]);
                response.extend_from_slice(&[0xc0,0x0c,0,1,0,1,0,0,0,30,0,4,192,0,2,2]);
                socket.send_slice(&response, metadata.endpoint).unwrap();
                answers += 1;
            }
        }
        assert_eq!(answers, 1);
        assert_eq!(network.resolve_result(second, base+100), Ok(Some([192,0,2,2])));
        assert_eq!(network.resolve_result(first, base+100), Err(Error::InvalidQuery));
        // The last result retires the shared socket; a new query owns a fresh
        // identity and can be cancelled without touching a freed query slot.
        let next = network.start_resolve_ipv4([10,0,2,2], "next.example", base+100).unwrap();
        network.cancel_resolve(next).unwrap();
    }
}

#[test]
fn memory_backed_network_grows_connections_and_shared_dns_queries() {
    let (mut network, ..) = setup_policy(false);
    let ids: Vec<_> = (0..129).map(|_| network.connect(endpoint(), 0).unwrap()).collect();
    let queries: Vec<_> = (0..129).map(|_| network.start_resolve_ipv4([10,0,2,2], "example.test", 0).unwrap()).collect();
    for id in &ids { assert_eq!(network.state(*id), Ok(State::Connecting)); }
    for query in queries { network.cancel_resolve(query).unwrap(); assert_eq!(network.resolve_result(query,0), Err(Error::InvalidQuery)); }
    for id in ids { network.release(id).unwrap(); assert_eq!(network.state(id), Err(Error::InvalidConnection)); }
}

#[test]
fn full_port_namespace_reuses_distinct_remote_tuples_and_keeps_exact_live_tuples() {
    let (mut network,mut wire,mut peer,mut iface,mut sockets,server_a)=setup_policy(false);
    let mut server=tcp::Socket::new(tcp::SocketBuffer::new(vec![0;8192]),tcp::SocketBuffer::new(vec![0;8192]));
    server.listen(444).unwrap();let server_b=sockets.add(server);
    let other=Endpoint {address:[10,0,2,2],port:444};
    let closed=network.connect(endpoint(),0).unwrap();
    wire.busy=true;network.poll(&mut wire,1001).unwrap();assert_eq!(network.state(closed),Ok(State::Failed));
    let held=network.connect(endpoint(),1001).unwrap(); // local port2, remote443
    let mut reused=None;let mut crossing=None;let mut previous=held;
    // Two deterministic complete namespace crossings, without retaining a large
    // socket set. The first wrap admits port2 for remote444; the second skips
    // port2 for remote443 because that exact live tuple is still owned.
    for cycle in 0..131071 {
        let destination=if cycle==65534 {other}else{endpoint()};
        let id=network.connect(destination,1001).unwrap();assert_ne!(id,previous);assert_ne!(id,held);
        match cycle {65534=>reused=Some(id),131069=>crossing=Some(id),_=>{network.release(id).unwrap();assert_eq!(network.state(id),Err(Error::InvalidConnection));}}
        previous=id;
    }
    let reused=reused.unwrap();let crossing=crossing.unwrap();
    assert_eq!(network.state(held),Ok(State::Connecting));assert_eq!(network.state(reused),Ok(State::Connecting));
    wire.busy=false;let mut tuples=std::collections::BTreeSet::new();
    for now in 1001..1020 {
        network.poll(&mut wire,now).unwrap();
        for packet in wire.output.borrow().iter() {
            if packet.len()>=54&&packet[12..14]==[8,0]&&packet[23]==6 {
                let tcp=14+usize::from(packet[14]&15)*4;
                if packet.len()>tcp+13&&packet[tcp+13]&0x12==2 {
                    tuples.insert((u16::from_be_bytes([packet[tcp],packet[tcp+1]]),u16::from_be_bytes([packet[tcp+2],packet[tcp+3]])));
                }
            }
        }
        iface.poll(Instant::from_millis(now as i64),&mut peer,&mut sockets);
    }
    let shared = tuples.iter().find(|(_, remote)| *remote == 444).unwrap().0;
    assert_ne!(shared, 0);
    let adjacent = shared.checked_add(1).unwrap_or(1);
    assert_eq!(tuples, [(shared,443),(shared,444),(adjacent,443)].into_iter().collect(),
        "actual SYN tuples across two full namespace crossings");
    assert_eq!(network.state(held),Ok(State::Connected));assert_eq!(network.state(reused),Ok(State::Connected));
    sockets.get_mut::<tcp::Socket>(server_a).send_slice(b"first remote").unwrap();
    sockets.get_mut::<tcp::Socket>(server_b).send_slice(b"second remote").unwrap();
    for now in 1020..1040 {network.poll(&mut wire,now).unwrap();iface.poll(Instant::from_millis(now as i64),&mut peer,&mut sockets);}
    assert_eq!(network.receive(held),Ok(Received::Bytes(b"first remote".to_vec())));
    assert_eq!(network.receive(reused),Ok(Received::Bytes(b"second remote".to_vec())));
    for id in [held,reused,crossing]{network.release(id).unwrap();}
    assert_eq!(network.state(closed),Ok(State::Failed),"allocation retains another caller's terminal identity");network.release(closed).unwrap();
}

#[test]
fn absent_timeout_does_not_expire_a_connecting_socket_after_a_large_clock_advance() {
    let (mut network,mut wire,..)=setup_config(false,0);wire.busy=true;
    let id=network.connect(endpoint(),0).unwrap();
    for now in [60_001,u64::from(u32::MAX)+1] {
        network.poll(&mut wire,now).unwrap();assert_eq!(network.state(id),Ok(State::Connecting));
    }
    network.release(id).unwrap();assert_eq!(network.state(id),Err(Error::InvalidConnection));
}

fn dns_answer(packet: &[u8], last_octet: u8) -> Vec<u8> {
    let mut response = packet.to_vec();
    response[2..12].copy_from_slice(&[0x81,0x80,0,1,0,1,0,0,0,0]);
    response.extend_from_slice(&[0xc0,0x0c,0,1,0,1,0,0,0,30,0,4,192,0,2,last_octet]);
    response
}

#[test]
fn dns_lost_responses_retransmit_same_identity_without_extending_timeout() {
    use smoltcp::socket::udp;
    for dropped in [0, 1, 2, usize::MAX] {
        let (mut network, mut wire, mut peer, mut iface, mut sockets, _) = setup();
        let server = dns_server(&mut sockets);
        let query = network.start_resolve_ipv4([10,0,2,2], "www.google.com", 0).unwrap();
        let mut packets = Vec::new();
        let end = if dropped == usize::MAX { DNS_TIMEOUT_MS } else { 4000 };
        for now in (0..end).step_by(10) {
            network.poll(&mut wire, now).unwrap();
            iface.poll(Instant::from_millis(now as i64), &mut peer, &mut sockets);
            let socket = sockets.get_mut::<udp::Socket>(server);
            while socket.can_recv() {
                let (packet, metadata) = socket.recv().unwrap();
                let packet = packet.to_vec();
                packets.push((now, packet.clone(), metadata.endpoint));
                if packets.len() > dropped {
                    socket.send_slice(&dns_answer(&packet, 7), metadata.endpoint).unwrap();
                }
            }
        }
        assert!(!packets.is_empty());
        for (_, packet, endpoint) in &packets {
            assert_eq!((packet, endpoint), (&packets[0].1, &packets[0].2), "retry must retain question/txid/source port");
        }
        for (retry, pair) in packets.windows(2).enumerate() {
            assert_eq!(pair[1].0-pair[0].0, 1000u64 << retry, "existing exponential retry spacing");
        }
        println!("DNS loss={dropped} packet observations={packets:?}");
        if dropped == usize::MAX {
            assert_eq!(packets.len(), 4, "existing 1/2/4-second backoff before the 10-second service deadline");
            assert_eq!(network.resolve_result(query, DNS_TIMEOUT_MS-1), Ok(None));
            assert_eq!(network.resolve_result(query, DNS_TIMEOUT_MS), Err(Error::DnsTimeout));
        } else {
            assert_eq!(packets.len(), dropped+1);
            assert_eq!(network.resolve_result(query, end), Ok(Some([192,0,2,7])));
        }
        assert_eq!(network.resolve_result(query, end), Err(Error::InvalidQuery));
    }
}

#[test]
fn dns_delayed_reordered_replies_and_cancelled_identity_do_not_cross_queries() {
    use smoltcp::socket::udp;
    let (mut network, mut wire, mut peer, mut iface, mut sockets, _) = setup();
    let server = dns_server(&mut sockets);
    let first = network.start_resolve_ipv4([10,0,2,2], "first.example", 0).unwrap();
    let second = network.start_resolve_ipv4([10,0,2,2], "second.example", 0).unwrap();
    let cancelled = network.start_resolve_ipv4([10,0,2,2], "cancel.example", 0).unwrap();
    let names: [&[u8];4] = [b"\x05first\x07example\0\0\x01\0\x01", b"\x06second\x07example\0\0\x01\0\x01", b"\x06cancel\x07example\0\0\x01\0\x01", b"\x03new\x07example\0\0\x01\0\x01"];
    let mut held = std::collections::BTreeMap::new();
    let mut observations = Vec::new();
    let mut replacement = None;
    for now in (0..3000).step_by(10) {
        if now == 500 {
            assert!(held.contains_key(&2), "old request must actually be on the wire before cancellation");
            network.cancel_resolve(cancelled).unwrap();
            replacement = Some(network.start_resolve_ipv4([10,0,2,2], "new.example", now).unwrap());
        }
        network.poll(&mut wire, now).unwrap();
        iface.poll(Instant::from_millis(now as i64), &mut peer, &mut sockets);
        let socket = sockets.get_mut::<udp::Socket>(server);
        while socket.can_recv() {
            let (packet, metadata) = socket.recv().unwrap();
            let index = names.iter().position(|name| *name == &packet[12..]).unwrap();
            let packet = packet.to_vec();
            observations.push((now,index,packet[0..2].to_vec(),metadata.endpoint));
            held.entry(index).or_insert((packet,metadata.endpoint));
        }
        // The cancelled reply arrives after its slot has been reused. Then the
        // second live query completes before the first, after both retried.
        for (at,index,octet) in [(800,2,99),(1800,1,2),(2400,0,1),(2500,3,3)] {
            if now == at {
                let (packet,endpoint) = held.get(&index).unwrap();
                socket.send_slice(&dns_answer(packet,octet),*endpoint).unwrap();
            }
        }
        if (810..2500).contains(&now) {
            assert_eq!(network.resolve_result(replacement.unwrap(), now), Ok(None), "stale old reply must not complete replacement");
        }
    }
    println!("DNS concurrent delayed/cancelled packet observations={observations:?}");
    assert_ne!(held[&2].1, held[&3].1, "replacement owns a fresh UDP source port");
    assert_eq!(network.resolve_result(first, 3000), Ok(Some([192,0,2,1])));
    assert_eq!(network.resolve_result(second, 3000), Ok(Some([192,0,2,2])));
    assert_eq!(network.resolve_result(replacement.unwrap(), 3000), Ok(Some([192,0,2,3])));
    assert_eq!(network.resolve_result(cancelled, 3000), Err(Error::InvalidQuery));
}

#[test]
fn dhcp_obtains_a_route_and_dns_before_public_queries() {
    check_dhcp_acquisition(true);
}

#[test]
fn dhcp_accepts_unicast_offer_and_ack_before_assigning_the_address() {
    check_dhcp_acquisition(false);
}

fn check_dhcp_acquisition(broadcast_reply: bool) {
    use smoltcp::wire::{DhcpMessageType, DhcpPacket, DhcpRepr, EthernetFrame,
                        Ipv4Packet, UdpPacket};
    let (_, mut wire, _, _, _, _) = setup();
    let config = Config { address: [0;4], prefix_len: 0, gateway: None,
        random_seed: 7, connect_timeout_ms: 1000 };
    let mut network = Network::new_dhcp(config, &wire, 0).unwrap();
    assert_eq!(network.start_resolve_ipv4([10,0,2,3], "example.org", 0), Err(Error::WouldBlock));
    assert!(network.ipv4_configuration().is_none());
    let router = [10,42,81,1];
    let client = [10,42,81,197];
    let mut exchange=Vec::new();
    let mut observe=|tx,frame:&[u8]| {
        if let Some((message,_))=aluminos_network::dhcp_message(frame) {exchange.push((tx,message));}
    };
    for (step, expected, reply) in [(0, DhcpMessageType::Discover, 2), (1, DhcpMessageType::Request, 5)] {
        network.poll_observed(&mut wire, step, &mut observe).unwrap();
        let frame = wire.output.borrow_mut().pop_front().unwrap();
        let ethernet = EthernetFrame::new_checked(&frame[..]).unwrap();
        let ip = Ipv4Packet::new_checked(ethernet.payload()).unwrap();
        let udp = UdpPacket::new_checked(ip.payload()).unwrap();
        let packet = DhcpPacket::new_checked(udp.payload()).unwrap();
        assert_eq!(DhcpRepr::parse(&packet).unwrap().message_type, expected);
        assert_eq!(aluminos_network::dhcp_message(&frame),Some((expected,packet.transaction_id())));
        let mut payload = udp.payload()[..240].to_vec();
        payload[0] = 2;
        payload[16..20].copy_from_slice(&client);
        payload.extend_from_slice(&[53,1,reply,54,4]);
        payload.extend_from_slice(&router);
        payload.extend_from_slice(&[1,4,255,255,255,0,3,4]);
        payload.extend_from_slice(&router);
        payload.extend_from_slice(&[6,4]);
        payload.extend_from_slice(&router);
        payload.push(255);
        let mut answer = frame[..42].to_vec();
        answer.extend_from_slice(&payload);
        if broadcast_reply { answer[..6].fill(255); } else { answer[..6].copy_from_slice(ethernet.src_addr().as_bytes()); }
        answer[6..12].copy_from_slice(&[2,0,0,0,0,2]);
        let mut ip = Ipv4Packet::new_unchecked(&mut answer[14..]);
        ip.set_src_addr(router.into());
        ip.set_dst_addr(if broadcast_reply { [255;4] } else { client }.into());
        ip.set_total_len((28+payload.len()) as u16);
        ip.fill_checksum();
        let mut udp = UdpPacket::new_unchecked(ip.payload_mut());
        udp.set_src_port(67);
        udp.set_dst_port(68);
        udp.set_len((8+payload.len()) as u16);
        udp.set_checksum(0);
        wire.input.borrow_mut().push_back(answer);
    }
    network.poll_observed(&mut wire, 2, &mut observe).unwrap();
    assert_eq!(exchange,[(true,DhcpMessageType::Discover),(false,DhcpMessageType::Offer),
                         (true,DhcpMessageType::Request),(false,DhcpMessageType::Ack)]);
    let lease = network.ipv4_configuration().unwrap();
    assert_eq!((lease.address, lease.prefix_len, lease.gateway), (client, 24, Some(router)));
    assert!(network.start_resolve_ipv4([10,0,2,3], "example.org", 2).is_ok());
    network.poll(&mut wire, 3).unwrap();
    let packets = wire.output.borrow();
    assert!(packets.iter().any(|p| p.len() >= 42 && p[12..14] == [8,6] &&
        p[28..32] == client && p[38..42] == router));
}

#[test]
fn reachability_requires_tcp_after_dns_and_recovers_on_the_same_lease() {
    use aluminos_network::reachability::Reachability;
    use smoltcp::socket::udp;
    let (mut net, mut wire, mut peer, mut iface, mut sockets, listener) = setup_config(false, 0);
    let server = dns_server(&mut sockets);
    let mut path = Reachability::default();
    let mut failed = false;
    for now in (0..15_000).step_by(20) {
        net.poll(&mut wire, now).unwrap();
        // Keep the router and its DNS service reachable. Initially discard
        // outbound IPv4/TCP frames as a gateway with a broken uplink would.
        if !failed {
            peer.input.borrow_mut().retain(|frame| {
                !(frame.get(12..14) == Some(&[8, 0]) && frame.get(23) == Some(&6))
            });
        }
        iface.poll(Instant::from_millis(now as i64), &mut peer, &mut sockets);
        let dns = sockets.get_mut::<udp::Socket>(server);
        if dns.can_recv() {
            let (query, meta) = dns.recv().unwrap();
            let mut response = dns_answer(query, 2);
            let offset = response.len() - 4;
            response[offset..].copy_from_slice(&[10, 0, 2, 2]);
            dns.send_slice(&response, meta.endpoint).unwrap();
        }
        path.poll(&mut net, "site.example", 443, [10, 0, 2, 2], now);
        match path.reachable() {
            Some(false) => failed = true,
            Some(true) => {
                assert!(failed);
                assert!(sockets.get::<tcp::Socket>(listener).recv_queue() == 0);
                return;
            }
            None => {}
        }
    }
    panic!("route never recovered");
}

#[test]
fn unanswered_dhcp_discover_backs_off_after_first_retry() {
    let (_, mut wire, _, _, _, _) = setup();
    let config = Config { address: [0; 4], prefix_len: 0, gateway: None,
        random_seed: 1000, connect_timeout_ms: 0 };
    let mut network = Network::new_dhcp(config, &wire, 0).unwrap();
    let mut sent = Vec::new();
    for now in (0..=15000).step_by(100) {
        network.poll_observed(&mut wire, now, |tx, frame| {
            if tx && matches!(aluminos_network::dhcp_message(frame), Some((smoltcp::wire::DhcpMessageType::Discover, _))) {
                sent.push(now);
            }
        }).unwrap();
    }
    assert_eq!(&sent[..2], &[0, 4000]);
    assert_eq!(sent.len(), 3);
    assert!((11000..=13000).contains(&sent[2]));
}

#[test]
fn destination_answer_retains_only_the_cname_chain_and_its_addresses() {
    use smoltcp::socket::udp;
    let (mut network, mut wire, mut peer, mut iface, mut sockets, _) = setup();
    let server = dns_server(&mut sockets);
    let id = network.start_resolve_ipv4([10, 0, 2, 2], "alias.example", 0).unwrap();
    for now in 0..100 {
        network.poll(&mut wire, now).unwrap();
        iface.poll(Instant::from_millis(now as i64), &mut peer, &mut sockets);
        let socket = sockets.get_mut::<udp::Socket>(server);
        if let Ok((query, metadata)) = socket.recv() {
            let mut answer = query.to_vec();
            answer[2..12].copy_from_slice(&[0x81, 0x80, 0, 1, 0, 3, 0, 0, 0, 0]);
            // The final A record precedes its CNAME. An unrelated answer is ignored.
            answer.extend_from_slice(b"\x04real\xc0\x12\0\x01\0\x01\0\0\0\x1e\0\x04\xc0\x00\x02\x09");
            answer.extend_from_slice(b"\x05other\xc0\x12\0\x01\0\x01\0\0\0\x1e\0\x04\xc0\x00\x02\x01");
            answer.extend_from_slice(b"\xc0\x0c\0\x05\0\x01\0\0\0\x1e\0\x07\x04real\xc0\x12");
            socket.send_slice(&answer, metadata.endpoint).unwrap();
        }
    }
    let answer = network.resolve_destination(id, 100).unwrap().unwrap();
    assert_eq!(answer.aliases, ["real.example"]);
    assert_eq!(answer.addresses, [[192, 0, 2, 9]]);
    assert_eq!(network.resolve_result(id, 100), Err(Error::InvalidQuery));
}

#[test]
fn control_only_preserves_the_peer_and_drops_other_queued_traffic() {
    let (mut n, mut w, mut peer, mut iface, mut sockets, server) = setup();
    let control = n.listen(48162).unwrap();
    assert_eq!(n.restrict_to_control(control), Err(Error::InvalidConnection));
    let other = n.connect(endpoint(), 0).unwrap();
    let mut client = tcp::Socket::new(
        tcp::SocketBuffer::new(vec![0; 4096]),
        tcp::SocketBuffer::new(vec![0; 4096]),
    );
    let remote = (Ipv4Address::new(10, 0, 2, 15), 48162);
    client.connect(iface.context(), remote, 52000).unwrap();
    let handle = sockets.add(client);
    for ms in 0..50 {
        n.poll(&mut w, ms).unwrap();
        iface.poll(Instant::from_millis(ms as i64), &mut peer, &mut sockets);
    }
    assert_eq!(n.state(control), Ok(State::Connected));
    assert_eq!(n.state(other), Ok(State::Connected));
    w.busy = true;
    n.write(other, b"unsent".to_vec()).unwrap();
    n.poll(&mut w, 51).unwrap();
    n.restrict_to_control(control).unwrap();
    assert!(n.control_only());
    assert_eq!(n.restrict_to_control(other), Err(Error::InvalidEndpoint));
    assert_eq!(n.connect(endpoint(), 52), Err(Error::InvalidEndpoint));
    assert_eq!(n.start_resolve_ipv4(endpoint().address, "example.test", 52), Err(Error::InvalidEndpoint));
    let (udp, _) = n.open_udp(0).unwrap();
    assert_eq!(n.udp_send_to(udp, endpoint(), b"offline"), Err(Error::InvalidEndpoint));
    w.busy = false;
    n.write(control, b"ready".to_vec()).unwrap();
    sockets.get_mut::<tcp::Socket>(server).send_slice(b"blocked").unwrap();
    sockets.get_mut::<tcp::Socket>(handle).send_slice(b"next").unwrap();
    for ms in 52..200 {
        n.poll(&mut w, ms).unwrap();
        iface.poll(Instant::from_millis(ms as i64), &mut peer, &mut sockets);
    }
    assert_eq!(n.receive(control), Ok(Received::Bytes(b"next".to_vec())));
    assert_eq!(n.receive(other), Ok(Received::Pending));
    assert_eq!(sockets.get::<tcp::Socket>(server).recv_queue(), 0);
    assert_eq!(sockets.get::<tcp::Socket>(handle).recv_queue(), 5);
}

#[test]
fn listener_reads_pending_and_pooled_socket_clears_timeout_and_reno_state() {
    let (mut net, mut wire, mut peer, mut iface, mut sockets, _) = setup_config(false, 100);
    let fresh_listener = net.listen(48170).unwrap();
    assert_eq!(net.state(fresh_listener), Ok(State::Connecting));
    assert_eq!(net.receive(fresh_listener), Ok(Received::Pending));
    assert_eq!(
        net.receive_with(fresh_listener, 16, |_| 0),
        Ok(aluminos_network::ReceiveStatus::Pending)
    );
    net.release(fresh_listener).unwrap();

    // Connect and release a socket so it returns to the pool with a 100ms timeout set.
    let outbound = net.connect(endpoint(), 0).unwrap();
    net.release(outbound).unwrap();

    // Reuse the pooled socket for a passive listener: it must not inherit the 100ms timeout.
    let listener = net.listen(48171).unwrap();
    let mut client = tcp::Socket::new(
        tcp::SocketBuffer::new(vec![0; 4096]),
        tcp::SocketBuffer::new(vec![0; 4096]),
    );
    client
        .connect(iface.context(), (Ipv4Address::new(10, 0, 2, 15), 48171), 52100)
        .unwrap();
    let _handle = sockets.add(client);
    for ms in 0..30 {
        net.poll(&mut wire, ms).unwrap();
        iface.poll(Instant::from_millis(ms as i64), &mut peer, &mut sockets);
    }
    assert_eq!(net.state(listener), Ok(State::Connected));
    net.write(listener, b"0123456789".to_vec()).unwrap();
    for ms in 30..200 {
        net.poll(&mut wire, ms).unwrap();
    }
    assert_eq!(net.state(listener), Ok(State::Connected));
}
