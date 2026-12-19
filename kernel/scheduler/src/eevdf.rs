#![forbid(unsafe_code)]
//! Queue payload ownership and dispatch tickets.
use crate::{
    entity::{SchedClass, SchedEntity},
    sc_ffi as sc,
    wait::{Notify, WaitDomain},
};
use alloc::{sync::Arc, vec::Vec};
/// Kernel-provided policy operations. Calls are serialized by the payload
/// queue lock, including peers stealing work or publishing a wakeup.
pub trait RunQueueOps: Sync {
    fn enqueue(&self, cpu: usize, tid: u64, placed: &SchedEntity) -> bool;
    fn pick(&self, cpu: usize, critical_budget: bool) -> u64;
    fn finish(&self, cpu: usize, elapsed_ns: u64, sleep: bool) -> Charge;
}

pub struct Charge {
    pub tid: u64,
    pub runtime: u64,
    pub deadline: u64,
    pub credit: i64,
}

struct Local;
impl Notify for Local {
    fn notify(&self, _: usize) {}
}

pub(crate) struct Entry<T> {
    item: T,
    tid: u64,
    entity: SchedEntity,
    temporary: bool,
}

struct Dispatch {
    tid: u64,
    ticket: u64,
    entity: SchedEntity,
    temporary: bool,
    elapsed: u64,
    bound: bool,
}

pub struct RunQueue<T> {
    pub(crate) domain: Arc<WaitDomain>,
    cpu: usize,
    entries: Vec<Entry<T>>,
    pub(crate) mobile: Option<Arc<spin::Mutex<Vec<Entry<T>>>>>,
    current: Option<Dispatch>,
    key: Option<fn(&T) -> u64>,
    ops: Option<&'static dyn RunQueueOps>,
    pub(crate) now: u64,
    pub(crate) notify: u64,
}

impl<T> Drop for RunQueue<T> {
    fn drop(&mut self) {
        self.clear();
    }
}

impl<T> RunQueue<T> {
    pub(crate) fn clear(&mut self) {
        if let Some(d) = self.current.take() {
            self.domain.release(d.tid);
        }
        for e in self.entries.drain(..) {
            self.domain.release(e.tid);
        }
    }

    // Installation changes the Rust owner only. Tasks keep their original
    // order, placement and accounting in the same CPU queue.
    pub(crate) fn move_entries<U>(&mut self, dst: &mut RunQueue<U>, map: impl Fn(T) -> U) {
        assert!(Arc::ptr_eq(&self.domain, &dst.domain));
        assert_eq!(self.cpu, dst.cpu);
        for Entry {
            item,
            tid,
            entity,
            temporary,
        } in self.entries.drain(..)
        {
            dst.entries.push(Entry {
                item: map(item),
                tid,
                entity,
                temporary,
            });
        }
    }
    pub fn with_capacity(cap: usize) -> Self {
        let domain = WaitDomain::new(sc::LIMIT, 64, Arc::new(Local)).unwrap();
        domain
            .migration
            .store(true, core::sync::atomic::Ordering::Release);
        Self::in_domain(cap, domain, 0, None)
    }

    pub(crate) fn in_domain(
        cap: usize,
        domain: Arc<WaitDomain>,
        cpu: usize,
        key: Option<fn(&T) -> u64>,
    ) -> Self {
        Self {
            domain,
            cpu,
            mobile: None,
            entries: Vec::with_capacity(cap),
            current: None,
            key,
            ops: None,
            now: 0,
            notify: 0,
        }
    }

    #[cfg(test)]
    pub(crate) fn bind(&mut self, cpu: usize, ops: &'static dyn RunQueueOps, id: fn(&T) -> u64) {
        self.cpu = cpu;
        self.ops = Some(ops);
        self.key = Some(id);
    }

    pub fn len(&self) -> usize {
        self.queue(0, 0).len
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn curr(&self) -> Option<&SchedEntity> {
        self.current.as_ref().map(|d| &d.entity)
    }
    pub fn curr_mut(&mut self) -> Option<&mut SchedEntity> {
        self.current.as_mut().map(|d| &mut d.entity)
    }
    pub fn nr_queued_migratable(&self) -> usize {
        sc::sc_snapshot(self.domain.active(), self.cpu).queued_mig as usize
    }
    pub fn util_sum(&self, now_ns: u64) -> u16 {
        if self.mobile.is_some() || now_ns == self.now {
            return sc::sc_snapshot(self.domain.active(), self.cpu).util_sum;
        }
        self.entries
            .iter()
            .map(|e| &e.entity)
            .chain(self.curr())
            .fold(0u16, |sum, e| sum.saturating_add(e.effective_util(now_ns)))
    }
    fn queue(&self, now: u64, solo: u64) -> sc::ScQueue {
        sc::sc_queue(self.domain.active(), self.cpu, now, solo)
    }
    pub fn min_vruntime(&self) -> u64 {
        self.queue(0, 0).minimum
    }
    pub fn avg_vruntime(&self) -> u64 {
        self.queue(0, 0).average
    }
    pub fn is_eligible(&self, vruntime: u64) -> bool {
        self.domain.active() == 0 || sc::sc_eligible(self.domain.active(), self.cpu, vruntime)
    }
    pub fn enqueue(&mut self, item: T, entity: SchedEntity, migrated_or_woken: bool) {
        self.enqueue_and_check_preempt(item, entity, migrated_or_woken, self.now);
    }
    pub fn enqueue_and_check_preempt(
        &mut self,
        item: T,
        entity: SchedEntity,
        migrated_or_woken: bool,
        now_ns: u64,
    ) -> bool {
        let tid = self
            .key
            .map_or_else(|| crate::identity().unwrap().get(), |key| key(&item));
        self.submit(item, tid, entity, migrated_or_woken, now_ns, self.cpu)
    }
    pub(crate) fn submit(
        &mut self,
        item: T,
        tid: u64,
        entity: SchedEntity,
        waking: bool,
        now: u64,
        caller: usize,
    ) -> bool {
        let id = self.domain.core_id();
        let task = sc::sc_task(id, tid, now);
        let temporary = task.state == 0;
        if temporary {
            self.domain
                .register_entity(tid, entity)
                .expect("task admission");
        } else if task.entity != entity.into() {
            assert_eq!(task.state, 1);
            self.domain.refresh(tid, entity);
        }
        let a = sc::sc_enqueue(id, tid, self.cpu, caller, now, waking);
        assert_eq!(a.status, 0, "enqueue {tid} cpu {}", self.cpu);
        self.now = now;
        self.notify |= a.notify;
        self.accept(item, tid, temporary, now);
        a.preempt
    }
    pub(crate) fn accept(&mut self, item: T, tid: u64, temporary: bool, now: u64) {
        let entity = sc::sc_task(self.domain.active(), tid, now).entity.into();
        let entry = Entry {
            item,
            tid,
            entity,
            temporary,
        };
        if let Some(pool) = &self.mobile
            && entry.entity.flags & crate::entity::flags::MIGRATABLE != 0
        {
            pool.lock().push(entry);
        } else {
            self.entries.push(entry);
        }
    }

    pub fn update_curr_priority(&mut self, class: SchedClass, nice: i8) {
        let Some(d) = self.current.as_mut() else {
            return;
        };
        let id = self.domain.active();
        let a = sc::sc_change(
            id,
            d.tid,
            sc::ScPriority {
                class_id: class as u8,
                nice,
            },
            self.now,
        );
        assert_eq!(a.status, 0);
        d.entity = sc::sc_task(id, d.tid, self.now).entity.into();
    }
    pub fn update_queued_priority(
        &mut self,
        mut pred: impl FnMut(&T) -> bool,
        class: SchedClass,
        nice: i8,
        now_ns: u64,
    ) -> Option<bool> {
        let e = self.entries.iter_mut().find(|e| pred(&e.item))?;
        let id = self.domain.active();
        let a = sc::sc_change(
            id,
            e.tid,
            sc::ScPriority {
                class_id: class as u8,
                nice,
            },
            now_ns,
        );
        assert_eq!(a.status, 0);
        e.entity = sc::sc_task(id, e.tid, now_ns).entity.into();
        Some(a.preempt)
    }

    pub(crate) fn affinity(&mut self, op: u32, mask: u64, now: u64) -> Option<SchedEntity> {
        let d = self.current.as_mut()?;
        let id = self.domain.active();
        let a = sc::sc_affinity(id, self.cpu, d.ticket, op, mask, now);
        if a.status != 0 {
            return None;
        }
        d.entity = sc::sc_task(id, d.tid, now).entity.into();
        Some(d.entity)
    }

    // Explicitly bound clients can request a particular dispatch. The callback
    // sees only ready payloads and never runs under the system gate.
    fn requested(&self) -> Option<u64> {
        let ops = self.ops?;
        if self.entries.is_empty() || self.len() > 256 {
            return None;
        }
        for e in &self.entries {
            assert!(ops.enqueue(self.cpu, e.tid, &e.entity));
        }
        let tid = ops.pick(self.cpu, true);
        assert!(self.entries.iter().any(|e| e.tid == tid));
        Some(tid)
    }
    fn pick_selected(&self, tid: u64, now: u64) -> sc::ScAction {
        let id = self.domain.active();
        for e in &self.entries {
            if e.tid != tid {
                assert_eq!(sc::sc_remove(id, e.tid, now).status, 0);
            }
        }
        let peers = self
            .mobile
            .as_ref()
            .map(|pool| {
                pool.lock()
                    .iter()
                    .filter_map(|e| {
                        let t = sc::sc_task(id, e.tid, now);
                        (t.cpu == self.cpu && t.state == sc::READY).then_some(e.tid)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for &peer in &peers {
            assert_eq!(sc::sc_remove(id, peer, now).status, 0);
        }
        let d = sc::sc_pick(id, self.cpu, now);
        assert_eq!(d.tid, tid);
        for peer in peers {
            assert_eq!(
                sc::sc_enqueue(id, peer, self.cpu, self.cpu, now, false).status,
                0
            );
        }
        for e in &self.entries {
            if e.tid != tid {
                assert_eq!(
                    sc::sc_enqueue(id, e.tid, self.cpu, self.cpu, now, false).status,
                    0
                );
            }
        }
        d
    }
    pub fn pick_next(&mut self, now_ns: u64) -> Option<(T, SchedEntity)> {
        if self.domain.active() == 0 {
            return None;
        }
        self.now = now_ns;
        let id = self.domain.active();
        let requested = self.requested();
        let a = match requested {
            Some(tid) => self.pick_selected(tid, now_ns),
            None => sc::sc_pick(id, self.cpu, now_ns),
        };
        assert_eq!(a.status, 0);
        if a.tid == 0 {
            return None;
        }
        let entry = if let Some(pos) = self.entries.iter().position(|e| e.tid == a.tid) {
            self.entries.remove(pos)
        } else {
            let mut pool = self.mobile.as_ref().expect("shared payloads").lock();
            let pos = pool
                .iter()
                .position(|e| e.tid == a.tid)
                .expect("dispatch payload");
            pool.swap_remove(pos)
        };
        self.domain.set_ticket(a.tid, a.ticket);
        let entity: SchedEntity = sc::sc_task(id, a.tid, now_ns).entity.into();
        self.current = Some(Dispatch {
            tid: a.tid,
            ticket: a.ticket,
            entity,
            temporary: entry.temporary,
            elapsed: 0,
            bound: requested.is_some(),
        });
        let mut picked = entity;
        picked.last_cpu = entry.entity.last_cpu;
        Some((entry.item, picked))
    }

    pub fn account_curr(
        &mut self,
        delta_ns: u64,
        now_ns: u64,
        cpu_cap: u16,
        freq_scale_q10: u16,
    ) -> bool {
        let Some(d) = self.current.as_mut() else {
            return false;
        };
        let id = self.domain.active();
        self.now = now_ns;
        let a = sc::sc_tick(
            id,
            self.cpu,
            d.ticket,
            sc::ScTime {
                now: now_ns,
                elapsed: delta_ns,
                cap: cpu_cap,
                freq: freq_scale_q10,
            },
        );
        assert_eq!(a.status, 0);
        d.elapsed = d.elapsed.saturating_add(delta_ns);
        d.entity = sc::sc_task(id, d.tid, now_ns).entity.into();
        a.preempt
    }
    pub fn finish_curr(&mut self, voluntary_sleep: bool) -> Option<SchedEntity> {
        self.finish_dispatch(0, self.now, 1024, 1024, voluntary_sleep)
    }
    pub(crate) fn finish_dispatch(
        &mut self,
        delta: u64,
        now: u64,
        cap: u16,
        freq: u16,
        voluntary_sleep: bool,
    ) -> Option<SchedEntity> {
        let mode = if voluntary_sleep {
            sc::SLEEP
        } else {
            sc::DETACH
        };
        self.finish(
            sc::ScTime {
                now,
                elapsed: delta,
                cap,
                freq,
            },
            mode,
            0,
        )
        .map(|(_, e)| e)
    }

    pub(crate) fn finish(
        &mut self,
        time: sc::ScTime,
        mode: u32,
        code: u64,
    ) -> Option<(sc::ScAction, SchedEntity)> {
        let d = self.current.take()?;
        let id = self.domain.active();
        let a = sc::sc_finish(id, self.cpu, d.ticket, time, mode, code);
        assert_eq!(a.status, 0, "finish {}", d.tid);
        let mut entity: SchedEntity = sc::sc_task(id, d.tid, time.now).entity.into();
        if let Some(ops) = self.ops
            && d.bound
        {
            let charge = ops.finish(
                self.cpu,
                d.elapsed.saturating_add(time.elapsed),
                mode == sc::SLEEP,
            );
            assert_eq!(charge.tid, d.tid);
            while ops.pick(self.cpu, true) != 0 {
                ops.finish(self.cpu, 0, false);
            }
            entity.vruntime = charge.runtime;
            entity.deadline = charge.deadline;
            entity.vlag = charge.credit;
        }
        if d.temporary && mode <= sc::SLEEP {
            self.domain.release(d.tid);
        }
        Some((a, entity))
    }

    pub fn yield_entity(&mut self, entity: &mut SchedEntity, now_ns: u64) {
        if self.is_empty() {
            return;
        }
        // A standalone client may split finish and yield. Recreate the
        // detached dispatch without charging an additional interval.
        // Shared schedulers always yield on their original dispatch ticket.
        let tid = crate::identity().unwrap().get();
        let id = self.domain.core_id();
        self.domain.register_entity(tid, *entity).unwrap();
        assert_eq!(
            sc::sc_enqueue(id, tid, self.cpu, self.cpu, now_ns, false).status,
            0
        );
        let d = self.pick_selected(tid, now_ns);
        let time = sc::ScTime {
            now: now_ns,
            cap: 1024,
            freq: 1024,
            ..Default::default()
        };
        let action = sc::sc_finish(id, self.cpu, d.ticket, time, sc::YIELD, 0);
        assert_eq!(action.status, 0);
        *entity = sc::sc_task(id, tid, now_ns).entity.into();
        self.domain.release(tid);
    }

    pub fn should_preempt_curr(&self, woken: &SchedEntity, now_ns: u64) -> bool {
        let Some(curr) = self.curr() else {
            return false;
        };
        if woken.sched_class() != curr.sched_class() {
            return woken.sched_class() < curr.sched_class();
        }
        woken.sched_class() == SchedClass::Fair
            && ((woken.is_boosted(now_ns) && !curr.is_boosted(now_ns))
                || (woken.deadline < curr.deadline && self.is_eligible(woken.vruntime)))
    }
    pub fn any_queued_should_preempt(&self, now_ns: u64) -> bool {
        self.queue(now_ns, 0).preempt
    }
    pub fn remaining_slice_ns(&self, now_ns: u64, solo_slice_ns: u64) -> u64 {
        if self.current.is_none() {
            return solo_slice_ns;
        }
        self.queue(now_ns, solo_slice_ns).remaining
    }
    pub fn steal_migratable(
        &mut self,
        thief_cpu: usize,
        prefer_misfit: bool,
        now_ns: u64,
    ) -> Option<(T, SchedEntity)> {
        if thief_cpu >= 64 || self.is_empty() {
            return None;
        }
        let id = self.domain.active();
        let a = sc::sc_steal(id, thief_cpu, self.cpu, prefer_misfit, now_ns);
        if a.tid == 0 {
            return None;
        }
        let pos = self.entries.iter().position(|e| e.tid == a.tid)?;
        Some(self.remove_ready(pos))
    }
    fn remove_ready(&mut self, pos: usize) -> (T, SchedEntity) {
        let entry = self.entries.swap_remove(pos);
        let id = self.domain.active();
        assert_eq!(sc::sc_remove(id, entry.tid, self.now).status, 0);
        let entity = sc::sc_task(id, entry.tid, self.now).entity.into();
        if entry.temporary {
            self.domain.release(entry.tid);
        }
        (entry.item, entity)
    }
    pub fn remove_where(&mut self, mut pred: impl FnMut(&T) -> bool) -> Option<(T, SchedEntity)> {
        let pos = self.entries.iter().position(|e| pred(&e.item))?;
        Some(self.remove_ready(pos))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::Affinity;

    #[test]
    fn install_keeps_ticket_order_and_releases_running_and_ready_tasks() {
        let mut local = RunQueue::with_capacity(2);
        let domain = local.domain.clone();
        let mut shared = RunQueue::in_domain(2, domain.clone(), 0, None);
        let entity = SchedEntity::new(Affinity::Pinned(0), 0, 0);
        for i in 1..=2 {
            domain.register_entity(i, entity).unwrap();
            local.submit(i, i, entity, true, 0, 0);
        }
        local.move_entries(&mut shared, |i| i);
        drop(local);
        let (first, _) = shared.pick_next(0).unwrap();
        assert_eq!(first, 1);
        let time = sc::ScTime {
            now: 100,
            elapsed: 100,
            cap: 1024,
            freq: 1024,
        };
        let (action, _) = shared.finish(time, sc::YIELD, 0).unwrap();
        shared.accept(first, action.tid, false, time.now);
        assert_eq!(shared.pick_next(101).unwrap().0, 2);
        drop(shared);
        for i in 1..=2 {
            assert_eq!(sc::sc_task(domain.active(), i, 101).state, 0);
        }
    }
}
