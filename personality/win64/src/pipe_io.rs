//! Overlapped byte streams. Only the issuer supplies a guest destination.
//! Writes snapshot the submitted bytes, and completion owns its read data.
use crate::process::{KernelObjectId, NamedPipeState, PipeError, PipeTable};
use alloc::{collections::VecDeque, vec, vec::Vec};

pub enum Operation {
    Connect,
    Read(usize),
    Write(Vec<u8>),
}

struct Request<T> {
    endpoint: KernelObjectId,
    tag: T,
    operation: Operation,
    written: usize,
}

pub enum Transfer {
    Read(Vec<u8>),
    Sent(usize),
}

impl<T> Request<T> {
    fn step(&mut self, pipes: &mut PipeTable) -> Result<Transfer, PipeError> {
        match &self.operation {
            Operation::Connect => match pipes.named_pipe_state(self.endpoint) {
                Some(NamedPipeState::Connected) => Ok(Transfer::Sent(0)),
                Some(NamedPipeState::Listening) => Err(PipeError::WouldBlock),
                _ => Err(PipeError::NotConnected),
            },
            Operation::Read(capacity) => {
                let ready = pipes.available(self.endpoint)?;
                // Probe an empty endpoint with one byte to distinguish EOF.
                let mut bytes = vec![0; (*capacity).min(ready.max(1))];
                let count = pipes.read(self.endpoint, &mut bytes)?;
                bytes.truncate(count);
                Ok(Transfer::Read(bytes))
            }
            Operation::Write(bytes) => {
                self.written += pipes.write(self.endpoint, &bytes[self.written..])?;
                if self.written == bytes.len() {
                    Ok(Transfer::Sent(self.written))
                } else {
                    Err(PipeError::WouldBlock)
                }
            }
        }
    }
}

pub struct PendingIo<T>(VecDeque<Request<T>>);

impl<T> PendingIo<T> {
    pub const fn new() -> Self {
        Self(VecDeque::new())
    }

    pub fn contains(&self, predicate: impl Fn(&T) -> bool) -> bool {
        self.0.iter().any(|r| predicate(&r.tag))
    }

    pub fn submit(&mut self, endpoint: KernelObjectId, tag: T, operation: Operation) {
        self.0.push_back(Request {
            endpoint,
            tag,
            operation,
            written: 0,
        });
    }

    /// Revisit blocked operations after a transfer in the opposite direction.
    /// No polling thread or scheduler wakeup is needed for an idle pipe.
    pub fn progress(
        &mut self,
        pipes: &mut PipeTable,
        mut complete: impl FnMut(T, Result<Transfer, PipeError>),
    ) {
        loop {
            let mut changed = false;
            let mut blocked = alloc::collections::BTreeSet::new();
            for _ in 0..self.0.len() {
                let mut req = self.0.pop_front().unwrap();
                let lane = (req.endpoint.0, matches!(req.operation, Operation::Write(_)));
                if blocked.contains(&lane) {
                    self.0.push_back(req);
                    continue;
                }
                let before = req.written;
                match req.step(pipes) {
                    Err(PipeError::WouldBlock) => {
                        blocked.insert(lane);
                        changed |= req.written != before;
                        self.0.push_back(req);
                    }
                    result => {
                        changed = true;
                        complete(req.tag, result);
                    }
                }
            }
            if !changed || self.0.is_empty() {
                break;
            }
        }
    }

    pub fn cancel(&mut self, predicate: impl Fn(&T) -> bool, mut finish: impl FnMut(T)) {
        for _ in 0..self.0.len() {
            let req = self.0.pop_front().unwrap();
            if predicate(&req.tag) {
                finish(req.tag);
            } else {
                self.0.push_back(req);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::ProcessId;
    #[test]
    fn connect_pending_reads_and_peer_shutdown_finish_once() {
        let mut pipes = PipeTable::new();
        let name = r"\\.\pipe\async";
        let pid = ProcessId::from_raw(0x400).unwrap();
        let server = pipes
            .create_named_pipe(name, pid, 1, Some(8), Some(8))
            .unwrap()
            .server_object;
        let mut queue = PendingIo::new();
        queue.submit(server, 1, Operation::Connect);
        queue.progress(&mut pipes, |_, _| panic!());
        let client = pipes.connect_named_pipe(name, pid).unwrap().client_object;
        let mut done = Vec::new();
        queue.progress(&mut pipes, |id, result| {
            assert!(matches!(result, Ok(Transfer::Sent(0))));
            done.push(id);
        });
        for i in 2..=4 {
            queue.submit(server, i, Operation::Read(4));
        }
        queue.progress(&mut pipes, |_, _| panic!());
        queue.cancel(|id| *id == 3, |id| done.push(id));
        pipes.write(client, b"msg").unwrap();
        queue.progress(&mut pipes, |id, result| {
            assert!(matches!(result, Ok(Transfer::Read(data)) if data==b"msg"));
            done.push(id);
        });
        pipes.close(client).unwrap();
        queue.progress(&mut pipes, |id, result| {
            assert!(matches!(
                result,
                Err(PipeError::Eof | PipeError::BrokenPipe)
            ));
            done.push(id);
        });
        assert_eq!(done, [1, 3, 2, 4]);
        assert!(!queue.contains(|_| true));
    }

    #[test]
    fn partial_writes_finish_in_order_without_replaying_prefixes() {
        let mut pipes = PipeTable::new();
        let pair = pipes.create_anonymous_pipe(Some(3)).unwrap();
        let mut queue = PendingIo::new();
        queue.submit(pair.write_object, 1, Operation::Write(b"abcde".to_vec()));
        queue.submit(pair.write_object, 2, Operation::Write(b"fg".to_vec()));
        queue.progress(&mut pipes, |_, _| panic!());
        let mut data = Vec::new();
        let mut sizes = Vec::new();
        for i in 3..=7 {
            queue.submit(pair.read_object, i, Operation::Read(2));
        }
        queue.progress(&mut pipes, |id, result| match result.unwrap() {
            Transfer::Read(bytes) => data.extend(bytes),
            Transfer::Sent(n) => sizes.push((id, n)),
        });
        assert_eq!(sizes, [(1, 5), (2, 2)]);
        assert_eq!(data, b"abcdefg");
    }
}

use crate::process::HandleFlags;
use alloc::collections::BTreeMap;

#[derive(Clone, Copy)]
pub struct PipeHandle {
    pub object_id: KernelObjectId,
    pub is_server: bool,
    pub pipe_mode: u32,
    pub modes: u8,
    pub flags: HandleFlags,
    pub access: u32,
}

impl PipeHandle {
    pub fn duplicate(mut self, access: Option<u32>, inherit: bool) -> Option<Self> {
        if let Some(mask) = access {
            let rights = file_rights(mask);
            if rights & !self.access != 0 {
                return None;
            }
            self.access = rights;
        }
        self.flags = HandleFlags(u32::from(inherit));
        Some(self)
    }
}

pub fn file_rights(access: u32) -> u32 {
    let mut granted = access & 0x0fff_ffff;
    for (generic, rights) in [
        (0x80000000, 0x120089),
        (0x40000000, 0x120116),
        (0x20000000, 0x1200a0),
        (0x10000000, 0x1f01ff),
    ] {
        if access & generic != 0 {
            granted |= rights;
        }
    }
    granted
}

pub type PipeHandles = BTreeMap<(u32, u64), PipeHandle>;

/// Publish the child's references before its first instruction. Closing the
/// parent's copy cannot invalidate the inherited handle or signal EOF.
pub fn inherit(
    pipes: &mut PipeTable,
    handles: &mut PipeHandles,
    parent: u32,
    child: u32,
    list: Option<&[u64]>,
) -> Result<usize, PipeError> {
    let mut copies = Vec::new();
    for (&(_, h), entry) in handles.range((parent, 0)..=(parent, u64::MAX)) {
        if entry.flags.is_inheritable() && list.is_none_or(|l| l.contains(&h)) {
            if handles.contains_key(&(child, h)) {
                return Err(PipeError::InvalidPipe);
            }
            copies.push(((child, h), *entry));
        }
    }
    for (i, (_, entry)) in copies.iter().enumerate() {
        if let Err(e) = pipes.add_ref(entry.object_id) {
            for (_, prev) in &copies[..i] {
                let _ = pipes.close(prev.object_id);
            }
            return Err(e);
        }
    }
    let count = copies.len();
    handles.extend(copies);
    Ok(count)
}

#[test]
fn parent_close_leaves_only_selected_child_endpoints_live() {
    use crate::process::ProcessId;
    let mut pipes = PipeTable::new();
    let pid = ProcessId::from_raw(0x400).unwrap();
    let name = r"\\.\pipe\ipc";
    let server = pipes
        .create_named_pipe(name, pid, 1, None, None)
        .unwrap()
        .server_object;
    let client = pipes.connect_named_pipe(name, pid).unwrap().client_object;
    let entry = PipeHandle {
        object_id: client,
        is_server: false,
        pipe_mode: 0,
        modes: 0,
        flags: HandleFlags::INHERIT,
        access: file_rights(0xc0000000),
    };
    let mut handles = PipeHandles::new();
    handles.insert((10, 12), entry);
    handles.insert(
        (10, 16),
        PipeHandle {
            object_id: server,
            is_server: true,
            ..entry
        },
    );
    assert_eq!(
        inherit(&mut pipes, &mut handles, 10, 11, Some(&[12])),
        Ok(1)
    );
    assert!(!handles.contains_key(&(11, 16)));
    pipes
        .close(handles.remove(&(10, 12)).unwrap().object_id)
        .unwrap();
    pipes.write(server, b"hello").unwrap();
    let child = handles[&(11, 12)];
    let mut data = [0; 5];
    assert_eq!(pipes.read(child.object_id, &mut data), Ok(5));
    assert_eq!(&data, b"hello");
    let read = child.duplicate(Some(0x80000000), false).unwrap();
    assert!(read.duplicate(Some(2), false).is_none());
    assert!(!read.flags.is_inheritable());
    pipes.close(child.object_id).unwrap();
    assert_eq!(pipes.write(server, b"?"), Err(PipeError::BrokenPipe));
}
