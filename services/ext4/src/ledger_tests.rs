#![forbid(unsafe_code)]
extern crate std;
use super::*;
use aluminos_block::{Error as Io, Geometry};
use std::{cell::RefCell, collections::VecDeque, vec::Vec};

#[derive(Default)]
struct Trace {
    events: Vec<&'static str>,
    tid: u64,
    claims: Vec<(u32, u32, u32)>,
    reject_tree: bool,
    fail_flush: bool,
}
std::thread_local!(static TRACE: RefCell<Trace> = RefCell::default());

fn record(name: &'static str) {
    TRACE.with_borrow_mut(|t| t.events.push(name));
}
fn transition(tid: u64, name: &'static str) -> Result<(), Error> {
    TRACE.with_borrow(|t| assert_eq!(t.tid, tid));
    record(name);
    Ok(())
}
static HOOKS: JournalExtentHooks = JournalExtentHooks {
    journal_begin: || {
        record("begin");
        Ok(TRACE.with_borrow_mut(|t| {
            t.tid += 1;
            t.tid
        }))
    },
    journal_body_durable: |tid| transition(tid, "body"),
    journal_commit_durable: |tid| {
        TRACE.with_borrow_mut(|t| t.claims.clear());
        transition(tid, "commit")
    },
    journal_checkpoint: |tid| transition(tid, "checkpoint"),
    journal_abort: || record("abort"),
    reserve_blocks: |group, first, len| {
        assert!(len > 0 && first + len <= 32768);
        TRACE.with_borrow_mut(|t| t.claims.push((group, first, len)));
        record("blocks");
        Ok(())
    },
    reserve_inode: |group, index| {
        assert!(index < 32768);
        TRACE.with_borrow_mut(|t| t.claims.push((group, index, 0)));
        record("inode");
        Ok(())
    },
    rollback_allocations: || {
        TRACE.with_borrow_mut(|t| t.claims.clear());
        record("rollback");
        Ok(())
    },
    validate_extents: |runs, keep| {
        assert!(runs.len() <= 16);
        if let Some(keep) = keep {
            assert_eq!(keep, 1);
            assert_eq!(runs[0].0, 0);
            record("trim");
        }
        if TRACE.with_borrow(|t| t.reject_tree) {
            return Err(Error::Unsupported);
        }
        Ok(())
    },
};

pub(crate) struct Disk {
    pub(crate) data: Vec<u8>,
    queue: VecDeque<Completion>,
    fua: bool,
}
impl Disk {
    pub(crate) fn new(data: Vec<u8>) -> Self {
        Self {
            data,
            queue: VecDeque::new(),
            fua: false,
        }
    }
}
impl BlockDevice for Disk {
    fn geometry(&self) -> Geometry {
        Geometry {
            sectors: self.data.len() as u64 / 512,
            read_only: false,
        }
    }
    fn queue_depth(&self) -> usize {
        4
    }
    fn max_transfer_sectors(&self) -> u32 {
        128
    }
    fn supports_flush(&self) -> bool {
        true
    }
    fn supports_fua(&self) -> bool {
        self.fua
    }
    fn try_read(&mut self, sector: u64, sectors: u32) -> Result<(), Io> {
        let start = sector as usize * 512;
        let data = self.data[start..start + sectors as usize * 512]
            .to_vec()
            .into();
        self.queue.push_back(Completion::Read { sector, data });
        Ok(())
    }
    fn try_write(&mut self, sector: u64, data: &[u8]) -> Result<(), Io> {
        let start = sector as usize * 512;
        self.data[start..start + data.len()].copy_from_slice(data);
        self.queue.push_back(Completion::Write {
            sector,
            sectors: (data.len() / 512) as u32,
        });
        Ok(())
    }
    fn try_write_fua(&mut self, sector: u64, data: &[u8]) -> Result<(), Io> {
        record("fua");
        self.try_write(sector, data)
    }
    fn try_flush(&mut self) -> Result<(), Io> {
        self.queue.push_back(Completion::Flush);
        Ok(())
    }
    fn poll(&mut self) -> Result<Option<Completion>, Io> {
        let done = self.queue.pop_front();
        match done {
            Some(Completion::Flush) if TRACE.with_borrow(|t| t.fail_flush) => {
                return Err(Io::Device);
            }
            Some(Completion::Flush) => record("flush"),
            Some(Completion::Write { .. }) => record("write"),
            _ => {}
        }
        Ok(done)
    }
}

fn event(s: &mut WriteSession<Disk>) -> Result<SessionEvent, Error> {
    for _ in 0..10000 {
        if let Some(ev) = s.poll()? {
            return Ok(ev);
        }
    }
    panic!("session timeout")
}

#[test]
fn mounted_hooks_follow_disk_completions_and_preserve_deferred_claims() {
    for fua in [false, true] {
        let bytes =
            std::fs::read(std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap()).unwrap();
        let mut disk = recover_for_mount(Disk::new(bytes), |_| Ok(())).unwrap();
        disk.fua = fua;
        let mut mount = ReadMount::start(disk).unwrap();
        let mut s = loop {
            if let Some(s) = mount.poll().unwrap() {
                break s.into_writable().ok().unwrap();
            }
        };
        s.install_journal_hooks(&HOOKS).unwrap();
        s.enable_compound_transactions();
        TRACE.with_borrow_mut(|t| {
            *t = Trace {
                tid: 1 << 40,
                ..Default::default()
            }
        });
        s.open_directory("/").unwrap();
        let SessionEvent::Opened(root, _) = event(&mut s).unwrap() else {
            panic!()
        };
        s.create(
            root,
            "ledger-test",
            CreateOptions {
                mode: 0o100644,
                uid: 0,
                gid: 0,
                generation: 1,
                seconds: 300,
                nanoseconds: 0,
            },
        )
        .unwrap();
        let SessionEvent::Created { inode, .. } = event(&mut s).unwrap() else {
            panic!()
        };
        s.open_inode(inode).unwrap();
        let SessionEvent::Opened(file, _) = event(&mut s).unwrap() else {
            panic!()
        };
        TRACE.with_borrow_mut(|t| {
            assert!(t.events.starts_with(&["inode", "begin"]));
            assert!(t.events.ends_with(&["write", "flush", "checkpoint"]));
            t.events.clear();
        });
        s.append(file, &[7; 8192], 301, 0).unwrap();
        event(&mut s).unwrap();
        let accepted = TRACE.with_borrow_mut(|t| {
            assert_eq!(t.events, ["blocks"]);
            t.reject_tree = true;
            t.claims.clone()
        });
        s.append(file, &[9; 4096], 302, 0).unwrap();
        assert!(matches!(event(&mut s), Err(Error::Unsupported)));
        TRACE.with_borrow_mut(|t| {
            assert_eq!(t.claims, accepted);
            assert!(t.events.ends_with(&["rollback", "blocks"]));
            t.reject_tree = false;
        });
        s.truncate(file, 1000, 303, 0).unwrap();
        event(&mut s).unwrap();
        assert!(s.needs_tx_flush_for(&owner::Request::Create {
            directory: root,
            name: "another".into(),
            options: CreateOptions {
                mode: 0o100644,
                uid: 0,
                gid: 0,
                generation: 2,
                seconds: 303,
                nanoseconds: 0
            },
        }));
        s.fsync(file).unwrap();
        event(&mut s).unwrap();
        TRACE.with_borrow_mut(|t| {
            assert!(t.events.windows(2).any(|p| p == ["trim", "begin"]));
            let expected = if fua {
                ["flush", "body", "fua", "write", "commit"]
            } else {
                ["flush", "body", "write", "flush", "commit"]
            };
            assert!(t.events.windows(5).any(|p| p == expected));
            assert!(t.events.ends_with(&["write", "flush", "checkpoint"]));
            t.events.clear();
            t.fail_flush = true;
        });
        s.append(file, &[2; 4096], 304, 0).unwrap();
        event(&mut s).unwrap();
        s.fsync(file).unwrap();
        assert!(matches!(event(&mut s), Err(Error::Io(Io::Device))));
        TRACE.with_borrow_mut(|t| {
            assert_eq!(t.events.last(), Some(&"abort"));
            assert!(
                !t.events
                    .iter()
                    .any(|e| matches!(*e, "body" | "commit" | "checkpoint" | "rollback"))
            );
            t.fail_flush = false;
        });
    }
}

#[test]
fn reservations_keep_disk_group_identity_and_reject_cross_group_claims() {
    use crate::ledger::Claim;
    let hooks = Some(&HOOKS);
    Claim::Blocks(17, 0, 32768).admit(hooks, None).unwrap();
    Claim::Inode(128, 32767).admit(hooks, None).unwrap();
    for invalid in [
        Claim::Blocks(17, 32767, 2),
        Claim::Blocks(1, 0, 0),
        Claim::Inode(1, 32768),
    ] {
        assert_eq!(invalid.admit(hooks, None), Err(Error::Corrupt));
    }
    TRACE.with_borrow(|t| assert_eq!(t.claims, [(17, 0, 32768), (128, 32767, 0)]));
}

#[test]
fn extent_check_decodes_long_and_unwritten_runs_without_submitting_a_prefix() {
    let mut leaf = [0; 4096];
    leaf[2..4].copy_from_slice(&16u16.to_le_bytes());
    leaf[16..18].copy_from_slice(&32768u16.to_le_bytes());
    leaf[18..20].copy_from_slice(&3u16.to_le_bytes());
    leaf[20..24].copy_from_slice(&7u32.to_le_bytes());
    leaf[24..28].copy_from_slice(&32768u32.to_le_bytes());
    leaf[28..30].copy_from_slice(&65535u16.to_le_bytes());
    let hooks = JournalExtentHooks {
        validate_extents: |runs, _| {
            assert_eq!(runs.len(), 16);
            assert_eq!(runs[0], (0, (3 << 32) + 7, 32768, false));
            assert_eq!(runs[1], (32768, 0, 32767, true));
            record("bounded");
            Ok(())
        },
        ..HOOKS
    };
    let mut runs = ledger::Runs::default();
    runs.add_leaf(&leaf).unwrap();
    runs.validate(&hooks, None).unwrap();
    leaf[2..4].copy_from_slice(&1u16.to_le_bytes());
    runs.add_leaf(&leaf).unwrap();
    runs.validate(&hooks, None).unwrap();
    TRACE.with_borrow(|t| assert_eq!(t.events, ["bounded"]));
}

#[test]
fn deferred_claims_flush_before_exceeding_group_or_slot_budget() {
    use crate::ledger::{Claim, Claims};
    let mut claims = Claims::default();
    assert!(!claims.needs_flush(4, 4));
    for g in 0..12u32 {
        claims.reserve(&HOOKS, Claim::Inode(g * 3, 1)).unwrap();
    }
    claims.defer();
    assert_eq!(claims.distinct_groups(), 12);
    assert!(!claims.needs_flush(4, 4));
    assert!(claims.needs_flush(4, 5));
    claims.reserve(&HOOKS, Claim::Inode(99, 2)).unwrap();
    claims.defer();
    assert_eq!(claims.distinct_groups(), 13);
    assert!(claims.needs_flush(4, 4));
    assert!(!claims.needs_flush(4, 3));
}
