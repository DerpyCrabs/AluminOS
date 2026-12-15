//! WSAEventSelect latches a record until WSAEnumNetworkEvents consumes it.
//! Deliver retained handles outside SOCKETS, serialized with enumeration.
use super::*;

static DELIVERY: Mutex<()> = Mutex::new(());

pub(super) struct EventRef {
    pub owner: u32,
    pub handle: u64,
}

impl EventRef {
    pub fn retain(handle: u64) -> Result<Option<Self>, i32> {
        if handle == 0 {
            return Ok(None);
        }
        let owner = rt::pid();
        let mut duplicate = 0;
        if rt::security_sync_id(handle).is_none()
            || !rt::duplicate_handle(u64::MAX, handle, u64::MAX, &mut duplicate, 0, 0, 2)
        {
            return Err(6);
        }
        Ok(Some(Self { owner, handle: duplicate }))
    }
}

impl Drop for EventRef {
    fn drop(&mut self) {
        rt::close_sync_handle_for_pid(self.owner, self.handle);
    }
}

pub(super) struct Selection {
    event: Arc<EventRef>,
    pub mask: i32,
    armed: i32,
    record: [i32; 11],
}

impl Selection {
    fn record(&mut self, ready: i32, error: i32) {
        let bits = ready & self.armed;
        if bits == 0 {
            return;
        }
        self.armed &= !bits;
        self.record[0] |= bits;
        for (i, code) in self.record[1..].iter_mut().enumerate() {
            if bits & (1 << i) != 0 {
                *code = error;
            }
        }
    }
}

impl SocketEntry {
    fn record_events(&mut self, writable: bool) -> Option<Arc<EventRef>> {
        let before = self.event_select.as_ref()?.record[0];
        let mut ready = 0;
        if self.state == SocketState::Listening {
            if is_socket_readable(self) {
                ready |= FD_ACCEPT;
            }
        } else {
            if socket_readable_len(self) != 0
                || (self.sock_type == SOCK_DGRAM && is_socket_readable(self))
            {
                ready |= FD_READ;
            }
            if self.state == SocketState::Connected || self.sock_type == SOCK_DGRAM {
                if self.state == SocketState::Connected && self.accepted_from.is_none() {
                    ready |= FD_CONNECT;
                }
                if writable {
                    ready |= FD_WRITE;
                }
            }
        }
        let failed = match self.state {
            SocketState::Failed(e) => Some(e),
            _ => None,
        };
        let hup = is_socket_hup(self);
        let selected = self.event_select.as_mut()?;
        selected.record(ready, 0);
        if let Some(error) = failed {
            selected.record(
                if self.connecting_failed {
                    FD_CONNECT
                } else {
                    FD_CLOSE
                },
                error,
            );
        } else if hup {
            selected.record(FD_CLOSE, 0);
        }
        (selected.record[0] != before).then(|| selected.event.clone())
    }
}

pub(super) fn record(table: &mut SocketTable) -> Vec<(u64, Arc<EventRef>)> {
    let selected: Vec<_> = table
        .iter()
        .filter(|(_, s)| s.event_select.is_some())
        .map(|(&h, s)| (h, is_socket_writable(table, h, s)))
        .collect();
    selected
        .into_iter()
        .filter_map(|(h, writable)| Some((h, table.get_mut(&h)?.record_events(writable)?)))
        .collect()
}

pub(super) fn signal(events: Vec<(u64, Arc<EventRef>)>) {
    if events.is_empty() {
        return;
    }
    let _guard = DELIVERY.lock();
    for (socket, event) in events {
        let active = SOCKETS
            .lock()
            .get(&socket)
            .and_then(|s| s.event_select.as_ref())
            .is_some_and(|s| Arc::ptr_eq(&s.event, &event) && s.record[0] != 0);
        if active {
            rt::set_event_for_pid(event.owner, event.handle);
        }
    }
}

pub(super) fn rearm(socket: u64, bit: i32) {
    let mut table = SOCKETS.lock();
    let Some(entry) = table.get(&socket).filter(|s| s.owner == rt::pid()) else {
        return;
    };
    let writable = is_socket_writable(&table, socket, entry);
    if let Some(entry) = table.get_mut(&socket)
        && let Some(selected) = &mut entry.event_select
        && selected.mask & bit != 0
    {
        selected.armed |= bit;
        if let Some(event) = entry.record_events(writable) {
            drop(table);
            signal(vec![(socket, event)]);
        }
    }
}

pub(super) fn select(socket: u64, event: u64, mask: i32) -> Result<(), i32> {
    let _guard = DELIVERY.lock();
    if !is_socket(socket) {
        return Err(WSAENOTSOCK);
    }
    if mask == 0 {
        let previous = SOCKETS
            .lock()
            .get_mut(&socket)
            .ok_or(WSAENOTSOCK)?
            .event_select
            .take();
        drop(previous);
        return Ok(());
    }
    let event = Arc::new(EventRef::retain(event)?.ok_or(WSAEINVAL)?);
    if !rt::reset_event(event.handle) {
        return Err(WSAEINVAL);
    }
    let mut table = SOCKETS.lock();
    let entry = table.get(&socket).ok_or(WSAENOTSOCK)?;
    let writable = is_socket_writable(&table, socket, entry);
    let entry = table.get_mut(&socket).ok_or(WSAENOTSOCK)?;
    entry.options.non_blocking = true;
    let previous = entry.event_select.replace(Selection {
        event,
        mask,
        armed: mask,
        record: [0; 11],
    });
    let wake = entry.record_events(writable);
    drop(table);
    drop(previous);
    if let Some(event) = wake {
        rt::set_event_for_pid(event.owner, event.handle);
    }
    Ok(())
}

pub(super) fn take(socket: u64, event: u64) -> Result<[i32; 11], i32> {
    let _guard = DELIVERY.lock();
    if !is_socket(socket) {
        return Err(WSAENOTSOCK);
    }
    if event != 0 && !rt::reset_event(event) {
        return Err(WSAEINVAL);
    }
    let mut table = SOCKETS.lock();
    let entry = table.get_mut(&socket).ok_or(WSAENOTSOCK)?;
    Ok(entry
        .event_select
        .as_mut()
        .map_or([0; 11], |s| core::mem::take(&mut s.record)))
}
