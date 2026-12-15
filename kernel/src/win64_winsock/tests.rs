//! Host adapter regression tests linked against the generated win64_net_io ABI.
use super::*;

static SERIAL: Mutex<()> = Mutex::new(());

fn ptr<T>(value: &mut T) -> u64 {
    core::ptr::from_mut(value) as u64
}

fn bound(kind: i32, port: u16) -> u64 {
    let h = socket(AF_INET, kind, 0);
    let mut addr = SockAddrIn::new([127, 0, 0, 1], port);
    assert_eq!(bind(h, ptr(&mut addr), 16), 0);
    h
}

#[test]
fn connect_accept_reserve_before_effects_and_order_partial_sends() {
    let _guard = SERIAL.lock();
    let listener = bound(SOCK_STREAM, 49001);
    let client = bound(SOCK_STREAM, 0);
    let target = socket(AF_INET, SOCK_STREAM, 0);
    assert_eq!(listen(listener, 1), 0);
    let mut addr = SockAddrIn::new([127, 0, 0, 1], 49001);
    let mut accept_over = [0u64; 4];
    let mut output = [0u8; 68];
    let over = ptr(&mut accept_over);
    assert_eq!(
        AcceptEx(listener, target, ptr(&mut output), 4, 32, 32, 0, over),
        0
    );
    assert_eq!(WSAGetLastError(), 997);
    assert!(range_pinned(over, 32));
    assert_ne!(
        bind(target, ptr(&mut SockAddrIn::new([127, 0, 0, 1], 0)), 16),
        0
    );
    assert_eq!(ConnectEx(client, ptr(&mut addr), 16, 0, 0, 0, over), 0);
    assert_eq!(WSAGetLastError(), WSAEINVAL);
    assert_eq!(SOCKETS.lock()[&client].state, SocketState::Bound);

    let mut connect_over = [0u64; 4];
    let mut greeting = *b"test";
    assert_eq!(
        ConnectEx(
            client,
            ptr(&mut addr),
            16,
            ptr(&mut greeting),
            4,
            0,
            ptr(&mut connect_over)
        ),
        1
    );
    assert_eq!(&output[..4], b"test");
    assert_eq!(overlapped::status(listener, over), Ok(4));
    assert!(!range_pinned(over, 32));
    SOCKETS.lock().get_mut(&client).unwrap().options.snd_buf = 65536;
    let payload = vec![1u8; 65537];
    let mut first = WsaBuf {
        len: 65537,
        _pad: 0,
        buf: payload.as_ptr() as u64,
    };
    let mut tail = 2u8;
    let mut second = WsaBuf {
        len: 1,
        _pad: 0,
        buf: ptr(&mut tail),
    };
    assert_eq!(
        WSASend(client, ptr(&mut first), 1, 0, 0, over, 0),
        SOCKET_ERROR
    );
    assert_eq!(WSAGetLastError(), 997);
    assert_eq!(
        WSASend(client, ptr(&mut second), 1, 0, 0, ptr(&mut connect_over), 0),
        SOCKET_ERROR
    );
    assert_eq!(WSAGetLastError(), 997);
    let mut data = vec![0u8; 65538];
    assert_eq!(recv(target, data.as_mut_ptr() as u64, 65536, 0), 65536);
    assert_eq!(recv(target, data[65536..].as_mut_ptr() as u64, 2, 0), 2);
    assert_eq!(&data[..65537], payload.as_slice());
    assert_eq!(data[65537], 2);
    assert_eq!(overlapped::status(client, over), Ok(65537));
    assert_eq!(overlapped::status(client, ptr(&mut connect_over)), Ok(1));
    for h in [listener, client, target] {
        assert_eq!(closesocket(h), 0);
    }
}

#[test]
fn recvmsg_cancel_retire_and_close_publish_once() {
    let _guard = SERIAL.lock();
    let rx = bound(SOCK_DGRAM, 49002);
    let tx = socket(AF_INET, SOCK_DGRAM, 0);
    let port = 0x900001;
    assert_eq!(bridge::iocp_create(port, 44), 0);
    assert_eq!(bind_port(rt::pid(), rx, port, 17), Ok(()));
    assert_eq!(bind_port(rt::pid(), rx, port, 18), Err(6));
    assert_eq!(notification_modes(rx, 1), Ok(()));
    let mut output = [0u8; 3];
    let mut buf = WsaBuf {
        len: 3,
        _pad: 0,
        buf: ptr(&mut output),
    };
    let mut message = [0u64; 7];
    message[2] = ptr(&mut buf);
    message[3] = 1;
    let mut storage = [0u64; 4];
    let over = ptr(&mut storage);
    let mut addr = SockAddrIn::new([127, 0, 0, 1], 49002);
    let mut payload = *b"udp";
    let mut send_buf = WsaBuf {
        len: 3,
        _pad: 0,
        buf: ptr(&mut payload),
    };
    assert_eq!(WSARecvMsg(rx, ptr(&mut message), 0, over, 0), SOCKET_ERROR);
    assert_eq!(WSAGetLastError(), 997);
    assert_eq!(
        WSASendTo(tx, ptr(&mut send_buf), 1, 0, 0, ptr(&mut addr), 16, over, 0),
        SOCKET_ERROR
    );
    assert_eq!(WSAGetLastError(), WSAEINVAL);
    assert_eq!(overlapped::status(rx, over), Err(996));
    assert_eq!(sendto(tx, ptr(&mut payload), 3, 0, ptr(&mut addr), 16), 3);
    assert_eq!(output, payload);
    let (packet, _) = bridge::iocp_dequeue(port).unwrap();
    assert_eq!(
        (packet.key, packet.over, packet.bytes, packet.error),
        (17, over, 3, 0)
    );
    assert_eq!(sendto(tx, ptr(&mut payload), 3, 0, ptr(&mut addr), 16), 3);
    assert_eq!(WSARecvMsg(rx, ptr(&mut message), 0, over, 0), 0);
    assert_eq!(bridge::iocp_dequeue(port), Err(258));
    for i in 0..3 {
        assert_eq!(WSARecvMsg(rx, ptr(&mut message), 0, over, 0), SOCKET_ERROR);
        assert!(range_pinned(buf.buf, 3));
        match i {
            0 => {
                assert_eq!(overlapped::cancel(rx, over, false), Ok(()));
                assert_eq!(overlapped::cancel(rx, over, false), Err(1168));
                assert_eq!(overlapped::status(rx, over), Err(995));
            }
            1 => {
                overlapped::retire_thread(u64::from(rt::tid()));
                assert_eq!(storage[0], crate::win64_overlapped::PENDING);
            }
            _ => assert_eq!(closesocket(rx), 0),
        }
        assert!(!range_pinned(buf.buf, 3));
        assert_eq!(bridge::iocp_dequeue(port).unwrap().0.error, 995);
        assert_eq!(bridge::iocp_dequeue(port), Err(258));
    }
    assert_eq!(bridge::iocp_destroy(port), 0);
    assert_eq!(closesocket(tx), 0);
}

#[test]
fn listener_backlog_and_process_reclamation_recover_capacity() {
    let _guard = SERIAL.lock();
    let listener = bound(SOCK_STREAM, 49003);
    let mut addr = SockAddrIn::new([127, 0, 0, 1], 49003);
    let first = socket(AF_INET, SOCK_STREAM, 0);
    let second = socket(AF_INET, SOCK_STREAM, 0);
    assert_eq!(listen(listener, 1), 0);
    assert_eq!(connect(first, ptr(&mut addr), 16), 0);
    assert_eq!(connect(second, ptr(&mut addr), 16), SOCKET_ERROR);
    assert_eq!(listen(listener, 2), 0);
    assert_eq!(connect(second, ptr(&mut addr), 16), 0);
    assert_eq!(closesocket(listener), 0);
    assert!(is_socket_hup(&SOCKETS.lock()[&first]));
    assert!(is_socket_hup(&SOCKETS.lock()[&second]));
    assert_eq!(SOCKETS.lock().len(), 2);
    let owner = rt::pid();
    let survivor = open_socket(owner + 1, AF_INET, true).unwrap();
    for _ in 0..1024 {
        if socket(AF_INET, SOCK_STREAM, 0) == INVALID_SOCKET {
            break;
        }
    }
    assert_eq!(WSAGetLastError(), 10055);
    assert_eq!(SOCKETS.lock().len(), 1023);
    retire_process(owner);
    assert!(SOCKETS.lock().is_empty());
    assert_eq!(bridge::wnio_close_socket(owner + 1, survivor), 0);
    assert_eq!(closesocket(socket(AF_INET, SOCK_STREAM, 0)), 0);
}

struct Wire {
    host: u8,
    input: VecDeque<aluminos_net::Frame>,
    output: VecDeque<aluminos_net::Frame>,
}

impl aluminos_net::NetworkDevice for Wire {
    fn mac_address(&self) -> aluminos_net::MacAddress {
        aluminos_net::MacAddress([2, 0, 0, 0, 0, self.host])
    }
    fn transmit(&mut self, frame: aluminos_net::FrameRef<'_>) -> Result<(), aluminos_net::Error> {
        self.output.push_back(aluminos_net::Frame::copy_from(frame));
        Ok(())
    }
    fn poll(
        &mut self,
        budget: usize,
        sink: &mut dyn aluminos_net::FrameSink,
    ) -> Result<usize, aluminos_net::Error> {
        let mut count = 0;
        while count < budget && sink.can_receive() {
            let Some(frame) = self.input.pop_front() else {
                break;
            };
            sink.receive(frame.as_ref());
            count += 1;
        }
        Ok(count)
    }
}

fn endpoint(host: u8) -> (Network, Wire) {
    let wire = Wire {
        host,
        input: VecDeque::new(),
        output: VecDeque::new(),
    };
    let config = aluminos_network::Config {
        address: [10, 0, 0, host],
        prefix_len: 24,
        gateway: None,
        random_seed: u64::from(host),
        connect_timeout_ms: 0,
    };
    (Network::new(config, &wire, 0).unwrap(), wire)
}

#[test]
fn native_close_flushes_staged_bytes_and_releases_tcp_and_udp() {
    let _guard = SERIAL.lock();
    let (mut net, mut local) = endpoint(1);
    let (mut peer, mut remote) = endpoint(2);
    let listener = peer.listen(443).unwrap();
    drive_network(&mut net, 0);
    let client = bound(SOCK_STREAM, 0);
    let mut dst = SockAddrIn::new([10, 0, 0, 2], 443);
    let mut over = [0u64; 4];
    assert_eq!(
        ConnectEx(client, ptr(&mut dst), 16, 0, 0, 0, ptr(&mut over)),
        0
    );
    assert_eq!(WSAGetLastError(), 997);
    let mut sent = false;
    let payload = vec![0x5au8; 100_000];
    let mut received = Vec::new();
    for now in (1..5000).step_by(5) {
        drive_network(&mut net, now);
        flush_notifications();
        net.poll(&mut local, now).unwrap();
        remote.input.append(&mut local.output);
        peer.poll(&mut remote, now).unwrap();
        local.input.append(&mut remote.output);
        if !sent && overlapped::status(client, ptr(&mut over)) == Ok(0) {
            let mut buf = WsaBuf {
                len: payload.len() as u32,
                buf: payload.as_ptr() as u64,
                _pad: 0,
            };
            assert_eq!(
                WSASend(client, ptr(&mut buf), 1, 0, 0, ptr(&mut over), 0),
                0
            );
            assert_eq!(closesocket(client), 0);
            sent = true;
        }
        if let Ok(ReceiveStatus::End) = peer.receive_with(listener, 65536, |bytes| {
            received.extend_from_slice(bytes);
            bytes.len()
        }) {
            peer.close(listener).unwrap();
        }
        if sent && SOCKETS.lock().retired.is_empty() {
            break;
        }
    }
    assert!(sent);
    assert_eq!(received.len(), payload.len());
    assert_eq!(received, payload);
    assert!(SOCKETS.lock().retired.is_empty());
    let udp = socket(AF_INET, SOCK_DGRAM, 0);
    let mut addr = SockAddrIn::new([0; 4], 49004);
    assert_eq!(bind(udp, ptr(&mut addr), 16), 0);
    drive_network(&mut net, 5000);
    let id = match SOCKETS.lock()[&udp].transport {
        SocketTransport::NativeUdp {
            handle: Some(h), ..
        } => h.id,
        _ => panic!("missing UDP handle"),
    };
    assert_eq!(closesocket(udp), 0);
    drive_network(&mut net, 5005);
    assert_eq!(net.udp_can_recv(id), Err(NetError::InvalidConnection));
    assert!(SOCKETS.lock().retired.is_empty());
}

#[test]
fn native_accept_survives_listener_close_and_reports_event_readiness() {
    let _guard = SERIAL.lock();
    let (mut net, mut local) = endpoint(1);
    let (mut peer, mut remote) = endpoint(2);
    drive_network(&mut net, 0);
    for asynchronous in [false, true] {
        let start = if asynchronous { 5000 } else { 0 };
        let listener = socket(AF_INET, SOCK_STREAM, 0);
        let mut addr = SockAddrIn::new([0; 4], 49005);
        assert_eq!(bind(listener, ptr(&mut addr), 16), 0);
        assert_eq!(listen(listener, 1), 0);
        let mut over = [0u64; 4];
        let mut output = [0u8; 64];
        let mut target = INVALID_SOCKET;
        if asynchronous {
            target = socket(AF_INET, SOCK_STREAM, 0);
            assert_eq!(
                AcceptEx(
                    listener,
                    target,
                    ptr(&mut output),
                    0,
                    32,
                    32,
                    0,
                    ptr(&mut over)
                ),
                0
            );
            assert_eq!(WSAGetLastError(), 997);
        }
        let event = WSACreateEvent();
        assert_eq!(WSAEventSelect(listener, event, FD_ACCEPT), 0);
        let client = peer
            .connect(
                Endpoint {
                    address: [10, 0, 0, 1],
                    port: 49005,
                },
                start,
            )
            .unwrap();
        let mut accepted = false;
        let mut received = false;
        for now in (start..start + 5000).step_by(5) {
            drive_network(&mut net, now);
            flush_notifications();
            net.poll(&mut local, now).unwrap();
            remote.input.append(&mut local.output);
            peer.poll(&mut remote, now).unwrap();
            local.input.append(&mut remote.output);
            if !accepted {
                if asynchronous {
                    if overlapped::status(listener, ptr(&mut over)) != Ok(0) {
                        continue;
                    }
                } else {
                    let mut record = [0i32; 11];
                    assert_eq!(WSAEnumNetworkEvents(listener, event, ptr(&mut record)), 0);
                    if record[0] & FD_ACCEPT == 0 {
                        continue;
                    }
                    target = accept(listener, 0, 0);
                    assert_ne!(target, INVALID_SOCKET);
                }
                assert_eq!(closesocket(listener), 0);
                assert_eq!(WSACloseEvent(event), 1);
                assert_eq!(peer.write_some(client, b"after close"), Ok(11));
                accepted = true;
            }
            if !received && is_socket_readable(&SOCKETS.lock()[&target]) {
                let mut bytes = [0u8; 11];
                assert_eq!(recv(target, ptr(&mut bytes), 11, 0), 11);
                assert_eq!(&bytes, b"after close");
                assert_eq!(closesocket(target), 0);
                peer.close(client).unwrap();
                received = true;
            }
            if received && SOCKETS.lock().retired.is_empty() {
                break;
            }
        }
        assert!(received);
        assert!(SOCKETS.lock().retired.is_empty());
    }
}

#[test]
fn full_port_rejects_before_receive_and_event_bit_bypasses_port() {
    let _guard = SERIAL.lock();
    let rx = bound(SOCK_DGRAM, 49006);
    let tx = socket(AF_INET, SOCK_DGRAM, 0);
    let port = 0x900002;
    assert_eq!(bridge::iocp_create(port, 44), 0);
    assert_eq!(bind_port(rt::pid(), rx, port, 23), Ok(()));
    for n in 0..512 {
        assert_eq!(
            bridge::iocp_post(
                port,
                bridge::IocpPacket {
                    bytes: n,
                    key: 4,
                    over: 0,
                    error: 0
                }
            ),
            Ok(44)
        );
    }
    let mut payload = *b"abc";
    let mut addr = SockAddrIn::new([127, 0, 0, 1], 49006);
    assert_eq!(sendto(tx, ptr(&mut payload), 3, 0, ptr(&mut addr), 16), 3);
    let mut output = [0u8; 3];
    let mut buf = WsaBuf {
        len: 3,
        _pad: 0,
        buf: ptr(&mut output),
    };
    let mut message = [0u64; 7];
    message[2] = ptr(&mut buf);
    message[3] = 1;
    message[4] = 123;
    let event = WSACreateEvent();
    let mut storage = [17, 7, 0, event];
    let over = ptr(&mut storage);
    assert_eq!(WSARecvMsg(rx, ptr(&mut message), 0, over, 0), SOCKET_ERROR);
    assert_eq!(WSAGetLastError(), 10055);
    assert_eq!(storage, [17, 7, 0, event]);
    assert_eq!(message[4], 123);
    assert_eq!(output, [0; 3]);
    assert!(!range_pinned(buf.buf, 3));
    storage[3] = event | 1;
    assert_eq!(
        WSARecvMsg(rx, ptr(&mut message), 0, ptr(&mut storage), 0),
        0
    );
    assert_eq!(message[4], 0);
    assert_eq!(output, payload);
    assert_eq!(storage[1], 3);
    assert_eq!(WSACloseEvent(event), 1);
    assert_eq!(bridge::iocp_destroy(port), 170);
    for n in 0..512 {
        let (packet, wake) = bridge::iocp_dequeue(port).unwrap();
        assert_eq!(packet.bytes, n);
        assert_eq!(wake, if n == 511 { 0 } else { 44 });
    }
    assert_eq!(bridge::iocp_destroy(port), 170);
    assert_eq!(closesocket(rx), 0);
    assert_eq!(bridge::iocp_destroy(port), 0);
    assert_eq!(closesocket(tx), 0);
}

#[test]
fn target_close_address_change_and_process_exit_finish_exactly_once() {
    let _guard = SERIAL.lock();
    let listener = bound(SOCK_STREAM, 49007);
    let target = socket(AF_INET, SOCK_STREAM, 0);
    assert_eq!(listen(listener, 1), 0);
    let port = 0x900003;
    assert_eq!(bridge::iocp_create(port, 44), 0);
    assert_eq!(bind_port(rt::pid(), listener, port, 23), Ok(()));
    let mut storage = [0u64; 4];
    let over = ptr(&mut storage);
    let mut output = [0u8; 64];
    assert_eq!(
        AcceptEx(listener, target, ptr(&mut output), 0, 32, 32, 0, over),
        0
    );
    assert_eq!(WSAGetLastError(), 997);
    assert_eq!(closesocket(target), 0);
    assert_eq!(WSAGetOverlappedResult(listener, over, 0, 0, 0), 0);
    assert_eq!(WSAGetLastError(), 995);
    assert_eq!(bridge::iocp_dequeue(port).unwrap().0.error, 995);
    let watch = || WSAIoctl(listener, 0x2800_0017, 0, 0, 0, 0, 0, over, 0);
    assert_eq!(watch(), SOCKET_ERROR);
    assert_eq!(WSAGetLastError(), 997);
    notify_sockets();
    assert_eq!(bridge::iocp_dequeue(port), Err(258));
    namespace::changed();
    notify_sockets();
    assert_eq!(WSAGetOverlappedResult(listener, over, 0, 0, 0), 1);
    assert_eq!(bridge::iocp_dequeue(port).unwrap().0.error, 0);
    assert_eq!(watch(), SOCKET_ERROR);
    assert_eq!(WSAGetLastError(), 997);
    retire_process(rt::pid());
    assert_eq!(storage[0], crate::win64_overlapped::PENDING);
    assert!(!range_pinned(over, 32));
    assert_eq!(bridge::iocp_dequeue(port).unwrap().0.error, 995);
    assert_eq!(bridge::iocp_destroy(port), 0);
}
