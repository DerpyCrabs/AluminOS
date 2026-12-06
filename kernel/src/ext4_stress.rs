#![forbid(unsafe_code)]
//! Bare-metal multi-threaded ext4 + block I/O scheduler stress & benchmark suite.
//! Invoked on demand via remote control (`app=ext4-stress`); leaves the root
//! filesystem completely clean on completion.

use crate::{
    ext4_channel::Channel,
    ext4_native::Mount,
    frame_owner::Frames,
    thread_runtime::{ClockIrq, PageStack, ProbeTls},
};
use alloc::{boxed::Box, format, string::String, sync::Arc, vec, vec::Vec};
use aluminos_native_services::{
    Access, DirectorySnapshot, OpenOptions, Permissions, Timestamp, WritePosition,
};
use aluminos_scheduler::{Exit, JoinHandle, Scheduler, Task, Thread};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};

type Home = Scheduler<'static, ClockIrq<'static>>;

static ROOT_CHANNEL: spin::Once<&'static Channel<'static>> = spin::Once::new();
// 0 = idle, 1 = queued, 2 = running
static STATE: AtomicU8 = AtomicU8::new(0);
static COORD_HANDLE: spin::Mutex<Option<JoinHandle>> = spin::Mutex::new(None);

const MAX_WORKERS: usize = 8;
type WorkerFn = Box<dyn FnOnce(usize, &'static Home) + Send + 'static>;
static WORKER_SLOTS: [spin::Mutex<Option<(usize, WorkerFn)>>; MAX_WORKERS] =
    [const { spin::Mutex::new(None) }; MAX_WORKERS];
static WORKER_HANDLES: [spin::Mutex<Option<JoinHandle>>; MAX_WORKERS] =
    [const { spin::Mutex::new(None) }; MAX_WORKERS];

pub(crate) fn install(channel: &'static Channel<'static>) {
    ROOT_CHANNEL.call_once(|| channel);
}

fn coord_home() -> usize {
    usize::from(crate::browser_smp::homes().cpu_count() > 1)
}

fn worker_cpu(slot: usize) -> usize {
    let cpus = crate::browser_smp::homes().cpu_count().max(1);
    if cpus <= 1 {
        return 0;
    }
    let coord = coord_home();
    let io_cpu = crate::thread_affinity::io_service_home(
        cpus,
        0,
        crate::arch::runtime::cpu_performance_rank,
    );
    let reserved = [0, coord, io_cpu];
    if let Some(p) = crate::thread_affinity::Placement::excluding_ranked(
        cpus,
        &reserved,
        coord,
        crate::arch::runtime::cpu_performance_rank,
    ) {
        p.worker(slot)
    } else {
        1 + ((slot + 1) % (cpus - 1))
    }
}

pub(crate) fn launch(_arguments: &[u8]) -> bool {
    if ROOT_CHANNEL.get().is_none() || !crate::browser_smp::admitted() {
        return false;
    }
    if STATE
        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return false;
    }
    crate::browser_smp::notify_home(coord_home());
    true
}

pub(crate) fn spawn_pending_on_home(scheduler: &'static Home, frames: &'static Frames) {
    let Some(cpu) = scheduler.target().cpu() else {
        return;
    };
    if cpu == coord_home() && STATE.load(Ordering::Acquire) == 1 {
        if STATE
            .compare_exchange(1, 2, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let handle = (|| {
                let stack = PageStack::allocate(frames, 16).ok()?;
                let tls = ProbeTls::allocate(frames, cpu).ok()?;
                scheduler
                    .spawn(
                        Box::new(stack),
                        Box::new(tls),
                        Task::new(move |_| {
                            run_suite(scheduler);
                            Exit(0)
                        }),
                    )
                    .ok()
            })();
            if handle.is_none() {
                log(format_args!("FAIL coordinator spawn"));
                STATE.store(0, Ordering::Release);
            } else {
                *COORD_HANDLE.lock() = handle;
            }
        }
    }
    for slot in 0..MAX_WORKERS {
        if worker_cpu(slot) != cpu {
            continue;
        }
        let job = WORKER_SLOTS[slot].lock().take();
        if let Some((wid, func)) = job {
            let handle = (|| {
                let stack = PageStack::allocate(frames, 16).ok()?;
                let tls = ProbeTls::allocate(frames, cpu).ok()?;
                scheduler
                    .spawn(
                        Box::new(stack),
                        Box::new(tls),
                        Task::new(move |_| {
                            func(wid, scheduler);
                            Exit(0)
                        }),
                    )
                    .ok()
            })();
            if handle.is_none() {
                log(format_args!("FAIL worker spawn slot={slot} cpu={cpu}"));
            } else {
                *WORKER_HANDLES[slot].lock() = handle;
            }
        }
    }
}

pub(crate) fn reap_finished_on_home(scheduler: &'static Home) {
    let Some(cpu) = scheduler.target().cpu() else {
        return;
    };
    if cpu == coord_home() {
        let finished = {
            let mut guard = COORD_HANDLE.lock();
            if let Some(handle) = guard.as_mut() {
                if scheduler.try_join(handle).ok().flatten().is_some() {
                    *guard = None;
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if finished {
            STATE.store(0, Ordering::Release);
        }
    }
    for slot in 0..MAX_WORKERS {
        if worker_cpu(slot) != cpu {
            continue;
        }
        let mut guard = WORKER_HANDLES[slot].lock();
        if let Some(handle) = guard.as_mut() {
            if scheduler.try_join(handle).ok().flatten().is_some() {
                *guard = None;
            }
        }
    }
}

fn log(message: core::fmt::Arguments<'_>) {
    crate::application_runtime::output(format!("AluminOS: ext4-stress {message}\n").as_bytes());
}

fn rw_perms() -> Permissions {
    Permissions {
        read: true,
        write: true,
        execute: true,
    }
}

fn file_perms() -> Permissions {
    Permissions {
        read: true,
        write: true,
        execute: false,
    }
}

fn now_ts(scheduler: &Home) -> Timestamp {
    let ns = scheduler.now_ns();
    Timestamp {
        seconds: 1_765_000_000 + (ns / 1_000_000_000) as i64,
        nanos: (ns % 1_000_000_000) as u32,
    }
}

fn make_mount(scheduler: &'static Home) -> Mount<'static, 'static> {
    let channel = *ROOT_CHANNEL.get().expect("ext4_stress root");
    Mount::new(channel, scheduler, 1, 1000, 1000, rw_perms())
}

fn open_rw_create() -> OpenOptions {
    OpenOptions {
        access: Access::ReadWrite,
        create: true,
        exclusive: false,
        truncate: true,
        directory: false,
        follow_links: true,
        permissions: file_perms().into(),
    }
}

fn open_ro() -> OpenOptions {
    OpenOptions {
        access: Access::Read,
        create: false,
        exclusive: false,
        truncate: false,
        directory: false,
        follow_links: true,
        permissions: file_perms().into(),
    }
}

fn open_dir() -> OpenOptions {
    OpenOptions {
        access: Access::Read,
        create: false,
        exclusive: false,
        truncate: false,
        directory: true,
        follow_links: true,
        permissions: rw_perms().into(),
    }
}

fn run_parallel<F>(scheduler: &'static Home, n_threads: usize, f: F) -> bool
where
    F: Fn(usize, &'static Home) -> bool + Send + Sync + 'static,
{
    let n = n_threads.clamp(1, MAX_WORKERS);
    if n == 1 {
        return f(0, scheduler);
    }
    let func = Arc::new(f);
    let ready = Arc::new(AtomicUsize::new(0));
    let go = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicUsize::new(0));
    let failed = Arc::new(AtomicBool::new(false));

    let helpers = n - 1;
    for slot in 0..helpers {
        let wid = slot + 1;
        let f_cl = Arc::clone(&func);
        let ready_cl = Arc::clone(&ready);
        let go_cl = Arc::clone(&go);
        let done_cl = Arc::clone(&done);
        let failed_cl = Arc::clone(&failed);
        *WORKER_SLOTS[slot].lock() = Some((
            wid,
            Box::new(move |id, sched| {
                ready_cl.fetch_add(1, Ordering::AcqRel);
                while !go_cl.load(Ordering::Acquire) {
                    sched.yield_now();
                }
                if !f_cl(id, sched) {
                    failed_cl.store(true, Ordering::Release);
                }
                done_cl.fetch_add(1, Ordering::AcqRel);
            }),
        ));
        crate::browser_smp::notify_home(worker_cpu(slot));
    }

    while ready.load(Ordering::Acquire) < helpers {
        scheduler.yield_now();
    }
    go.store(true, Ordering::Release);
    if !func(0, scheduler) {
        failed.store(true, Ordering::Release);
    }
    while done.load(Ordering::Acquire) < helpers {
        scheduler.yield_now();
    }
    // Wait until all helper JoinHandles are reaped before reusing slots.
    loop {
        let mut any = false;
        for slot in 0..helpers {
            if WORKER_HANDLES[slot].lock().is_some() {
                any = true;
                break;
            }
        }
        if !any {
            break;
        }
        scheduler.yield_now();
    }
    !failed.load(Ordering::Acquire)
}

fn fill_pattern(buf: &mut [u8], seed: u64) {
    let mut x = seed ^ 0x9E37_79B9_7F4A_7C15;
    for chunk in buf.chunks_exact_mut(8) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        chunk.copy_from_slice(&x.to_le_bytes());
    }
}

fn create_sized_file(mount: &Mount<'_, '_>, path: &str, total_bytes: usize, seed: u64, now: Timestamp) -> Result<crate::file_cache::InodeKey, String> {
    let f = mount.open(path, open_rw_create(), now).map_err(|e| format!("open create {e:?}"))?;
    let mut chunk = vec![0u8; 64 * 1024];
    fill_pattern(&mut chunk, seed);
    let mut off = 0u64;
    while (off as usize) < total_bytes {
        let want = (total_bytes - off as usize).min(chunk.len());
        let res = f.write(WritePosition::At(off), &chunk[..want], now).map_err(|e| format!("write {e:?}"))?;
        if res.bytes != want {
            return Err(String::from("short write"));
        }
        off += want as u64;
    }
    f.sync(true).map_err(|e| format!("sync {e:?}"))?;
    Ok(f.cache_key())
}

fn discard_cache(key: crate::file_cache::InodeKey) {
    crate::file_cache::discard(key);
}

static LAST_METRICS: spin::Mutex<crate::ext4_service::OwnerMetrics> =
    spin::Mutex::new(crate::ext4_service::OwnerMetrics {
        io_waits: 0,
        irq_wakes: 0,
        spin_ns: 0,
        spin_hits: 0,
        yields: 0,
        busy_ns: 0,
        blk_reads: 0,
        blk_writes: 0,
        blk_flushes: 0,
        dma_reads: 0,
        dma_writes: 0,
        tx_flushes: 0,
        cache_assembly_bytes: 0,
        peak_device_reads: 0,
    });

fn snapshot_case_metrics() {
    *LAST_METRICS.lock() = crate::ext4_service::diag_metrics();
}

fn report(name: &str, bytes: u64, ops: u64, elapsed_us: u64, ok: bool) {
    let us = elapsed_us.max(1);
    let mbps_x10 = (bytes.saturating_mul(10) / us).saturating_mul(1_000_000) / (1024 * 1024);
    let ops_s = ops.saturating_mul(1_000_000) / us;
    let cur = crate::ext4_service::diag_metrics();
    let prev = {
        let mut g = LAST_METRICS.lock();
        let p = *g;
        *g = cur;
        p
    };
    log(format_args!(
        "case={name} ok={ok} bytes={bytes} ops={ops} elapsed_us={elapsed_us} mbps={}.{} ops_s={ops_s} d_r={} d_w={} d_fl={} d_dma_r={} d_dma_w={} d_txf={} d_waits={} d_asm_kb={} pq={}",
        mbps_x10 / 10,
        mbps_x10 % 10,
        cur.blk_reads.saturating_sub(prev.blk_reads),
        cur.blk_writes.saturating_sub(prev.blk_writes),
        cur.blk_flushes.saturating_sub(prev.blk_flushes),
        cur.dma_reads.saturating_sub(prev.dma_reads),
        cur.dma_writes.saturating_sub(prev.dma_writes),
        cur.tx_flushes.saturating_sub(prev.tx_flushes),
        cur.io_waits.saturating_sub(prev.io_waits),
        cur.cache_assembly_bytes.saturating_sub(prev.cache_assembly_bytes) / 1024,
        cur.peak_device_reads,
    ));
}

fn run_suite(scheduler: &'static Home) {
    let mount = make_mount(scheduler);
    let base = "/home/browser/_ext4_stress";
    let ts = now_ts(scheduler);
    let mkdir_res = mount.create_directory(base, rw_perms().into(), ts);

    log(format_args!(
        "START cpus={} mkdir={:?}",
        crate::browser_smp::homes().cpu_count(),
        mkdir_res.err()
    ));

    let mut passed = 0u32;
    let mut failed = 0u32;

    // Prepare 128 MiB main file + 4 x 64 MiB parallel read files.
    let big_path = format!("{base}/big128.bin");
    let big_size: usize = 128 * 1024 * 1024;
    let big_key = match create_sized_file(&mount, &big_path, big_size, 0x1111, ts) {
        Ok(k) => k,
        Err(reason) => {
            log(format_args!("FAIL setup big128.bin reason={reason}"));
            log(format_args!("DONE passed=0 failed=12"));
            return;
        }
    };

    let mut p4_keys = Vec::new();
    let p4_size: usize = 64 * 1024 * 1024;
    for i in 0..4usize {
        let p = format!("{base}/part_{i}.bin");
        match create_sized_file(&mount, &p, p4_size, 0x2000 + i as u64, ts) {
            Ok(k) => p4_keys.push((p, k)),
            Err(_) => {
                log(format_args!("FAIL setup part_{i}.bin"));
                log(format_args!("DONE passed=0 failed=12"));
                return;
            }
        }
    }

    // 1. seq_read_1t_8k_cold (catches 2 MiB/s scheduler stall + tests sequential readahead!)
    snapshot_case_metrics();
    discard_cache(big_key);
    {
        let t0 = scheduler.now_ns();
        let mut ok = true;
        let mut ops = 0u64;
        if let Ok(f) = mount.open(&big_path, open_ro(), ts) {
            let mut buf = vec![0u8; 8192];
            let mut off = 0u64;
            while (off as usize) < big_size {
                match f.read_at(off, &mut buf) {
                    Ok(n) if n > 0 => {
                        off += n as u64;
                        ops += 1;
                    }
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if off as usize != big_size {
                ok = false;
            }
        } else {
            ok = false;
        }
        let us = (scheduler.now_ns() - t0) / 1000;
        report("seq_read_1t_8k_cold", big_size as u64, ops, us, ok);
        if ok { passed += 1; } else { failed += 1; }
    }

    // 2. seq_read_1t_8k_warm
    {
        let t0 = scheduler.now_ns();
        let mut ok = true;
        let mut ops = 0u64;
        if let Ok(f) = mount.open(&big_path, open_ro(), ts) {
            let mut buf = vec![0u8; 8192];
            let mut off = 0u64;
            while (off as usize) < big_size {
                match f.read_at(off, &mut buf) {
                    Ok(n) if n > 0 => {
                        off += n as u64;
                        ops += 1;
                    }
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if off as usize != big_size {
                ok = false;
            }
        } else {
            ok = false;
        }
        let us = (scheduler.now_ns() - t0) / 1000;
        report("seq_read_1t_8k_warm", big_size as u64, ops, us, ok);
        if ok { passed += 1; } else { failed += 1; }
    }

    // 3. seq_read_8t_8k_warm (8 threads x 128 MiB = 1 GiB)
    {
        let path_cl = big_path.clone();
        let ops_tot = Arc::new(AtomicU64::new(0));
        let ops_w = Arc::clone(&ops_tot);
        let t0 = scheduler.now_ns();
        let ok = run_parallel(scheduler, 8, move |_, sched| {
            let m = make_mount(sched);
            let Ok(f) = m.open(&path_cl, open_ro(), now_ts(sched)) else {
                return false;
            };
            let mut buf = vec![0u8; 8192];
            let mut off = 0u64;
            let mut ops = 0u64;
            while (off as usize) < big_size {
                match f.read_at(off, &mut buf) {
                    Ok(n) if n > 0 => {
                        off += n as u64;
                        ops += 1;
                    }
                    _ => return false,
                }
            }
            ops_w.fetch_add(ops, Ordering::Relaxed);
            off as usize == big_size
        });
        let us = (scheduler.now_ns() - t0) / 1000;
        report(
            "seq_read_8t_8k_warm",
            (big_size as u64) * 8,
            ops_tot.load(Ordering::Relaxed),
            us,
            ok,
        );
        if ok { passed += 1; } else { failed += 1; }
    }

    // 4. seq_read_1t_1m_cold
    discard_cache(big_key);
    {
        let t0 = scheduler.now_ns();
        let mut ok = true;
        let mut ops = 0u64;
        if let Ok(f) = mount.open(&big_path, open_ro(), ts) {
            let mut buf = vec![0u8; 1024 * 1024];
            let mut off = 0u64;
            while (off as usize) < big_size {
                match f.read_at(off, &mut buf) {
                    Ok(n) if n > 0 => {
                        off += n as u64;
                        ops += 1;
                    }
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if off as usize != big_size {
                ok = false;
            }
        } else {
            ok = false;
        }
        let us = (scheduler.now_ns() - t0) / 1000;
        report("seq_read_1t_1m_cold", big_size as u64, ops, us, ok);
        if ok { passed += 1; } else { failed += 1; }
    }

    // 5. seq_read_4t_1m_cold (4 threads x 64 MiB = 256 MiB)
    for (_, k) in &p4_keys {
        discard_cache(*k);
    }
    {
        let paths: Arc<Vec<String>> = Arc::new(p4_keys.iter().map(|(p, _)| p.clone()).collect());
        let ops_tot = Arc::new(AtomicU64::new(0));
        let ops_w = Arc::clone(&ops_tot);
        let t0 = scheduler.now_ns();
        let ok = run_parallel(scheduler, 4, move |wid, sched| {
            let m = make_mount(sched);
            let f = match m.open(&paths[wid], open_ro(), now_ts(sched)) {
                Ok(f) => f,
                Err(e) => {
                    log(format_args!("ERR seq_read_4t_1m_cold wid={wid} open err={e:?}"));
                    return false;
                }
            };
            let mut buf = vec![0u8; 1024 * 1024];
            let mut off = 0u64;
            let mut ops = 0u64;
            while (off as usize) < p4_size {
                match f.read_at(off, &mut buf) {
                    Ok(n) if n > 0 => {
                        off += n as u64;
                        ops += 1;
                    }
                    Err(e) => {
                        log(format_args!("ERR seq_read_4t_1m_cold wid={wid} off={off} err={e:?}"));
                        return false;
                    }
                    Ok(_) => {
                        log(format_args!("ERR seq_read_4t_1m_cold wid={wid} off={off} eof"));
                        return false;
                    }
                }
            }
            ops_w.fetch_add(ops, Ordering::Relaxed);
            off as usize == p4_size
        });
        let us = (scheduler.now_ns() - t0) / 1000;
        report(
            "seq_read_4t_1m_cold",
            (p4_size as u64) * 4,
            ops_tot.load(Ordering::Relaxed),
            us,
            ok,
        );
        if ok { passed += 1; } else { failed += 1; }
    }

    // Warm big_path into file_cache for random 4K read tests.
    if let Ok(f) = mount.open(&big_path, open_ro(), ts) {
        let mut buf = vec![0u8; 64 * 1024];
        let mut off = 0u64;
        while (off as usize) < big_size {
            if let Ok(n) = f.read_at(off, &mut buf) {
                if n == 0 { break; }
                off += n as u64;
            } else {
                break;
            }
        }
    }

    // 6. rand_read_1t_4k_warm (50,000 ops)
    {
        const OPS: u64 = 50_000;
        let pages = (big_size / 4096) as u64;
        let t0 = scheduler.now_ns();
        let mut ok = true;
        if let Ok(f) = mount.open(&big_path, open_ro(), ts) {
            let mut buf = [0u8; 4096];
            let mut x = 0x1234_5678_9abc_def0u64;
            for _ in 0..OPS {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let off = (x % pages) * 4096;
                if f.read_at(off, &mut buf).ok() != Some(4096) {
                    ok = false;
                    break;
                }
            }
        } else {
            ok = false;
        }
        let us = (scheduler.now_ns() - t0) / 1000;
        report("rand_read_1t_4k_warm", OPS * 4096, OPS, us, ok);
        if ok { passed += 1; } else { failed += 1; }
    }

    // 7. rand_read_8t_4k_warm (8 x 50,000 = 400,000 ops)
    {
        const OPS_PER_T: u64 = 50_000;
        let pages = (big_size / 4096) as u64;
        let path_cl = big_path.clone();
        let t0 = scheduler.now_ns();
        let ok = run_parallel(scheduler, 8, move |wid, sched| {
            let m = make_mount(sched);
            let Ok(f) = m.open(&path_cl, open_ro(), now_ts(sched)) else {
                return false;
            };
            let mut buf = [0u8; 4096];
            let mut x = 0x1234_5678_9abc_def0u64 ^ ((wid as u64 + 1) * 0x9e37_79b9_7f4a_7c15);
            for _ in 0..OPS_PER_T {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let off = (x % pages) * 4096;
                if f.read_at(off, &mut buf).ok() != Some(4096) {
                    return false;
                }
            }
            true
        });
        let us = (scheduler.now_ns() - t0) / 1000;
        report("rand_read_8t_4k_warm", OPS_PER_T * 8 * 4096, OPS_PER_T * 8, us, ok);
        if ok { passed += 1; } else { failed += 1; }
    }

    // 8. seq_write_1t_64k_buf (64 MiB buffered)
    let w1_path = format!("{base}/write_1t_buf.bin");
    let w_size: usize = 64 * 1024 * 1024;
    {
        let mut chunk = vec![0u8; 64 * 1024];
        fill_pattern(&mut chunk, 0x3333);
        let t0 = scheduler.now_ns();
        let mut t_open_done = t0;
        let mut t_write_done = t0;
        let mut w1_ns = 0u64;
        let mut alloc_ns = 0u64;
        let mut append_ns = 0u64;
        let mut max_w_ns = 0u64;
        let mut ok = true;
        let mut ops = 0u64;
        if let Ok(f) = mount.open(&w1_path, open_rw_create(), ts) {
            t_open_done = scheduler.now_ns();
            let mut off = 0u64;
            while (off as usize) < w_size {
                let tw0 = scheduler.now_ns();
                match f.write(WritePosition::At(off), &chunk, ts) {
                    Ok(r) if r.bytes == chunk.len() => {
                        let dt = scheduler.now_ns().saturating_sub(tw0);
                        if ops == 0 {
                            w1_ns = dt;
                        } else if off % (1024 * 1024) == 0 {
                            alloc_ns = alloc_ns.saturating_add(dt);
                        } else {
                            append_ns = append_ns.saturating_add(dt);
                        }
                        max_w_ns = max_w_ns.max(dt);
                        off += r.bytes as u64;
                        ops += 1;
                    }
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            t_write_done = scheduler.now_ns();
        } else {
            ok = false;
        }
        let t_end = scheduler.now_ns();
        let us = (t_end - t0) / 1000;
        log(format_args!(
            "seq_write_1t_64k_buf breakdown open_us={} write_us={} (w1_us={} alloc_us={} append_us={} max_us={}) drop_us={}",
            (t_open_done - t0) / 1000,
            (t_write_done.saturating_sub(t_open_done)) / 1000,
            w1_ns / 1000,
            alloc_ns / 1000,
            append_ns / 1000,
            max_w_ns / 1000,
            (t_end.saturating_sub(t_write_done)) / 1000,
        ));
        report("seq_write_1t_64k_buf", w_size as u64, ops, us, ok);
        if ok { passed += 1; } else { failed += 1; }
    }

    // 9. seq_write_1t_64k_sync (64 MiB + fsync)
    let w2_path = format!("{base}/write_1t_sync.bin");
    {
        let mut chunk = vec![0u8; 64 * 1024];
        fill_pattern(&mut chunk, 0x4444);
        let t0 = scheduler.now_ns();
        let mut ok = true;
        let mut ops = 0u64;
        if let Ok(f) = mount.open(&w2_path, open_rw_create(), ts) {
            let mut off = 0u64;
            while (off as usize) < w_size {
                match f.write(WritePosition::At(off), &chunk, ts) {
                    Ok(r) if r.bytes == chunk.len() => {
                        off += r.bytes as u64;
                        ops += 1;
                    }
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok && f.sync(true).is_err() {
                ok = false;
            }
        } else {
            ok = false;
        }
        let us = (scheduler.now_ns() - t0) / 1000;
        report("seq_write_1t_64k_sync", w_size as u64, ops, us, ok);
        if ok { passed += 1; } else { failed += 1; }
    }

    // 10. seq_write_4t_64k_sync (4 x 32 MiB = 128 MiB + fsync)
    {
        let each: usize = 32 * 1024 * 1024;
        let base_s = String::from(base);
        let ops_tot = Arc::new(AtomicU64::new(0));
        let ops_w = Arc::clone(&ops_tot);
        let t0 = scheduler.now_ns();
        let ok = run_parallel(scheduler, 4, move |wid, sched| {
            let m = make_mount(sched);
            let now = now_ts(sched);
            let p = format!("{base_s}/write_4t_{wid}.bin");
            let Ok(f) = m.open(&p, open_rw_create(), now) else {
                return false;
            };
            let mut chunk = vec![0u8; 64 * 1024];
            fill_pattern(&mut chunk, 0x5000 + wid as u64);
            let mut off = 0u64;
            let mut ops = 0u64;
            while (off as usize) < each {
                match f.write(WritePosition::At(off), &chunk, now) {
                    Ok(r) if r.bytes == chunk.len() => {
                        off += r.bytes as u64;
                        ops += 1;
                    }
                    _ => return false,
                }
            }
            if f.sync(true).is_err() {
                return false;
            }
            ops_w.fetch_add(ops, Ordering::Relaxed);
            true
        });
        let us = (scheduler.now_ns() - t0) / 1000;
        report(
            "seq_write_4t_64k_sync",
            (each as u64) * 4,
            ops_tot.load(Ordering::Relaxed),
            us,
            ok,
        );
        if ok { passed += 1; } else { failed += 1; }
    }

    // 11. mixed_rw_4r2w (4 cold readers x 64 MiB in 8 KiB + 2 writers x 32 MiB w/ fsync every 8 MiB)
    for (_, k) in &p4_keys {
        discard_cache(*k);
    }
    {
        let rpaths: Arc<Vec<String>> = Arc::new(p4_keys.iter().map(|(p, _)| p.clone()).collect());
        let base_s = String::from(base);
        let bytes_tot = Arc::new(AtomicU64::new(0));
        let ops_tot = Arc::new(AtomicU64::new(0));
        let b_w = Arc::clone(&bytes_tot);
        let o_w = Arc::clone(&ops_tot);
        let t0 = scheduler.now_ns();
        let ok = run_parallel(scheduler, 6, move |wid, sched| {
            let m = make_mount(sched);
            let now = now_ts(sched);
            if wid < 4 {
                let Ok(f) = m.open(&rpaths[wid], open_ro(), now) else {
                    return false;
                };
                let mut buf = vec![0u8; 8192];
                let mut off = 0u64;
                let mut ops = 0u64;
                while (off as usize) < p4_size {
                    match f.read_at(off, &mut buf) {
                        Ok(n) if n > 0 => {
                            off += n as u64;
                            ops += 1;
                        }
                        _ => return false,
                    }
                }
                b_w.fetch_add(off, Ordering::Relaxed);
                o_w.fetch_add(ops, Ordering::Relaxed);
                off as usize == p4_size
            } else {
                let w_each: usize = 32 * 1024 * 1024;
                let p = format!("{base_s}/mixed_w_{wid}.bin");
                let Ok(f) = m.open(&p, open_rw_create(), now) else {
                    return false;
                };
                let mut chunk = vec![0u8; 64 * 1024];
                fill_pattern(&mut chunk, 0x6000 + wid as u64);
                let mut off = 0u64;
                let mut ops = 0u64;
                while (off as usize) < w_each {
                    match f.write(WritePosition::At(off), &chunk, now) {
                        Ok(r) if r.bytes == chunk.len() => {
                            off += r.bytes as u64;
                            ops += 1;
                        }
                        _ => return false,
                    }
                    if off % (8 * 1024 * 1024) == 0 && f.sync(true).is_err() {
                        return false;
                    }
                }
                b_w.fetch_add(off, Ordering::Relaxed);
                o_w.fetch_add(ops, Ordering::Relaxed);
                true
            }
        });
        let us = (scheduler.now_ns() - t0) / 1000;
        report(
            "mixed_rw_4r2w",
            bytes_tot.load(Ordering::Relaxed),
            ops_tot.load(Ordering::Relaxed),
            us,
            ok,
        );
        if ok { passed += 1; } else { failed += 1; }
    }

    // 12. meta_dir_storm (10 dirs x 100 files = 1,000 files: create + readdir + 4T stat + 4T open/read + unlink)
    {
        const DIRS: usize = 10;
        const PER_DIR: usize = 100;
        let payload = [0xA5u8; 512];
        let m_before = crate::ext4_service::diag_metrics();
        let t0 = scheduler.now_ns();
        let mut ok = true;
        let mut total_ops = 0u64;
        for d in 0..DIRS {
            let dp = format!("{base}/d{d}");
            if let Err(e) = mount.create_directory(&dp, rw_perms().into(), ts) {
                log(format_args!("ERR meta_dir_storm mkdir {dp} err={e:?}"));
                ok = false;
                break;
            }
            for i in 0..PER_DIR {
                let fp = format!("{dp}/f{i}.dat");
                match mount.open(&fp, open_rw_create(), ts) {
                    Ok(f) => {
                        if let Err(e) = f.write(WritePosition::At(0), &payload, ts) {
                            log(format_args!("ERR meta_dir_storm write {fp} err={e:?}"));
                            ok = false;
                            break;
                        }
                        total_ops += 1;
                    }
                    Err(e) => {
                        log(format_args!("ERR meta_dir_storm create {fp} err={e:?}"));
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                break;
            }
        }
        let t_create_done = scheduler.now_ns();
        let m_after_create = crate::ext4_service::diag_metrics();
        // readdir all 10 dirs
        if ok {
            for d in 0..DIRS {
                let dp = format!("{base}/d{d}");
                match mount.open(&dp, open_dir(), ts).and_then(|dir| dir.snapshot_directory()) {
                    Ok(snap) => {
                        if snap.len() < PER_DIR {
                            ok = false;
                        }
                        total_ops += snap.len() as u64;
                    }
                    Err(_) => ok = false,
                }
            }
        }
        let t_readdir_done = scheduler.now_ns();
        // 4T parallel stat + open/read across all 1,000 files
        if ok {
            let base_s = String::from(base);
            let op_cnt = Arc::new(AtomicU64::new(0));
            let op_w = Arc::clone(&op_cnt);
            let par_ok = run_parallel(scheduler, 4, move |_, sched| {
                let m = make_mount(sched);
                let now = now_ts(sched);
                let mut buf = [0u8; 512];
                let mut ops = 0u64;
                for d in 0..DIRS {
                    for i in 0..PER_DIR {
                        let fp = format!("{base_s}/d{d}/f{i}.dat");
                        match m.path_metadata(&fp, true) {
                            Ok(md) if md.length == 512 => {}
                            other => {
                                log(format_args!("ERR meta_dir_storm stat {fp} got={other:?}"));
                                return false;
                            }
                        }
                        ops += 1;
                        let f = match m.open(&fp, open_ro(), now) {
                            Ok(f) => f,
                            Err(e) => {
                                log(format_args!("ERR meta_dir_storm open {fp} err={e:?}"));
                                return false;
                            }
                        };
                        match f.read_at(0, &mut buf) {
                            Ok(512) if buf[0] == 0xA5 => {}
                            other => {
                                log(format_args!("ERR meta_dir_storm read {fp} got={other:?} b0={:#x}", buf[0]));
                                return false;
                            }
                        }
                        ops += 1;
                    }
                }
                op_w.fetch_add(ops, Ordering::Relaxed);
                true
            });
            if !par_ok {
                ok = false;
            }
            total_ops += op_cnt.load(Ordering::Relaxed);
        }
        let t_stat_done = scheduler.now_ns();
        let m_before_unlink = crate::ext4_service::diag_metrics();
        // unlink all 1,000 files + rmdir 10 dirs
        for d in 0..DIRS {
            let dp = format!("{base}/d{d}");
            for i in 0..PER_DIR {
                let fp = format!("{dp}/f{i}.dat");
                let _ = mount.remove(&fp, false, ts);
                total_ops += 1;
            }
            let _ = mount.remove(&dp, true, ts);
        }
        let t_end = scheduler.now_ns();
        let us = (t_end - t0) / 1000;
        let m_after = crate::ext4_service::diag_metrics();
        log(format_args!(
            "meta_dir_storm breakdown create_us={} readdir_us={} stat_read_us={} unlink_us={} d_waits={} (c={} u={}) d_yields={} d_busy_us={} d_r={} (c={} u={}) d_w={} d_fl={} d_txf={}",
            (t_create_done - t0) / 1000,
            (t_readdir_done - t_create_done) / 1000,
            (t_stat_done - t_readdir_done) / 1000,
            (t_end - t_stat_done) / 1000,
            m_after.io_waits.saturating_sub(m_before.io_waits),
            m_after_create.io_waits.saturating_sub(m_before.io_waits),
            m_after.io_waits.saturating_sub(m_before_unlink.io_waits),
            m_after.yields.saturating_sub(m_before.yields),
            m_after.busy_ns.saturating_sub(m_before.busy_ns) / 1000,
            m_after.blk_reads.saturating_sub(m_before.blk_reads),
            m_after_create.blk_reads.saturating_sub(m_before.blk_reads),
            m_after.blk_reads.saturating_sub(m_before_unlink.blk_reads),
            m_after.blk_writes.saturating_sub(m_before.blk_writes),
            m_after.blk_flushes.saturating_sub(m_before.blk_flushes),
            m_after.tx_flushes.saturating_sub(m_before.tx_flushes),
        ));
        report("meta_dir_storm", (DIRS * PER_DIR * 512) as u64, total_ops, us, ok);
        if ok { passed += 1; } else { failed += 1; }
    }

    // Clean up all stress files and directory so root ext4 stays spotless.
    let _ = mount.remove(&big_path, false, ts);
    for (p, _) in &p4_keys {
        let _ = mount.remove(p, false, ts);
    }
    let _ = mount.remove(&w1_path, false, ts);
    let _ = mount.remove(&w2_path, false, ts);
    for i in 0..4usize {
        let _ = mount.remove(&format!("{base}/write_4t_{i}.bin"), false, ts);
    }
    for i in 4..6usize {
        let _ = mount.remove(&format!("{base}/mixed_w_{i}.bin"), false, ts);
    }
    let _ = mount.remove(base, true, ts);

    let m = crate::ext4_service::diag_metrics();
    log(format_args!(
        "DONE passed={passed} failed={failed} io_waits={} irq_wakes={} spin_us={} spin_hits={} yields={} busy_us={} blk_r={} blk_w={} blk_fl={} dma_r={} dma_w={} tx_fl={}",
        m.io_waits,
        m.irq_wakes,
        m.spin_ns / 1000,
        m.spin_hits,
        m.yields,
        m.busy_ns / 1000,
        m.blk_reads,
        m.blk_writes,
        m.blk_flushes,
        m.dma_reads,
        m.dma_writes,
        m.tx_flushes,
    ));
}
