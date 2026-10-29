//! Calls the real retained Host concurrently; no synthetic backend or device access.
#![forbid(unsafe_code)]
use crate::{acpi_host::BootstrapHost,frame_owner::Frames};
use aluminos_acpi::host::{Host,InterruptState};
use core::sync::atomic::{AtomicBool,AtomicU64,Ordering};
const ROUNDS:u64=64;
static PHASE:[AtomicU64;4]=[const{AtomicU64::new(0)};4];
static DONE:[AtomicBool;4]=[const{AtomicBool::new(false)};4];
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
pub(crate) fn run(cpu:usize,host:&'static BootstrapHost,frames:&'static Frames){
    let start=host.now_ns();
    if exercise(cpu,host,frames).is_err(){FAILED.store(true,Ordering::Release);}
    crate::smp_host_scheduler::run(cpu,host,frames);
    ELAPSED[cpu].store(host.now_ns().saturating_sub(start),Ordering::Release);
    DONE[cpu].store(true,Ordering::Release);
    if cpu!=0{crate::arch::smp::notify_cpu(0);}
}
pub(crate) fn passed()->bool{!FAILED.load(Ordering::Acquire)&&DONE.iter().all(|v|v.load(Ordering::Acquire))}
pub(crate) fn elapsed(cpu:usize)->u64{ELAPSED[cpu].load(Ordering::Acquire)}
