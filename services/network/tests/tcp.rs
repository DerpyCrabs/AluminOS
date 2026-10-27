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
fn setup() -> (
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
        tcp::SocketBuffer::new(vec![0; 8192]),
        tcp::SocketBuffer::new(vec![0; 8192]),
    );
    socket.listen(443).unwrap();
    let handle = sockets.add(socket);
    let net = Network::new(
        Config {
            address: [10, 0, 2, 15],
            prefix_len: 24,
            gateway: Some([10, 0, 2, 2]),
            random_seed: 123,
            connect_timeout_ms: 1000,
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
    n.write(c, request.clone()).unwrap();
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
    let ids: Vec<_> = (0..MAX_CONNECTIONS).map(|_| network.connect(endpoint(), 0).unwrap()).collect();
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
