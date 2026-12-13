//! WSAEventSelect latches a record until WSAEnumNetworkEvents consumes it.
//! One SOCKETS critical section covers both the record and the event object.
use super::*;

pub(super) struct Selection {
    pub event: u64,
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
        rt::set_event(self.event);
    }
}

impl SocketEntry {
    pub(super) fn record_events(&mut self) {
        if self.event_select.is_none() {
            return;
        }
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
                if is_socket_writable(self) {
                    ready |= FD_WRITE;
                }
            }
        }
        let failed = match self.state {
            SocketState::Failed(e) => Some(e),
            _ => None,
        };
        let hup = is_socket_hup(self);
        let selected = self.event_select.as_mut().unwrap();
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
    }
}

pub(super) fn rearm(socket: u64, bit: i32) {
    if let Some(entry) = SOCKETS.lock().get_mut(&socket)
        && let Some(selected) = &mut entry.event_select
        && selected.mask & bit != 0
    {
        selected.armed |= bit;
        entry.record_events();
    }
}

pub(super) fn select(socket: u64, event: u64, mask: i32) -> Result<(), i32> {
    let mut table = SOCKETS.lock();
    let entry = table.get_mut(&socket).ok_or(WSAENOTSOCK)?;
    if mask == 0 {
        entry.event_select = None;
        return Ok(());
    }
    if event == 0 || !rt::reset_event(event) {
        return Err(WSAEINVAL);
    }
    entry.options.non_blocking = true;
    entry.event_select = Some(Selection {
        event,
        mask,
        armed: mask,
        record: [0; 11],
    });
    entry.record_events();
    Ok(())
}

pub(super) fn take(socket: u64, event: u64) -> Result<[i32; 11], i32> {
    let mut table = SOCKETS.lock();
    let entry = table.get_mut(&socket).ok_or(WSAENOTSOCK)?;
    if event != 0 && !rt::reset_event(event) {
        return Err(WSAEINVAL);
    }
    Ok(entry
        .event_select
        .as_mut()
        .map_or([0; 11], |s| core::mem::take(&mut s.record)))
}
