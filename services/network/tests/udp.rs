use aluminos_net::{Error as DriverError, Frame, FrameRef, FrameSink, MacAddress, NetworkDevice};
use aluminos_network::{Config, Endpoint, Error, MAX_UDP_SOCKETS, Network};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

type Queue = Rc<RefCell<VecDeque<Vec<u8>>>>;

struct VirtualNic {
    mac: MacAddress,
    rx: Queue,
    tx: Queue,
}

impl NetworkDevice for VirtualNic {
    fn mac_address(&self) -> MacAddress {
        self.mac
    }

    fn transmit(&mut self, frame: FrameRef<'_>) -> Result<(), DriverError> {
        self.tx.borrow_mut().push_back(frame.bytes().to_vec());
        Ok(())
    }

    fn poll(&mut self, budget: usize, sink: &mut dyn FrameSink) -> Result<usize, DriverError> {
        let mut count = 0;
        for _ in 0..budget {
            if !sink.can_receive() {
                break;
            }
            let Some(bytes) = self.rx.borrow_mut().pop_front() else {
                break;
            };
            sink.receive(Frame::copy_from(FrameRef::new(&bytes).unwrap()).as_ref());
            count += 1;
        }
        Ok(count)
    }
}

fn make_pair() -> (Network, VirtualNic, Network, VirtualNic) {
    let a_to_b = Queue::default();
    let b_to_a = Queue::default();
    let mut nic_a = VirtualNic {
        mac: MacAddress([2, 0, 0, 0, 0, 1]),
        rx: b_to_a.clone(),
        tx: a_to_b.clone(),
    };
    let mut nic_b = VirtualNic {
        mac: MacAddress([2, 0, 0, 0, 0, 2]),
        rx: a_to_b,
        tx: b_to_a,
    };
    let net_a = Network::new(
        Config {
            address: [10, 0, 2, 15],
            prefix_len: 24,
            gateway: Some([10, 0, 2, 2]),
            random_seed: 0x1111_2222_3333_4444,
            connect_timeout_ms: 1000,
        },
        &mut nic_a,
        0,
    )
    .unwrap();
    let net_b = Network::new(
        Config {
            address: [10, 0, 2, 2],
            prefix_len: 24,
            gateway: Some([10, 0, 2, 15]),
            random_seed: 0x5555_6666_7777_8888,
            connect_timeout_ms: 1000,
        },
        &mut nic_b,
        0,
    )
    .unwrap();
    (net_a, nic_a, net_b, nic_b)
}

#[test]
fn open_udp_ephemeral_explicit_conflict_and_rebind_after_close() {
    let (mut net, _nic, _, _) = make_pair();
    assert!(!net.needs_background_poll());

    let (ephem1, port1) = net.open_udp(0).unwrap();
    assert!(port1 >= 49152);
    assert!(net.needs_background_poll());

    let (ephem2, port2) = net.open_udp(0).unwrap();
    assert!(port2 >= 49152);
    assert_ne!(port1, port2);

    let (explicit, port_exp) = net.open_udp(27015).unwrap();
    assert_eq!(port_exp, 27015);

    // Duplicate bind on an occupied explicit or ephemeral port is rejected.
    assert_eq!(net.open_udp(27015), Err(Error::InvalidEndpoint));
    assert_eq!(net.open_udp(port1), Err(Error::InvalidEndpoint));

    // Closing releases the port so it can be re-bound cleanly.
    net.close_udp(explicit).unwrap();
    assert_eq!(net.close_udp(explicit), Err(Error::InvalidConnection));
    assert_eq!(net.udp_can_recv(explicit), Err(Error::InvalidConnection));
    let mut buf = [0u8; 64];
    assert_eq!(
        net.udp_recv_from(explicit, &mut buf),
        Err(Error::InvalidConnection)
    );
    assert_eq!(
        net.udp_send_to(
            explicit,
            Endpoint {
                address: [10, 0, 2, 2],
                port: 27015
            },
            b"hi"
        ),
        Err(Error::InvalidConnection)
    );

    let (rebound, rebound_port) = net.open_udp(27015).unwrap();
    assert_eq!(rebound_port, 27015);
    assert_ne!(rebound, explicit);

    net.close_udp(ephem1).unwrap();
    net.close_udp(ephem2).unwrap();
    net.close_udp(rebound).unwrap();
    assert!(!net.needs_background_poll());
}

#[test]
fn bidirectional_udp_datagrams_preserve_peer_and_payload() {
    let (mut client, mut nic_a, mut server, mut nic_b) = make_pair();

    let (client_sock, client_port) = client.open_udp(0).unwrap();
    let (server_sock, server_port) = server.open_udp(27018).unwrap();
    assert_eq!(server_port, 27018);

    assert_eq!(client.udp_can_recv(client_sock), Ok(false));
    assert_eq!(server.udp_can_recv(server_sock), Ok(false));
    let mut rx_buf = [0u8; 2048];
    assert_eq!(server.udp_recv_from(server_sock, &mut rx_buf), Ok(None));

    // Client -> Server
    let ping = b"steam-cm-hello-udp-payload";
    client
        .udp_send_to(
            client_sock,
            Endpoint {
                address: [10, 0, 2, 2],
                port: server_port,
            },
            ping,
        )
        .unwrap();

    // Poll both sides to resolve ARP and deliver the datagram.
    let mut received_ping = None;
    for ms in 0..20 {
        client.poll(&mut nic_a, ms).unwrap();
        server.poll(&mut nic_b, ms).unwrap();
        if server.udp_can_recv(server_sock).unwrap() {
            received_ping = server.udp_recv_from(server_sock, &mut rx_buf).unwrap();
            break;
        }
    }
    let (peer_ep, len) = received_ping.expect("server should receive client UDP datagram");
    assert_eq!(
        peer_ep,
        Endpoint {
            address: [10, 0, 2, 15],
            port: client_port,
        }
    );
    assert_eq!(&rx_buf[..len], ping);
    assert_eq!(server.udp_can_recv(server_sock), Ok(false));

    // Server -> Client reply using peer_ep learned from udp_recv_from
    let pong = b"steam-cm-pong-reply-12345";
    server.udp_send_to(server_sock, peer_ep, pong).unwrap();

    let mut received_pong = None;
    for ms in 20..40 {
        server.poll(&mut nic_b, ms).unwrap();
        client.poll(&mut nic_a, ms).unwrap();
        if client.udp_can_recv(client_sock).unwrap() {
            received_pong = client.udp_recv_from(client_sock, &mut rx_buf).unwrap();
            break;
        }
    }
    let (reply_ep, reply_len) = received_pong.expect("client should receive server UDP reply");
    assert_eq!(
        reply_ep,
        Endpoint {
            address: [10, 0, 2, 2],
            port: server_port,
        }
    );
    assert_eq!(&rx_buf[..reply_len], pong);
}

#[test]
fn udp_validation_and_capacity_limits() {
    let (mut net, _nic, _, _) = make_pair();
    let (sock, _) = net.open_udp(0).unwrap();

    // Reject zero port, loopback, unspecified, multicast, and oversized payload.
    assert_eq!(
        net.udp_send_to(
            sock,
            Endpoint {
                address: [10, 0, 2, 2],
                port: 0
            },
            b"x"
        ),
        Err(Error::InvalidEndpoint)
    );
    assert_eq!(
        net.udp_send_to(
            sock,
            Endpoint {
                address: [127, 0, 0, 1],
                port: 1234
            },
            b"x"
        ),
        Err(Error::InvalidEndpoint)
    );
    assert_eq!(
        net.udp_send_to(
            sock,
            Endpoint {
                address: [0, 0, 0, 0],
                port: 1234
            },
            b"x"
        ),
        Err(Error::InvalidEndpoint)
    );
    let oversized = vec![0xAA; 65_508];
    assert_eq!(
        net.udp_send_to(
            sock,
            Endpoint {
                address: [10, 0, 2, 2],
                port: 1234
            },
            &oversized
        ),
        Err(Error::InvalidEndpoint)
    );

    // Broadcast destination is accepted.
    net.udp_send_to(
        sock,
        Endpoint {
            address: [255, 255, 255, 255],
            port: 27036,
        },
        b"lan-discover",
    )
    .unwrap();

    // Filling the TX buffer without polling maps BufferFull to Error::WouldBlock.
    let mut blocked = false;
    for _ in 0..64 {
        match net.udp_send_to(
            sock,
            Endpoint {
                address: [10, 0, 2, 2],
                port: 27036,
            },
            &[0x55; 1024],
        ) {
            Ok(()) => {}
            Err(Error::WouldBlock) => {
                blocked = true;
                break;
            }
            Err(other) => panic!("unexpected error while filling UDP TX buffer: {other:?}"),
        }
    }
    assert!(blocked, "expected Error::WouldBlock when UDP TX queue fills");

    // Enforce MAX_UDP_SOCKETS capacity.
    let mut handles = vec![sock];
    for _ in 1..MAX_UDP_SOCKETS {
        let (h, _) = net.open_udp(0).unwrap();
        handles.push(h);
    }
    assert_eq!(net.open_udp(0), Err(Error::Capacity));

    // Freeing one slot lets another socket open.
    net.close_udp(handles.pop().unwrap()).unwrap();
    let (extra, _) = net.open_udp(0).unwrap();
    handles.push(extra);
    for h in handles {
        net.close_udp(h).unwrap();
    }
}
