//! Lifetime, membership and admission of unnamed process jobs.
//! Each job has one controlling handle. Membership outlives that handle.
use alloc::{
    collections::{BTreeMap, BTreeSet},
    vec::Vec,
};

const INVALID_HANDLE: u32 = 6;
const PROCESS_MEMORY: u32 = 0x100;
const ACTIVE_LIMIT: u32 = 8;
const DIE_ON_EXCEPTION: u32 = 0x400;
const KILL_ON_CLOSE: u32 = 0x2000;
pub const FIRST: u64 = 0x3500_0004;
pub const END: u64 = 0x3600_0000;

#[derive(Default)]
struct Job {
    owner: Option<u32>,
    members: BTreeSet<u32>,
    flags: u32,
    limit: u32,
    memory: u64,
    port: Option<(u64, u64)>,
}

pub struct Notice {
    pub port: u64,
    pub key: u64,
    pub code: u32,
    pub pid: u32,
}

impl Job {
    fn notify(&self, events: &mut Vec<Notice>, code: u32, pid: u32) {
        if let Some((port, key)) = self.port {
            events.push(Notice {
                port,
                key,
                code,
                pid,
            });
        }
    }
}
pub struct Jobs {
    next: u64,
    jobs: BTreeMap<u64, Job>,
}
impl Jobs {
    pub const fn new() -> Self {
        Self {
            next: FIRST,
            jobs: BTreeMap::new(),
        }
    }
    fn find(&self, owner: u32, h: u64) -> Result<&Job, u32> {
        self.jobs
            .get(&h)
            .filter(|j| j.owner == Some(owner))
            .ok_or(INVALID_HANDLE)
    }
    pub fn create(&mut self, owner: u32) -> Result<u64, u32> {
        if self.next >= END {
            return Err(8);
        }
        let h = self.next;
        self.next += 4;
        self.jobs.insert(
            h,
            Job {
                owner: Some(owner),
                ..Default::default()
            },
        );
        Ok(h)
    }
    pub fn limits(&self, owner: u32, h: u64) -> Result<(u32, u32, u64), u32> {
        let job = self.find(owner, h)?;
        Ok((job.flags, job.limit, job.memory))
    }
    pub fn set_limits(
        &mut self,
        owner: u32,
        h: u64,
        flags: u32,
        limit: u32,
        memory: u64,
    ) -> Result<(), u32> {
        self.find(owner, h)?;
        if flags & !(ACTIVE_LIMIT | DIE_ON_EXCEPTION | KILL_ON_CLOSE | PROCESS_MEMORY) != 0 {
            return Err(50);
        }
        let job = self.jobs.get_mut(&h).unwrap();
        if flags & ACTIVE_LIMIT != 0 && (limit == 0 || limit < job.members.len() as u32) {
            return Err(87);
        }
        let memory = if flags & PROCESS_MEMORY != 0 {
            if memory == 0 {
                return Err(87);
            }
            memory
        } else {
            0
        };
        if !job.members.is_empty() && job.memory != memory {
            return Err(50);
        }
        job.memory = memory;
        job.flags = flags;
        job.limit = if flags & ACTIVE_LIMIT != 0 { limit } else { 0 };
        Ok(())
    }
    pub fn associate(
        &mut self,
        owner: u32,
        h: u64,
        port: u64,
        key: u64,
    ) -> Result<Vec<Notice>, u32> {
        self.find(owner, h)?;
        let job = self.jobs.get_mut(&h).unwrap();
        if job.port.is_some() {
            return Err(87);
        }
        job.port = Some((port, key));
        let mut events = Vec::new();
        for &pid in &job.members {
            job.notify(&mut events, 6, pid);
        }
        Ok(events)
    }

    pub fn contains(&self, owner: u32, h: u64, pid: u32) -> Result<bool, u32> {
        if h == 0 {
            return Ok(self.jobs.values().any(|j| j.members.contains(&pid)));
        }
        Ok(self.find(owner, h)?.members.contains(&pid))
    }
    pub fn memory_limit(&self, pid: u32) -> Option<u64> {
        self.jobs
            .values()
            .filter(|j| j.memory != 0 && j.members.contains(&pid))
            .map(|j| j.memory)
            .min()
    }
    pub fn members(&self, owner: u32, h: u64) -> Result<Vec<u32>, u32> {
        Ok(self.find(owner, h)?.members.iter().copied().collect())
    }

    /// Check every assignment before modifying any job. Explicit lists can
    /// only name the caller's handles. Parent membership propagates even
    /// after a non-killing job handle has been closed.
    pub fn join(
        &mut self,
        owner: u32,
        pid: u32,
        inherit: bool,
        explicit: &[u64],
    ) -> Result<Vec<Notice>, u32> {
        let mut targets = BTreeSet::new();
        for &h in explicit {
            let job = self.find(owner, h)?;
            // Attaching a memory quota after launch would omit prior commitments.
            if !inherit && job.memory != 0 {
                return Err(50);
            }
            if job.members.contains(&pid) || !targets.insert(h) {
                return Err(5);
            }
        }
        if inherit {
            targets.extend(
                self.jobs
                    .iter()
                    .filter(|(_, job)| job.members.contains(&owner))
                    .map(|(&h, _)| h),
            );
        }
        for h in &targets {
            let job = &self.jobs[h];
            if job.limit != 0 && job.members.len() >= job.limit as usize {
                return Err(5);
            }
        }
        let mut events = Vec::new();
        for h in targets {
            let job = self.jobs.get_mut(&h).unwrap();
            if job.members.insert(pid) {
                job.notify(&mut events, 6, pid);
            }
        }
        Ok(events)
    }
    pub fn leave(&mut self, pid: u32) -> Vec<Notice> {
        let mut events = Vec::new();
        self.jobs.retain(|_, job| {
            if job.members.remove(&pid) {
                job.notify(&mut events, 7, pid);
                if job.members.is_empty() {
                    job.notify(&mut events, 4, 0);
                }
            }
            job.owner.is_some() || !job.members.is_empty()
        });
        events
    }
    pub fn owned(&self, owner: u32) -> Vec<u64> {
        self.jobs
            .iter()
            .filter(|(_, j)| j.owner == Some(owner))
            .map(|(&h, _)| h)
            .collect()
    }
    pub fn close(&mut self, owner: u32, h: u64) -> Result<Vec<u32>, u32> {
        self.find(owner, h)?;
        let job = self.jobs.get_mut(&h).unwrap();
        job.owner = None;
        if job.members.is_empty() {
            self.jobs.remove(&h);
            return Ok(Vec::new());
        }
        if job.flags & KILL_ON_CLOSE != 0 {
            Ok(job.members.iter().copied().collect())
        } else {
            Ok(Vec::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_limits_are_inherited_and_cannot_be_applied_retroactively() {
        let mut jobs = Jobs::new();
        let h = jobs.create(12).unwrap();
        jobs.set_limits(12, h, PROCESS_MEMORY, 0, 4096).unwrap();
        assert_eq!(jobs.join(12, 13, false, &[h]).err(), Some(50));
        jobs.join(12, 13, true, &[h]).unwrap();
        jobs.join(13, 14, true, &[]).unwrap();
        assert_eq!(jobs.memory_limit(14), Some(4096));
        assert_eq!(jobs.set_limits(12, h, PROCESS_MEMORY, 0, 8192), Err(50));
        assert_eq!(jobs.limits(12, h).unwrap().2, 4096);
    }
    #[test]
    fn limits_are_atomic_and_applied_to_descendants() {
        let mut jobs = Jobs::new();
        let a = jobs.create(12).unwrap();
        let b = jobs.create(12).unwrap();
        jobs.set_limits(12, b, ACTIVE_LIMIT, 1, 0).unwrap();
        assert_eq!(jobs.set_limits(12, b, 0x200, 0, 0), Err(50));
        jobs.join(12, 13, true, &[b]).unwrap();
        assert_eq!(jobs.join(12, 14, true, &[a, b]).err(), Some(5));
        assert_eq!(jobs.contains(12, a, 14), Ok(false));
        assert_eq!(jobs.join(13, 15, true, &[]).err(), Some(5));
        assert_eq!(jobs.close(13, b), Err(INVALID_HANDLE));
        assert!(jobs.close(12, b).unwrap().is_empty());
        assert_eq!(jobs.join(13, 15, true, &[]).err(), Some(5));
        jobs.leave(13);
        assert_eq!(jobs.contains(12, 0, 13), Ok(false));
    }
    #[test]
    fn close_returns_only_members_and_exit_posts_zero_after_last_thread() {
        let mut jobs = Jobs::new();
        let h = jobs.create(1).unwrap();
        jobs.set_limits(1, h, KILL_ON_CLOSE, 0, 0).unwrap();
        jobs.associate(1, h, 123, 7).unwrap();
        let n = jobs.join(1, 2, true, &[h]).unwrap();
        assert_eq!((n[0].code, n[0].port, n[0].key, n[0].pid), (6, 123, 7, 2));
        jobs.join(2, 3, true, &[]).unwrap();
        assert_eq!(jobs.close(1, h).unwrap(), [2, 3]);
        assert_eq!(jobs.leave(2).len(), 1);
        assert!(jobs.leave(2).is_empty());
        let n = jobs.leave(3);
        assert_eq!((n[0].code, n[1].code), (7, 4));
        assert!(jobs.jobs.is_empty());
    }
}
