//! Only the network owner touches instance-local handles. DerpL owns the
//! retirement sequence and deadline. Rust retains the bytes and token mapping.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Native<T> {
    pub token: u64,
    pub id: T,
}

impl<T> Native<T> {
    pub fn register(pid: u32, socket: u64, id: T) -> Result<Self, i32> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let token = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| 10055)?;
        check(wnio::wnio_register_native(pid, socket, token))?;
        Ok(Self { token, id })
    }
}

pub(super) enum Retired {
    Tcp {
        id: Connection,
        staged: VecDeque<u8>,
        abort_at: Option<u64>,
    },
    Udp(UdpSocket),
}

impl Retired {
    pub fn tcp(id: Connection, staged: VecDeque<u8>) -> Self {
        Self::Tcp {
            id,
            staged,
            abort_at: None,
        }
    }

    fn perform(&mut self, net: &mut Network, kind: u32, now: u64) -> Result<bool, NetError> {
        match (kind, self) {
            (
                1,
                Self::Tcp {
                    id,
                    staged,
                    abort_at,
                },
            ) => {
                // A successful WSASend may still be staged. Allow up to 3s
                // for backpressure before aborting the unsent tail. DerpL's
                // independent FIN deadline starts only after close succeeds.
                let deadline = *abort_at.get_or_insert_with(|| now.saturating_add(3000));
                if !staged.is_empty() && now < deadline {
                    let head = staged.as_slices().0;
                    match net.write_some(*id, &head[..head.len().min(65536)]) {
                        Ok(n) => {
                            staged.drain(..n);
                            if !staged.is_empty() {
                                return Err(NetError::WouldBlock);
                            }
                        }
                        Err(NetError::WouldBlock) => return Err(NetError::WouldBlock),
                        Err(_) => {} // terminal transport, no further writes possible
                    }
                }
                net.close(*id)?;
                Ok(false)
            }
            (2, Self::Tcp { id, .. }) => Ok(matches!(
                net.state(*id)?,
                NetTcpState::Failed | NetTcpState::Closed
            )),
            (3, Self::Tcp { id, .. }) => net.release(*id).map(|_| true),
            (4, Self::Udp(id)) => net.close_udp(*id).map(|_| true),
            _ => Err(NetError::InvalidConfig),
        }
    }
}

pub(super) fn drain(net: &mut Network, retired: &mut BTreeMap<u64, Retired>, now: u64) -> bool {
    // At most one command per token per pass. Hold acknowledgements until
    // polling ends so one pending FIN cannot consume the entire budget.
    let mut batch = [(0u64, 0u64, 0u32); 32];
    let mut count = 0;
    for slot in batch.iter_mut().take(retired.len()) {
        let action = wnio::wnio_poll_native_sockets();
        if action.ticket == 0 {
            break;
        }
        *slot = (action.ticket, action.token, action.kind);
        count += 1;
    }
    for &(ticket, token, kind) in &batch[..count] {
        let result = retired
            .get_mut(&token)
            .ok_or(NetError::InvalidConfig)
            .and_then(|item| item.perform(net, kind, now));
        // A missing handle has already been released by the owner.
        let (success, drained) = match result {
            Ok(done) => (true, done),
            Err(NetError::InvalidConnection) => (true, true),
            Err(_) => (false, false),
        };
        if wnio::wnio_acknowledge(ticket, now, success, drained) && success && matches!(kind, 3 | 4)
        {
            retired.remove(&token);
        }
    }
    !retired.is_empty()
}
