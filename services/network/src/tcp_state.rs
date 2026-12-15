//! Boundary between smoltcp's wire protocol and the owner's TCP lifecycle.
//! The kernel supplies the six operations. Standalone networks need no FFI.
use super::*;
use smoltcp::{
    iface::{PollIngressSingleResult, PollResult},
    phy::{ChecksumCapabilities, Device},
    wire::{EthernetFrame, EthernetProtocol, IpProtocol, Ipv4Packet, TcpControl, TcpPacket, TcpRepr},
};

#[derive(Clone, Copy, Default, Debug)]
pub struct TcpInput {
    pub now: u64,
    pub kind: u32,
    pub seq: u32,
    pub ack: u32,
    pub wnd: u32,
    pub bytes: u32,
}

/// Only the fields consumed by the service. DerpL owns the control block.
#[derive(Clone, Copy, Default, Debug)]
pub struct TcpReport {
    pub due: u64,
    pub status: u32,
    pub state: u32,
    pub una: u32,
    pub nxt: u32,
    pub rcv_nxt: u32,
    pub snd_wnd: u32,
    pub cwnd: u32,
}

/// Owner-only operations corresponding to the tcp_state protocol.
/// A zero generation refuses admission. All times are monotone milliseconds.
pub trait TcpStateMachine: Sync {
    fn open(&self, iss: u32, capacity: u32, backlog: u32, keep_ms: u32, now: u64) -> u64;
    fn syn(&self, listener: u64, iss: u32, seq: u32, wnd: u32, now: u64) -> u64;
    fn accept(&self, listener: u64, child: u64) -> bool;
    fn inspect(&self, tag: u64) -> TcpReport;
    fn step(&self, tag: u64, event: TcpInput) -> TcpReport;
    fn tick(&self, tag: u64, now: u64) -> TcpReport;
}

// services/network/derpl/tcp_state/{machine,control}.derp
const SYN: u32 = 1;
const SYN_ACK: u32 = 2;
const ACK: u32 = 3;
const FIN: u32 = 4;
const RESET: u32 = 5;
const SEND: u32 = 6;
const CLOSE: u32 = 7;
const ABORT: u32 = 8;
const DRAIN: u32 = 9;
const LISTEN: u32 = 1;
const SYN_SENT: u32 = 2;
const SYN_RECEIVED: u32 = 3;
const ESTABLISHED: u32 = 4;
const CLOSE_WAIT: u32 = 7;
const TIME_WAIT: u32 = 10;
const RETIRED: u32 = 6;

fn event(now: u64, kind: u32) -> TcpInput {
    TcpInput { now, kind, ..Default::default() }
}

pub(super) enum Lifecycle {
    Stack,
    StackClosing,
    Live(Flow),
    Terminal(State),
}

pub(super) struct Flow {
    machine: &'static dyn TcpStateMachine,
    tag: u64,
    // A one-shot smoltcp listener changes into the child in place. Keep
    // both leases until accept, or restore the original on a passive RST.
    parent: Option<u64>,
    report: TcpReport,
    scale: u8,
    // smoltcp chooses an opaque random ISS. Normalize local sequence space
    // to zero and learn the translation from the first transmitted SYN.
    iss: u32,
    sent_end: u32,
    fin_sent: bool,
}

impl Flow {
    fn new(machine: &'static dyn TcpStateMachine, tag: u64) -> Self {
        Self {
            machine,
            tag,
            parent: None,
            report: machine.inspect(tag),
            scale: 0,
            iss: 0,
            sent_end: 1,
            fin_sent: false,
        }
    }

    fn step(&mut self, input: TcpInput) {
        let report = self.machine.step(self.tag, input);
        if report.status != 0 {
            self.report = report;
        }
    }

    // Only successful device transmissions advance sent_end. Retransmitted
    // prefixes and probes never spend sequence space twice. If Reno runs
    // ahead of the fixed-MSS model, retry the remainder after ACK progress.
    fn commit_sent(&mut self, now: u64) {
        let r = self.report;
        if !matches!(r.state, ESTABLISHED | CLOSE_WAIT) {
            return;
        }
        let count = self.sent_end.wrapping_sub(r.nxt);
        if count != 0 {
            let credit = r.cwnd.min(r.snd_wnd).saturating_sub(r.nxt.wrapping_sub(r.una));
            let bytes = if credit == 0 { count } else { count.min(credit) };
            self.step(TcpInput { bytes, ..event(now, SEND) });
        }
        if self.fin_sent && self.sent_end == self.report.nxt {
            self.step(event(now, CLOSE));
        }
    }

    fn transmitted(&mut self, packet: Segment, now: u64) {
        if packet.control == TcpControl::Syn {
            self.iss = packet.seq;
            return;
        }
        if packet.bytes == 0 && packet.control != TcpControl::Fin {
            return;
        }
        let end = packet.seq.wrapping_sub(self.iss).wrapping_add(packet.bytes);
        if end.wrapping_sub(self.sent_end) <= BUFFER_BYTES as u32 {
            self.sent_end = end;
            self.fin_sent |= packet.control == TcpControl::Fin;
            self.commit_sent(now);
        }
    }

    fn receive(&mut self, packet: Segment, before: Snapshot, socket: &tcp::Socket, now: u64) {
        let after = socket.state();
        let r = self.report;
        if packet.control == TcpControl::Rst {
            if matches!(after, tcp::State::Closed | tcp::State::Listen) {
                self.step(TcpInput {
                    seq: packet.seq,
                    ack: packet.ack.unwrap_or(0).wrapping_sub(self.iss),
                    ..event(now, RESET)
                });
            }
            return;
        }
        if packet.control == TcpControl::Syn {
            if before.state == tcp::State::Listen && after == tcp::State::SynReceived {
                let child = self.machine.syn(self.tag, 0, packet.seq, packet.wnd, now);
                if child != 0 {
                    let listener = self.tag;
                    *self = Self::new(self.machine, child);
                    self.parent = Some(listener);
                    self.scale = packet.scale;
                }
            } else if before.state == tcp::State::SynSent && before.state != after {
                self.scale = packet.scale;
                let kind = if packet.ack.is_some() { SYN_ACK } else { SYN };
                self.step(TcpInput {
                    seq: packet.seq,
                    ack: packet.ack.unwrap_or(0).wrapping_sub(self.iss),
                    wnd: packet.wnd,
                    ..event(now, kind)
                });
            } else if r.state == SYN_RECEIVED && packet.ack.is_none() {
                self.step(TcpInput { seq: packet.seq, wnd: packet.wnd, ..event(now, SYN) });
            }
            return;
        }
        let Some(ack) = packet.ack.map(|ack| ack.wrapping_sub(self.iss)) else { return };
        // smoltcp has already trimmed overlap, rejected impossible ACKs
        // and assembled any holes. Only count newly contiguous data.
        let bytes = socket.recv_queue().saturating_sub(before.rx) as u32;
        let progress = before.state != after || bytes != 0 || before.tx > socket.send_queue();
        if !progress && (packet.seq != r.rcv_nxt || ack != r.una || packet.bytes != 0) {
            return;
        }
        let fin = packet.control == TcpControl::Fin
            && before.state != after
            && matches!(after, tcp::State::CloseWait | tcp::State::Closing | tcp::State::TimeWait);
        let wnd = packet.wnd << self.scale;
        // A cumulative ACK can cover several transmissions, including a
        // suffix previously blocked by the model's congestion credit.
        while ack.wrapping_sub(self.report.nxt) as i32 > 0 {
            let old = self.report.nxt;
            // A probe can be acknowledged by the same packet that
            // reopens the window. Apply that window before the suffix.
            let credit = if self.report.snd_wnd == 0 { wnd } else { self.report.snd_wnd };
            self.step(TcpInput { seq: self.report.rcv_nxt, ack: old, wnd: credit, ..event(now, ACK) });
            self.commit_sent(now);
            if self.report.nxt == old {
                return;
            }
        }
        self.step(TcpInput {
            seq: self.report.rcv_nxt,
            ack,
            wnd,
            bytes,
            ..event(now, if fin { FIN } else { ACK })
        });
        if let Some(listener) = self.parent
            && matches!(self.report.state, ESTABLISHED | CLOSE_WAIT)
            && self.machine.accept(listener, self.tag)
        {
            self.parent = None;
            self.machine.step(listener, event(now, CLOSE));
        }
        self.commit_sent(now);
    }
}

impl Lifecycle {
    pub(super) fn state(&self, socket: &tcp::Socket) -> State {
        match self {
            Self::Terminal(state) => *state,
            Self::Live(flow) => match flow.machine.inspect(flow.tag).state {
                LISTEN | SYN_SENT | SYN_RECEIVED => State::Connecting,
                ESTABLISHED if socket.may_send() => State::Connected,
                0 => State::Failed,
                _ => State::Closing,
            },
            Self::StackClosing if socket.state() == tcp::State::Closed => State::Closed,
            Self::Stack | Self::StackClosing => match socket.state() {
                tcp::State::Listen | tcp::State::SynSent | tcp::State::SynReceived => State::Connecting,
                tcp::State::Established => State::Connected,
                tcp::State::Closed => State::Failed,
                _ => State::Closing,
            },
        }
    }

    pub(super) fn drain(&mut self, now: u64, bytes: usize) {
        if bytes != 0
            && let Self::Live(flow) = self
        {
            flow.step(TcpInput { bytes: bytes as u32, ..event(now, DRAIN) });
        }
    }

    pub(super) fn retire(&mut self, now: u64, state: State) {
        if let Self::Live(flow) = self {
            let tag = flow.parent.unwrap_or(flow.tag);
            let kind = if state == State::Closed
                && (flow.parent.is_some() || matches!(flow.report.state, LISTEN | SYN_SENT))
            {
                CLOSE
            } else {
                ABORT
            };
            flow.machine.step(tag, event(now, kind));
        }
        *self = Self::Terminal(state);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Tuple {
    local: IpEndpoint,
    remote: IpEndpoint,
}

impl Tuple {
    fn matches(self, socket: &tcp::Socket) -> bool {
        socket.local_endpoint() == Some(self.local) && socket.remote_endpoint() == Some(self.remote)
    }
}

#[derive(Clone, Copy)]
struct Segment {
    tuple: Tuple,
    control: TcpControl,
    seq: u32,
    ack: Option<u32>,
    bytes: u32,
    wnd: u32,
    scale: u8,
}

impl Segment {
    fn parse(bytes: &[u8], rx: Option<&ChecksumCapabilities>) -> Option<Self> {
        let frame = EthernetFrame::new_checked(bytes).ok()?;
        if frame.ethertype() != EthernetProtocol::Ipv4 {
            return None;
        }
        let ip = Ipv4Packet::new_checked(frame.payload()).ok()?;
        if ip.version() != 4
            || ip.next_header() != IpProtocol::Tcp
            || ip.more_frags()
            || ip.frag_offset() != 0
            || rx.is_some_and(|c| c.ipv4.rx() && !ip.verify_checksum())
        {
            return None;
        }
        let tcp = TcpPacket::new_checked(ip.payload()).ok()?;
        let src = IpEndpoint::new(ip.src_addr().into(), tcp.src_port());
        let dst = IpEndpoint::new(ip.dst_addr().into(), tcp.dst_port());
        let t = TcpRepr::parse(&tcp, &src.addr, &dst.addr, rx.unwrap_or(&ChecksumCapabilities::ignored())).ok()?;
        let (local, remote) = if rx.is_some() { (dst, src) } else { (src, dst) };
        Some(Self {
            tuple: Tuple { local, remote },
            control: t.control,
            seq: t.seq_number.0 as u32,
            ack: t.ack_number.map(|a| a.0 as u32),
            bytes: t.payload.len() as u32,
            wnd: u32::from(t.window_len),
            scale: t.window_scale.unwrap_or(0),
        })
    }
}

pub(super) struct Transmission {
    tag: u64,
    packet: Segment,
}

struct Snapshot {
    state: tcp::State,
    tx: usize,
    rx: usize,
}

pub(super) struct TimeWait {
    id: Connection,
    tag: u64,
    tuple: Tuple,
    iss: u32,
    due: u64,
}

impl TimeWait {
    pub(super) fn occupies(&self, local: IpAddress, remote: Endpoint, port: u16) -> bool {
        self.tuple.local == IpEndpoint::new(local, port)
            && self.tuple.remote == IpEndpoint::new(Ipv4Address::from(remote.address).into(), remote.port)
    }
}

impl Network {
    /// Install before opening sockets. Reclaiming a configured Wi-Fi owner
    /// leaves all existing generation tags and timers intact.
    pub fn install_tcp_state_machine(&mut self, machine: &'static dyn TcpStateMachine) {
        self.tcp_machine.get_or_insert(machine);
    }

    pub(super) fn open_tcp(&mut self, passive: bool) -> Result<Lifecycle, Error> {
        let Some(machine) = self.tcp_machine else { return Ok(Lifecycle::Stack) };
        // Reserve storage before leasing a tag. TIME_WAIT outlives release()
        // and must not depend on allocation at FIN receipt.
        if self.time_wait.capacity() < MAX_CONNECTIONS {
            self.time_wait.try_reserve_exact(MAX_CONNECTIONS).map_err(|_| Error::Capacity)?;
        }
        let tag = machine.open(0, TCP_RECEIVE_BYTES as u32, u32::from(passive), 0, self.now);
        if tag == 0 {
            return Err(Error::Capacity);
        }
        Ok(Lifecycle::Live(Flow::new(machine, tag)))
    }

    pub(super) fn tcp_wake(&self) -> Option<u64> {
        self.entries
            .iter()
            .filter_map(|entry| {
                let due = match &entry.life {
                    Lifecycle::Live(flow) => Some(flow.report.due).filter(|due| *due != 0),
                    _ => None,
                };
                due.into_iter().chain(entry.connect_by).min()
            })
            .chain(self.time_wait.iter().map(|wait| wait.due))
            .min()
    }

    pub(super) fn tick_tcp(&mut self) {
        let now = self.now;
        if let Some(machine) = self.tcp_machine {
            self.time_wait.retain_mut(|wait| {
                if now < wait.due {
                    return true;
                }
                let report = machine.tick(wait.tag, now);
                if report.state == TIME_WAIT {
                    wait.due = report.due;
                    return true;
                }
                if let Some(entry) = self.entries.iter_mut().find(|e| e.id == wait.id) {
                    entry.life = Lifecycle::Terminal(State::Closed);
                }
                false
            });
        }
        for entry in &mut self.entries {
            let socket = self.sockets.get_mut::<tcp::Socket>(entry.socket);
            if let Lifecycle::Live(flow) = &mut entry.life
                && flow.report.due != 0
                && now >= flow.report.due
            {
                // smoltcp owns the wire retransmit/probe timers and payload
                // buffers. Its egress pass follows this owner timer delivery.
                flow.report = flow.machine.tick(flow.tag, now);
                if matches!(flow.report.status, 0 | RETIRED) {
                    if let Some(listener) = flow.parent {
                        let endpoint = socket.listen_endpoint();
                        socket.abort();
                        if socket.listen(endpoint).is_ok() {
                            *flow = Flow::new(flow.machine, listener);
                            continue;
                        }
                        flow.machine.step(listener, event(now, ABORT));
                    }
                    entry.life = Lifecycle::Terminal(State::Failed);
                    entry.connect_by = None;
                    socket.abort();
                }
            }
            // Config's absolute admission timeout also bounds a busy device
            // before a SYN is sent. It is independent of the protocol RTO.
            if entry.connect_by.is_some_and(|deadline| now >= deadline) {
                entry.life.retire(now, State::Failed);
                entry.connect_by = None;
                socket.abort();
            }
        }
    }

    fn ingress(&mut self, packet: Segment, index: usize, before: Snapshot) {
        let entry = &mut self.entries[index];
        let Lifecycle::Live(flow) = &mut entry.life else { return };
        let socket = self.sockets.get_mut::<tcp::Socket>(entry.socket);
        flow.receive(packet, before, socket, self.now);
        if socket.state() == tcp::State::Listen
            && let Some(parent) = flow.parent
        {
            if flow.report.status != RETIRED {
                flow.step(event(self.now, ABORT));
            }
            *flow = Flow::new(flow.machine, parent);
        } else if socket.state() == tcp::State::SynReceived && flow.report.state == LISTEN {
            // No registry slot for a child. Keep the listener for a later SYN.
            let endpoint = socket.listen_endpoint();
            socket.abort();
            if socket.listen(endpoint).is_err() {
                entry.life.retire(self.now, State::Failed);
            }
        } else if socket.may_send() && (flow.parent.is_some() || flow.report.state < ESTABLISHED) {
            // Never hand the application a child whose handshake or transfer
            // was rejected by the registry.
            socket.abort();
            entry.life.retire(self.now, State::Failed);
            entry.connect_by = None;
        } else if flow.report.state == TIME_WAIT {
            self.time_wait.push(TimeWait {
                id: entry.id,
                tag: flow.tag,
                tuple: packet.tuple,
                iss: flow.iss,
                due: flow.report.due,
            });
            entry.life = Lifecycle::Terminal(State::Closing);
        } else if flow.report.status == RETIRED {
            entry.connect_by = None;
            entry.life =
                Lifecycle::Terminal(if packet.control == TcpControl::Rst { State::Failed } else { State::Closed });
        } else if flow.report.state >= ESTABLISHED {
            entry.connect_by = None;
        }
    }

    fn observe_ingress(&self, packet: Segment) -> Option<(usize, Snapshot)> {
        self.entries.iter().enumerate().find_map(|(i, e)| {
            let s = self.sockets.get::<tcp::Socket>(e.socket);
            if !matches!(e.life, Lifecycle::Live(_)) || !packet.tuple.matches(s) {
                return None;
            }
            Some((i, Snapshot { state: s.state(), tx: s.send_queue(), rx: s.recv_queue() }))
        })
    }

    pub(super) fn poll_stack(&mut self, now: Instant) {
        self.adapter.remaining = WORK;
        if let Some(machine) = self.tcp_machine {
            let queued = self.adapter.tx.len();
            self.interface.poll_maintenance(now);
            let caps = self.adapter.capabilities().checksum;
            while self.adapter.remaining != 0
                && self.adapter.tx.len() < adapter::FRAMES
                && let Some(frame) = self.adapter.rx.front()
            {
                let packet = Segment::parse(frame.as_ref().bytes(), Some(&caps));
                if let Some(p) = packet
                    && let Some(wait) = self.time_wait.iter_mut().find(|w| w.tuple == p.tuple)
                {
                    if p.control == TcpControl::Fin
                        && let Some(ack) = p.ack
                    {
                        let report = machine.step(
                            wait.tag,
                            TcpInput {
                                seq: p.seq,
                                ack: ack.wrapping_sub(wait.iss),
                                bytes: p.bytes,
                                ..event(self.now, FIN)
                            },
                        );
                        if report.state == TIME_WAIT {
                            wait.due = report.due;
                        }
                    }
                    // smoltcp may already have expired its shorter TIME_WAIT.
                    // Never let a delayed packet reach a replacement listener.
                    if !self.entries.iter().any(|e| {
                        e.id == wait.id
                            && self.sockets.get::<tcp::Socket>(e.socket).state() == tcp::State::TimeWait
                    }) {
                        self.adapter.rx.pop_front();
                        self.adapter.remaining -= 1;
                        continue;
                    }
                }
                let prior = packet.and_then(|p| self.observe_ingress(p));
                if self.interface.poll_ingress_single(now, &mut self.adapter, &mut self.sockets)
                    == PollIngressSingleResult::None
                {
                    break;
                }
                let Some(p) = packet else { continue };
                if let Some((i, snapshot)) = prior {
                    self.ingress(p, i, snapshot);
                } else if p.control == TcpControl::Syn
                    && let Some((i, _)) = self.observe_ingress(p)
                {
                    // Let smoltcp select the listener when several share a port.
                    self.ingress(p, i, Snapshot { state: tcp::State::Listen, tx: 0, rx: 0 });
                }
            }
            while self.interface.poll_egress(now, &mut self.adapter, &mut self.sockets)
                == PollResult::SocketStateChanged
            {}
            for frame in self.adapter.tx.iter_mut().skip(queued) {
                let Some(packet) = Segment::parse(frame.as_ref().bytes(), None) else { continue };
                if packet.bytes == 0 && !matches!(packet.control, TcpControl::Syn | TcpControl::Fin) {
                    continue;
                }
                frame.tcp = self.entries.iter().find_map(|e| {
                    let Lifecycle::Live(flow) = &e.life else { return None };
                    packet
                        .tuple
                        .matches(self.sockets.get::<tcp::Socket>(e.socket))
                        .then_some(Transmission { tag: flow.tag, packet })
                });
            }
        } else {
            self.interface.poll(now, &mut self.adapter, &mut self.sockets);
        }
        for entry in &mut self.entries {
            let socket = self.sockets.get::<tcp::Socket>(entry.socket);
            if socket.state() == tcp::State::Closed && matches!(entry.life, Lifecycle::Live(_) | Lifecycle::Stack)
            {
                entry.life.retire(self.now, State::Failed);
                entry.connect_by = None;
            } else if matches!(entry.life, Lifecycle::Stack)
                && !matches!(socket.state(), tcp::State::SynSent | tcp::State::SynReceived)
            {
                entry.connect_by = None;
            }
        }
    }

    pub(super) fn tcp_transmitted(&mut self) {
        let Some(tx) = self.adapter.tx.front().and_then(|frame| frame.tcp.as_ref()) else { return };
        for entry in &mut self.entries {
            if let Lifecycle::Live(flow) = &mut entry.life
                && flow.tag == tx.tag
            {
                flow.transmitted(tx.packet, self.now);
                break;
            }
        }
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        let Some(machine) = self.tcp_machine else { return };
        for entry in &mut self.entries {
            entry.life.retire(self.now, State::Failed);
        }
        // No interface remains to own the tuples. TIME_WAIT rejects ABORT,
        // so deliver its final deadline on teardown of this owner only.
        for wait in &self.time_wait {
            machine.tick(wait.tag, wait.due);
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use alloc::collections::VecDeque;
    use aluminos_net::{Frame, FrameRef, FrameSink};
    use std::sync::Mutex;

    #[derive(Default)]
    struct Wire {
        address: u8,
        input: VecDeque<Frame>,
        output: VecDeque<Frame>,
        busy: bool,
    }
    impl NetworkDevice for Wire {
        fn mac_address(&self) -> MacAddress {
            MacAddress([2, 0, 0, 0, 0, self.address])
        }
        fn transmit(&mut self, frame: FrameRef<'_>) -> Result<(), aluminos_net::Error> {
            if self.busy {
                return Err(aluminos_net::Error::Busy);
            }
            self.output.push_back(Frame::copy_from(frame));
            Ok(())
        }
        fn poll(&mut self, budget: usize, sink: &mut dyn FrameSink) -> Result<usize, aluminos_net::Error> {
            let count = self.input.len().min(budget);
            for frame in self.input.drain(..count) {
                sink.receive(frame.as_ref());
            }
            Ok(count)
        }
    }

    fn owner(n: u8, machine: &'static dyn TcpStateMachine) -> (Network, Wire) {
        let wire = Wire { address: n, ..Wire::default() };
        let config = Config {
            address: [10, 0, 0, n],
            prefix_len: 24,
            gateway: None,
            random_seed: n.into(),
            connect_timeout_ms: 0,
        };
        let mut network = Network::new(config, &wire, 0).unwrap();
        network.install_tcp_state_machine(machine);
        (network, wire)
    }

    const PEER: Endpoint = Endpoint { address: [10, 0, 0, 2], port: 80 };

    // Scripted responses for one active open and one passive child. Different
    // tags deliberately share a connection ID across the two network owners.
    #[derive(Default)]
    struct Trace {
        reports: [TcpReport; 4],
        events: Vec<(u64, u32, u32)>,
        accepted: bool,
    }

    impl TcpStateMachine for Mutex<Trace> {
        fn open(&self, _: u32, _: u32, backlog: u32, _: u32, now: u64) -> u64 {
            let tag = if backlog == 0 { 1 } else { 2 };
            let mut trace = self.lock().unwrap();
            let slot = &mut trace.reports[tag];
            if slot.state != 0 {
                return 0;
            }
            *slot = TcpReport {
                status: 1,
                nxt: 1,
                state: if tag == 1 { SYN_SENT } else { LISTEN },
                due: if tag == 1 { now + 17 } else { 0 },
                ..Default::default()
            };
            tag as u64
        }
        fn syn(&self, listener: u64, _: u32, seq: u32, wnd: u32, _: u64) -> u64 {
            assert_eq!(listener, 2);
            self.lock().unwrap().reports[3] = TcpReport {
                status: 1,
                state: SYN_RECEIVED,
                nxt: 1,
                rcv_nxt: seq.wrapping_add(1),
                snd_wnd: wnd,
                ..Default::default()
            };
            3
        }
        fn accept(&self, listener: u64, child: u64) -> bool {
            assert_eq!((listener, child), (2, 3));
            let mut trace = self.lock().unwrap();
            assert!(!trace.accepted);
            trace.accepted = true;
            true
        }
        fn inspect(&self, tag: u64) -> TcpReport {
            self.lock().unwrap().reports[tag as usize]
        }
        fn step(&self, tag: u64, e: TcpInput) -> TcpReport {
            let mut trace = self.lock().unwrap_or_else(|e| e.into_inner());
            trace.events.push((tag, e.kind, e.bytes));
            let r = &mut trace.reports[tag as usize];
            match e.kind {
                ACK if r.state == 9 => {
                    assert_eq!(e.ack, r.nxt);
                    *r = TcpReport { status: RETIRED, ..Default::default() };
                }
                SYN_ACK | ACK => {
                    if matches!(r.state, SYN_SENT | SYN_RECEIVED) {
                        assert_eq!(e.ack, 1);
                        r.state = ESTABLISHED;
                        r.rcv_nxt = e.seq.wrapping_add(u32::from(e.kind == SYN_ACK));
                    }
                    r.rcv_nxt = r.rcv_nxt.wrapping_add(e.bytes);
                    r.una = e.ack;
                    r.cwnd = 2920;
                    r.snd_wnd = e.wnd;
                    r.due = 0;
                }
                SEND => r.nxt += e.bytes,
                CLOSE if tag != 2 => {
                    r.nxt += 1;
                    r.state = if tag == 1 { 5 } else { 9 };
                }
                FIN if tag == 1 => {
                    r.state = TIME_WAIT;
                    r.due = e.now + 200;
                }
                FIN => r.state = CLOSE_WAIT,
                CLOSE | ABORT => *r = TcpReport { status: RETIRED, ..Default::default() },
                DRAIN => {}
                _ => panic!("unexpected event {e:?}"),
            }
            *r
        }
        fn tick(&self, tag: u64, now: u64) -> TcpReport {
            let mut trace = self.lock().unwrap();
            let r = &mut trace.reports[tag as usize];
            assert_eq!(now, r.due);
            *r = TcpReport { status: RETIRED, ..Default::default() };
            *r
        }
    }

    #[test]
    fn registry_exhaustion_and_timer_retirement_do_not_leak_leases() {
        let machine = &*alloc::boxed::Box::leak(alloc::boxed::Box::new(Mutex::new(Trace::default())));
        let (mut net, mut wire) = owner(1, machine);
        let id = net.connect(PEER, 0).unwrap();
        assert_eq!(net.connect(PEER, 0), Err(Error::Capacity));
        net.poll(&mut wire, 0).unwrap();
        assert_eq!(net.poll_at(0), Ok(Some(17)));
        net.poll(&mut wire, 17).unwrap();
        assert_eq!(net.state(id), Ok(State::Failed));
        let next = net.connect(PEER, 17).unwrap();
        net.release(id).unwrap();
        assert_eq!(net.state(next), Ok(State::Connecting));
        drop(net);
        assert_eq!(machine.lock().unwrap().events, [(1, ABORT, 0)]);
    }

    #[test]
    fn wire_events_use_child_tag_and_wait_for_device_acceptance_and_time_wait() {
        let machine = &*alloc::boxed::Box::leak(alloc::boxed::Box::new(Mutex::new(Trace::default())));
        let (mut a, mut x) = owner(1, machine);
        let (mut b, mut y) = owner(2, machine);
        let client = a.connect(PEER, 0).unwrap();
        let server = b.listen(80).unwrap();
        let mut pump = |a: &mut Network, b: &mut Network, x: &mut Wire, times: core::ops::Range<u64>| {
            for now in times {
                a.poll(x, now).unwrap();
                y.input.append(&mut x.output);
                b.poll(&mut y, now).unwrap();
                x.input.append(&mut y.output);
            }
        };
        pump(&mut a, &mut b, &mut x, 0..10);
        assert_eq!(a.state(client), Ok(State::Connected));
        assert_eq!(b.state(server), Ok(State::Connected));
        assert!(machine.lock().unwrap().accepted);
        a.write(client, vec![1; 12]).unwrap();
        x.busy = true;
        pump(&mut a, &mut b, &mut x, 10..12);
        assert!(!machine.lock().unwrap().events.iter().any(|e| e.1 == SEND));
        x.busy = false;
        pump(&mut a, &mut b, &mut x, 12..30);
        assert_eq!(b.receive_up_to(server, 4), Ok(Received::Bytes(vec![1; 4])));
        assert_eq!(b.receive_with(server, 8, |b| b.len()), Ok(ReceiveStatus::Bytes(8)));
        a.close(client).unwrap();
        pump(&mut a, &mut b, &mut x, 30..45);
        b.close(server).unwrap();
        pump(&mut a, &mut b, &mut x, 45..60);
        let due = machine.inspect(1).due;
        assert_eq!(machine.inspect(1).state, TIME_WAIT);
        assert_eq!(b.state(server), Ok(State::Closed));
        a.release(client).unwrap();
        assert_eq!(a.state(client), Err(Error::InvalidConnection));
        assert_eq!(a.poll_at(60), Ok(Some(due)));
        a.poll(&mut x, due).unwrap();
        assert_eq!(machine.inspect(1).status, RETIRED);
        let trace = machine.lock().unwrap();
        for event in
            [(2, CLOSE, 0), (1, SEND, 12), (3, ACK, 12), (3, DRAIN, 4), (3, DRAIN, 8), (1, CLOSE, 0), (1, FIN, 0)]
        {
            assert_eq!(trace.events.iter().filter(|e| **e == event).count(), 1, "{event:?}");
        }
    }
}
