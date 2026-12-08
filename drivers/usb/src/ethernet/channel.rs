//! Exclusive NetworkDevice client and USB/Wi-Fi owner exchange CPU-owned frames only.
//! Locks never span controller access, consumer callbacks or notifications.
use alloc::{collections::VecDeque, sync::Arc};
use aluminos_net::{ChecksumOffload, Error, Frame, FrameRef, FrameSink, MacAddress, NetworkDevice};
pub const RX_CAPACITY: usize = 8;
pub trait Notify: Send + Sync {
    fn request(&self);
    fn completion(&self);
}
struct State {
    tx_queue: VecDeque<Frame>,
    tx_inflight: usize,
    tx_completed: usize,
    tx_cap: usize,
    rx: VecDeque<Frame>,
    rx_cap: usize,
    pipelined: bool,
    closed: bool,
}
struct Shared {
    state: spin::Mutex<State>,
    notify: Arc<dyn Notify>,
}
pub struct Owner {
    shared: Arc<Shared>,
}
pub struct Client {
    shared: Arc<Shared>,
    mac: MacAddress,
    offload: ChecksumOffload,
}
impl Client {
    pub fn set_checksum_offload(&mut self, offload: ChecksumOffload) {
        self.offload = offload;
    }
}
pub fn pair(mac: MacAddress, notify: Arc<dyn Notify>) -> (Owner, Client) {
    let shared = Arc::new(Shared {
        state: spin::Mutex::new(State {
            tx_queue: VecDeque::new(),
            tx_inflight: 0,
            tx_completed: 0,
            tx_cap: 1,
            rx: VecDeque::new(),
            rx_cap: RX_CAPACITY,
            pipelined: false,
            closed: false,
        }),
        notify,
    });
    (Owner { shared: shared.clone() }, Client { shared, mac, offload: ChecksumOffload::default() })
}
/// High-throughput pipelined channel for multi-hundred-Mbps Wi-Fi and USB NICs.
/// Supports multiple queued/in-flight TX frames and deep RX buffering with
/// coalesced cross-CPU notifications.
pub fn pair_pipelined(
    mac: MacAddress,
    notify: Arc<dyn Notify>,
    rx_capacity: usize,
    tx_capacity: usize,
) -> (Owner, Client) {
    let rx_cap = rx_capacity.max(RX_CAPACITY);
    let tx_cap = tx_capacity.max(1);
    let shared = Arc::new(Shared {
        state: spin::Mutex::new(State {
            tx_queue: VecDeque::new(),
            tx_inflight: 0,
            tx_completed: 0,
            tx_cap,
            rx: VecDeque::new(),
            rx_cap,
            pipelined: true,
            closed: false,
        }),
        notify,
    });
    (Owner { shared: shared.clone() }, Client { shared, mac, offload: ChecksumOffload::default() })
}
impl Shared {
    fn close(&self) {
        let changed = {
            let mut s = self.state.lock();
            let changed = !s.closed;
            s.closed = true;
            s.tx_queue.clear();
            s.tx_inflight = 0;
            s.tx_completed = 0;
            s.rx.clear();
            changed
        };
        if changed {
            self.notify.request();
            self.notify.completion();
        }
    }
}
impl Owner {
    /// Moves the next queued frame once. Active transfers continue to apply
    /// backpressure until their completions are reclaimed by the client.
    pub fn take_transmit(&mut self) -> Option<Frame> {
        let mut s = self.shared.state.lock();
        if s.closed {
            return None;
        }
        let frame = s.tx_queue.pop_front()?;
        s.tx_inflight += 1;
        Some(frame)
    }
    pub fn transmitted(&mut self) -> Result<(), Error> {
        self.transmitted_n(1)
    }
    /// Retire `count` completed outbound frames with a single completion wake.
    pub fn transmitted_n(&mut self, count: usize) -> Result<(), Error> {
        if count == 0 {
            return Ok(());
        }
        {
            let mut s = self.shared.state.lock();
            if s.closed {
                return Err(Error::Device);
            }
            if s.tx_inflight < count {
                return Err(Error::Protocol);
            }
            s.tx_inflight -= count;
            if s.pipelined {
                // Pipelined clients reclaim TX credits immediately on completion so
                // burst transmits do not stall behind an intermediate poll round-trip.
                s.tx_completed += count;
            } else {
                s.tx_completed += count;
            }
        }
        self.shared.notify.completion();
        Ok(())
    }
    /// Push a received frame without waking the network worker on every packet;
    /// pair with `flush_rx()` at the end of a hardware RX burst.
    pub fn receive_coalesced(&mut self, frame: FrameRef<'_>) -> bool {
        let mut s = self.shared.state.lock();
        if s.closed || s.rx.len() >= s.rx_cap {
            return false;
        }
        s.rx.push_back(Frame::copy_from(frame));
        true
    }
    pub fn flush_rx(&self) {
        self.shared.notify.completion();
    }
    pub fn closed(&self) -> bool {
        self.shared.state.lock().closed
    }
    pub fn has_request(&self) -> bool {
        let s = self.shared.state.lock();
        s.closed || !s.tx_queue.is_empty()
    }
    pub fn close(&mut self) {
        self.shared.close();
    }
}
impl FrameSink for Owner {
    fn can_receive(&self) -> bool {
        let s = self.shared.state.lock();
        !s.closed && s.rx.len() < s.rx_cap
    }
    fn receive(&mut self, frame: FrameRef<'_>) {
        let notify = {
            let mut s = self.shared.state.lock();
            if s.closed {
                return;
            }
            assert!(s.rx.len() < s.rx_cap);
            let was_empty = s.rx.is_empty();
            s.rx.push_back(Frame::copy_from(frame));
            !s.pipelined || was_empty
        };
        if notify {
            self.shared.notify.completion();
        }
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        self.shared.close();
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        self.shared.close();
    }
}
impl Client {
    /// Runtime registers/arms its completion event before this readiness check.
    /// The owner uses the paired request event for TX and newly freed RX space.
    pub fn prepare_wait(&self) -> Result<bool, Error> {
        let s = self.shared.state.lock();
        if s.closed {
            return Err(Error::Device);
        }
        Ok(s.tx_completed != 0 || !s.rx.is_empty())
    }
    fn enqueue_tx(&mut self, frame: FrameRef<'_>, notify_now: bool) -> Result<(), Error> {
        let should_notify = {
            let mut s = self.shared.state.lock();
            if s.closed {
                return Err(Error::Device);
            }
            let used = if s.pipelined {
                s.tx_queue.len() + s.tx_inflight
            } else {
                s.tx_queue.len() + s.tx_inflight + s.tx_completed
            };
            if used >= s.tx_cap {
                return Err(Error::Busy);
            }
            s.tx_queue.push_back(Frame::copy_from(frame));
            !s.pipelined || notify_now
        };
        if should_notify {
            self.shared.notify.request();
        }
        Ok(())
    }
}
impl NetworkDevice for Client {
    fn mac_address(&self) -> MacAddress {
        self.mac
    }
    fn checksum_offload(&self) -> ChecksumOffload {
        self.offload
    }
    fn transmit(&mut self, frame: FrameRef<'_>) -> Result<(), Error> {
        self.enqueue_tx(frame, true)
    }
    fn transmit_more(&mut self, frame: FrameRef<'_>, more: bool) -> Result<(), Error> {
        self.enqueue_tx(frame, !more)
    }
    fn flush_tx(&mut self) -> Result<(), Error> {
        let has_tx = {
            let s = self.shared.state.lock();
            if s.closed {
                return Err(Error::Device);
            }
            s.pipelined && !s.tx_queue.is_empty()
        };
        if has_tx {
            self.shared.notify.request();
        }
        Ok(())
    }
    fn poll(&mut self, budget: usize, sink: &mut dyn FrameSink) -> Result<usize, Error> {
        if budget == 0 {
            return Ok(0);
        }
        let (mut count, rx_cap, pipelined) = {
            let mut s = self.shared.state.lock();
            if s.closed {
                return Err(Error::Device);
            }
            let reclaimed = if s.tx_completed != 0 {
                let n = if s.pipelined {
                    s.tx_completed.min(budget)
                } else {
                    1
                };
                s.tx_completed -= n;
                n
            } else {
                0
            };
            (reclaimed, s.rx_cap, s.pipelined)
        };
        let mut rx_drained = 0usize;
        let mut rx_was_full = false;
        // Reclaim TX even when the consumer cannot accept RX. All callbacks run
        // outside the lock; only this exclusive client removes received frames.
        let limit = if pipelined {
            budget.min(rx_cap)
        } else {
            budget.min(rx_cap + 1)
        };
        while (if pipelined { rx_drained } else { count }) < limit && sink.can_receive() {
            let frame = {
                let mut s = self.shared.state.lock();
                if s.closed {
                    return Err(Error::Device);
                }
                if s.rx.len() >= s.rx_cap {
                    rx_was_full = true;
                }
                s.rx.pop_front()
            };
            let Some(frame) = frame else {
                break;
            };
            if !pipelined {
                self.shared.notify.request();
            }
            sink.receive(frame.as_ref());
            count += 1;
            rx_drained += 1;
        }
        if pipelined && rx_drained > 0 && rx_was_full {
            self.shared.notify.request();
        }
        Ok(count)
    }
}
