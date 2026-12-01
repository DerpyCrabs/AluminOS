//! Calls the real retained Host concurrently; no synthetic backend or device access.
#![forbid(unsafe_code)]
use crate::{acpi_host::BootstrapHost,frame_owner::Frames};
use aluminos_acpi::host::{Host,InterruptState};
use core::sync::atomic::{AtomicBool,AtomicU64,Ordering};
const ROUNDS:u64=64;
static PHASE:[AtomicU64;4]=[const{AtomicU64::new(0)};4];
static DONE:[AtomicBool;4]=[const{AtomicBool::new(false)};4];
static FRAMES: spin::Once<&'static Frames> = spin::Once::new();
static MAPPED: AtomicU64 = AtomicU64::new(0);
static START_MAPPING: AtomicBool = AtomicBool::new(false);
static START_TASKS: AtomicBool = AtomicBool::new(false);
static RELEASE: AtomicBool = AtomicBool::new(false);
static FAILED:AtomicBool=AtomicBool::new(false);
static ELAPSED:[AtomicU64;4]=[const{AtomicU64::new(0)};4];
struct Mask(&'static BootstrapHost,Option<InterruptState>);
impl Drop for Mask{fn drop(&mut self){self.0.restore_interrupts(self.1.take().unwrap());}}
fn barrier(cpu:usize,phase:u64,host:&BootstrapHost)->Result<(),&'static str>{
    PHASE[cpu].store(phase,Ordering::Release);let start=host.now_ns();
    while PHASE.iter().any(|p|p.load(Ordering::Acquire)<phase){
        if FAILED.load(Ordering::Acquire)||host.now_ns().saturating_sub(start)>5_000_000_000{return Err("Host barrier");}
        core::hint::spin_loop();
    }
    Ok(())
}
fn exercise(cpu:usize,host:&'static BootstrapHost,frames:&'static Frames)->Result<(),&'static str>{
    for round in 0..ROUNDS{
        barrier(cpu,round*2+1,host)?;
        {
            let _mask=Mask(host,Some(host.disable_interrupts()));
            let mut pages=frames.allocate(2,1).map_err(|_|"Host frames")?;
            let value=(round as u8)^(cpu as u8);pages.as_bytes_mut()[0]=value;
            let mut mapping=host.map_owned(pages,crate::arch::memory::owned::Layout::Guarded).map_err(|_|"Host map")?;
            host.protect_owned(&mut mapping,crate::arch::memory::owned::Access::ReadOnly).map_err(|_|"Host protect RO")?;
            host.protect_owned(&mut mapping,crate::arch::memory::owned::Access::ReadWrite).map_err(|_|"Host protect RW")?;
            let pages=host.unmap_owned(mapping).map_err(|_|"Host unmap")?;
            if pages.as_bytes()[0]!=value{return Err("Host backing changed");}
            drop(pages);
        }
        // Only CPU0 owns device Runtime. Its regular admission must still work
        // while other CPUs use the separated shared Host service entries.
        if cpu==0{host.dispatch().map_err(|_|"primary Runtime dispatch")?;}
        barrier(cpu,round*2+2,host)?;
    }
    Ok(())
}
pub(crate) fn initialize(cpus: usize, frames: &'static Frames) -> Result<(), &'static str> {
    if cpus != DONE.len() { return Err("Host diagnostic requires four CPUs"); }
    crate::smp_host_scheduler::initialize()?;
    FRAMES.call_once(|| frames);
    Ok(())
}
pub(crate) fn enabled() -> bool { FRAMES.get().is_some() }
pub(crate) fn secondary(cpu:usize, host:&'static BootstrapHost, frames:&'static Frames) {
    if !enabled() { return; }
    run(cpu, host, frames);
    while !RELEASE.load(Ordering::Acquire) { core::hint::spin_loop(); }
}
pub(crate) fn primary(host: &'static BootstrapHost, running:&crate::arch::smp::Running) -> Result<(), &'static str> {
    let Some(&frames) = FRAMES.get() else { return Ok(()); };
    if running.service_destination(0).is_ok() || running.service_destination(usize::MAX).is_ok() {
        return Err("invalid service destination admitted");
    }
    let baseline = frames.availability();
    let transactions = host.mapping_metrics()[0];
    START_MAPPING.store(true, Ordering::Release);
    mapping_work(0, host, frames);
    let joined = host.now_ns();
    while MAPPED.load(Ordering::Acquire) != 15 {
        if host.now_ns().saturating_sub(joined) > 10_000_000_000 { return Err("Host mapping join"); }
        core::hint::spin_loop();
    }
    if FAILED.load(Ordering::Acquire) || frames.availability() != baseline { return Err("Host mapping restoration"); }
    // Each admitted home maps, protects twice, and unmaps in every round.
    if host.mapping_metrics()[0].saturating_sub(transactions) < ROUNDS * 4 * DONE.len() as u64 {
        return Err("missing shared mapping transactions");
    }
    START_TASKS.store(true, Ordering::Release);
    scheduler_work(0, host, frames);
    let start = host.now_ns();
    while !DONE.iter().all(|v| v.load(Ordering::Acquire)) {
        if host.now_ns().saturating_sub(start) > 5_000_000_000 { return Err("Host diagnostic join"); }
        core::hint::spin_loop();
    }
    if FAILED.load(Ordering::Acquire) { return Err("native Host work/restoration"); }
    host.dispatch().map_err(|_|"retained primary Runtime")?;
    let mut report = alloc::string::String::new();
    {
        let out = &mut report;
        use core::fmt::Write;
        running.report_start(out)?;
        crate::smp_host_scheduler::finish(out)?;
        for cpu in 0..4 {
            writeln!(out,"AluminOS: SMP-HOST CPU id={cpu} rounds=64 maps=64 protects=128 unmaps=64 ns={}",ELAPSED[cpu].load(Ordering::Acquire)).map_err(|_|"console")?;
        }
        writeln!(out,"AluminOS: SMP-HOST PASS cpus=4 shared=real primary-runtime=retained").map_err(|_|"console")?;
    }
    for line in report.lines() { crate::application_runtime::log_line(format_args!("{line}")); }
    RELEASE.store(true,Ordering::Release);
    Ok(())
}
fn run(cpu:usize,host:&'static BootstrapHost,frames:&'static Frames) {
    while !START_MAPPING.load(Ordering::Acquire) { core::hint::spin_loop(); }
    mapping_work(cpu,host,frames);
    while !START_TASKS.load(Ordering::Acquire) { core::hint::spin_loop(); }
    scheduler_work(cpu,host,frames);
}
fn mapping_work(cpu:usize,host:&'static BootstrapHost,frames:&'static Frames){
    let start=host.now_ns();
    if exercise(cpu,host,frames).is_err(){FAILED.store(true,Ordering::Release);}
    ELAPSED[cpu].store(host.now_ns().saturating_sub(start),Ordering::Release);
    MAPPED.fetch_or(1 << cpu, Ordering::Release);
}
fn scheduler_work(cpu:usize,host:&'static BootstrapHost,frames:&'static Frames){
    crate::smp_host_scheduler::run(cpu,host,frames);
    DONE[cpu].store(true,Ordering::Release);
    if cpu!=0{crate::arch::smp::notify_cpu(0);}
}
