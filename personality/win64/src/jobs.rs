//! Lifetime, membership and admission of unnamed process jobs.
//! Each job has one controlling handle. Membership outlives that handle.
use crate::{derpl_ffi::process_sync::*, process::EngineProcess};
use alloc::{collections::BTreeMap, vec::Vec};

const INVALID_HANDLE: u32 = 6;
#[cfg(test)]
const PROCESS_MEMORY: u32 = 0x100;
#[cfg(test)]
const ACTIVE_LIMIT: u32 = 8;
const KILL_ON_CLOSE: u32 = 0x2000;
pub const FIRST: u64 = 0x3500_0004;
pub const END: u64 = 0x3600_0000;

struct Job {
    owner: Option<u32>,
    queue: Option<(u64, u64)>,
}
pub struct Notice {
    pub port: u64,
    pub key: u64,
    pub code: u32,
    pub pid: u32,
}
pub struct Jobs {
    controller: EngineProcess,
    processes: BTreeMap<u32, EngineProcess>,
    jobs: BTreeMap<u64, Job>,
}
fn value(r: WpsResult) -> Result<u64, u32> {
    if r.error == 0 { Ok(r.value) } else { Err(r.error) }
}
impl Jobs {
    pub const fn new() -> Self {
        Self { controller: EngineProcess::new(), processes: BTreeMap::new(), jobs: BTreeMap::new() }
    }
    fn find(&self, owner: u32, h: u64) -> Result<u32, u32> {
        self.jobs
            .get(&h)
            .filter(|j| j.owner == Some(owner))
            .map(|_| self.controller.pid())
            .ok_or(INVALID_HANDLE)
    }
    pub fn create(&mut self, owner: u32) -> Result<u64, u32> {
        let h = value(wps_job_create(self.controller.start()?))?;
        self.jobs.insert(h, Job { owner: Some(owner), queue: None });
        Ok(h)
    }
    fn query(&self, h: u64) -> Result<(u32, u32, u64), u32> {
        let mut out = [0; 6];
        let r = wps_job_query(self.controller.pid(), h, &mut out);
        value(r)?;
        Ok((r.flags, r.extra as u32, out[0]))
    }
    pub fn limits(&self, owner: u32, h: u64) -> Result<(u32, u32, u64), u32> {
        self.find(owner, h)?;
        self.query(h)
    }
    pub fn set_limits(&mut self, owner: u32, h: u64, flags: u32, limit: u32, memory: u64) -> Result<(), u32> {
        value(wps_job_limits(self.find(owner, h)?, h, flags, limit, memory, 0)).map(|_| ())
    }
    pub fn associate(&mut self, owner: u32, h: u64, completion: u64, key: u64) -> Result<Vec<Notice>, u32> {
        let pid = self.find(owner, h)?;
        let q = value(wps_cq_create(pid, u64::MAX, 0, 0, 0))?;
        if let Err(e) = value(wps_job_associate(pid, h, q, key)) {
            wps_close(pid, q);
            return Err(e);
        }
        self.jobs.get_mut(&h).unwrap().queue = Some((q, completion));
        Ok(self.notices())
    }
    fn guest(&self, pid: u32) -> u32 {
        self.processes.iter().find(|(_, p)| p.pid() == pid).map_or(0, |(&guest, _)| guest)
    }
    fn notices(&self) -> Vec<Notice> {
        let mut notices = Vec::new();
        for (q, completion) in self.jobs.values().filter_map(|j| j.queue) {
            loop {
                let r = wps_cq_get(self.controller.pid(), q, 0, 0, 0);
                if r.error != 0 {
                    break;
                }
                notices.push(Notice {
                    port: completion,
                    key: r.value,
                    code: r.flags,
                    pid: self.guest(r.extra as u32),
                });
            }
        }
        notices
    }
    pub fn contains(&self, owner: u32, h: u64, pid: u32) -> Result<bool, u32> {
        if h != 0 {
            self.find(owner, h)?;
        }
        let Some(p) = self.processes.get(&pid) else { return Ok(false) };
        value(wps_job_contains(self.controller.pid(), h, p.pid())).map(|v| v != 0)
    }
    pub fn memory_limit(&self, pid: u32) -> Option<u64> {
        let target = self.processes.get(&pid)?.pid();
        self.jobs
            .keys()
            .filter(|&&h| wps_job_contains(self.controller.pid(), h, target).value != 0)
            .filter_map(|&h| self.query(h).ok().map(|q| q.2))
            .filter(|&v| v != 0)
            .min()
    }
    pub fn members(&self, owner: u32, h: u64) -> Result<Vec<u32>, u32> {
        let mut out = alloc::vec![0;self.processes.len()];
        let n = value(wps_job_members(self.find(owner, h)?, h, &mut out))?;
        out.truncate(n as usize);
        for id in &mut out {
            *id = self.guest(*id);
        }
        out.sort_unstable();
        Ok(out)
    }
    pub fn join(
        &mut self,
        owner: u32,
        pid: u32,
        inherit: bool,
        explicit: &[u64],
    ) -> Result<Vec<Notice>, u32> {
        for &h in explicit {
            self.find(owner, h)?;
        }
        let controller = self.controller.start()?;
        let source = self.processes.get(&owner).map_or(controller, EngineProcess::pid);
        let target = self.processes.entry(pid).or_default().start()?;
        let result = if source == controller || explicit.is_empty() {
            value(wps_job_join(source, target, inherit, explicit))
        } else {
            let mut aliases = BTreeMap::new();
            let result = (|| {
                let mut handles = Vec::new();
                for &h in explicit {
                    let alias = match aliases.get(&h) {
                        Some(&v) => v,
                        None => {
                            let v = value(wps_duplicate(controller, h, source, 0, 0, false, 2))?;
                            aliases.insert(h, v);
                            v
                        }
                    };
                    handles.push(alias);
                }
                value(wps_job_join(source, target, inherit, &handles))
            })();
            for alias in aliases.into_values() {
                wps_close(source, alias);
            }
            result
        };
        if wps_job_contains(controller, 0, target).value == 0 {
            self.processes.remove(&pid);
        }
        result?;
        Ok(self.notices())
    }
    pub fn leave(&mut self, pid: u32) -> Vec<Notice> {
        let Some(p) = self.processes.get(&pid) else { return Vec::new() };
        wps_process_exit(p.pid(), 0);
        let events = self.notices();
        self.processes.remove(&pid);
        self.collect();
        events
    }
    fn collect(&mut self) {
        let pid = self.controller.pid();
        self.jobs.retain(|&h, j| {
            if j.owner.is_some() || wps_job_query(pid, h, &mut []).value != 0 {
                return true;
            }
            wps_close(pid, h);
            if let Some((q, _)) = j.queue {
                wps_close(pid, q);
            }
            false
        });
    }
    pub fn owned(&self, owner: u32) -> Vec<u64> {
        self.jobs.iter().filter_map(|(&h, j)| (j.owner == Some(owner)).then_some(h)).collect()
    }
    pub fn close(&mut self, owner: u32, h: u64) -> Result<Vec<u32>, u32> {
        let kill =
            if self.limits(owner, h)?.0 & KILL_ON_CLOSE != 0 { self.members(owner, h)? } else { Vec::new() };
        // The caller retires the selected processes after their last thread exits.
        self.jobs.get_mut(&h).unwrap().owner = None;
        self.collect();
        Ok(kill)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dropping_jobs_reaps_members_and_controller() {
        let mut jobs = Jobs::new();
        let h = jobs.create(1).unwrap();
        jobs.set_limits(1, h, KILL_ON_CLOSE, 0, 0).unwrap();
        jobs.join(1, 2, true, &[h]).unwrap();
        let member = jobs.processes[&2].pid();
        let owner = jobs.controller.pid();
        drop(jobs);
        assert_eq!(wps_process_state(member).error, 6);
        assert_eq!(wps_process_state(owner).error, 6);
    }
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
