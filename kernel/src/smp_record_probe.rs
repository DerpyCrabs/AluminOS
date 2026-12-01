//! Four-CPU contention on the actual production thread record reservation policy.
#![forbid(unsafe_code)]
use core::sync::atomic::{AtomicBool,AtomicU64,Ordering};
use crate::thread_records::Records;
const ROUNDS:u64=256;
static RECORDS:Records<u64,(usize,u64),4>=Records::new();
static PHASE:[AtomicU64;4]=[const{AtomicU64::new(0)};4];
static DONE:[AtomicBool;4]=[const{AtomicBool::new(false)};4];
static ELAPSED:[AtomicU64;4]=[const{AtomicU64::new(0)};4];
static FAILED:AtomicBool=AtomicBool::new(false);
fn barrier(id:usize,phase:u64,ticks:fn()->u64,frequency:u64)->Result<(), &'static str>{
    PHASE[id].store(phase,Ordering::Release);
    let start=ticks();
    while PHASE.iter().any(|p|p.load(Ordering::Acquire)<phase){
        if FAILED.load(Ordering::Acquire)||ticks().wrapping_sub(start)>frequency*5{return Err("record barrier");}
        core::hint::spin_loop();
    }
    Ok(())
}
fn exercise(id:usize,ticks:fn()->u64,frequency:u64)->Result<(), &'static str>{
    for round in 0..ROUNDS{
        let phase=round*6;
        let mut lease=RECORDS.reserve().ok_or("record reservation")?;
        lease.set(round,(id,round));
        barrier(id,phase+1,ticks,frequency)?;
        if RECORDS.reserve().is_some(){return Err("leased slot reused");}
        for peer in 0..4{
            if !RECORDS.views().contains(&Some((peer,round)))||RECORDS.edit(|v|v.0==peer).is_some(){return Err("leased identity visibility");}
        }
        barrier(id,phase+2,ticks,frequency)?;
        drop(lease);
        barrier(id,phase+3,ticks,frequency)?;
        let mut lease=RECORDS.edit(|v|v.0==id).ok_or("record edit")?;
        if *lease.value()!=round{return Err("record owner changed");}
        *lease.value()+=1;
        if lease.take()!=Some(round+1){return Err("record owned retirement");}
        barrier(id,phase+4,ticks,frequency)?;
        if RECORDS.reserve().is_some()||!RECORDS.views().contains(&Some((id,round))){return Err("edit capacity/identity");}
        barrier(id,phase+5,ticks,frequency)?;
        drop(lease);
        if RECORDS.views().contains(&Some((id,round))){return Err("record retirement publication");}
        barrier(id,phase+6,ticks,frequency)?;
    }
    Ok(())
}
pub(crate) fn run(id:usize,ticks:fn()->u64,frequency:u64){
    let start=ticks();
    if exercise(id,ticks,frequency).is_err(){FAILED.store(true,Ordering::Release);}
    ELAPSED[id].store(ticks().wrapping_sub(start),Ordering::Release);
    DONE[id].store(true,Ordering::Release);
}
pub(crate) fn elapsed(id:usize)->u64{ELAPSED[id].load(Ordering::Acquire)}
pub(crate) fn finished()->bool{DONE.iter().all(|v|v.load(Ordering::Acquire))}
pub(crate) fn passed()->bool{finished()&&!FAILED.load(Ordering::Acquire)&&RECORDS.views().iter().all(Option::is_none)}

pub(crate) fn report(out: &mut impl core::fmt::Write, frequency: u64) -> Result<(), &'static str> {
    if !passed() { return Err("thread record reservation"); }
    for id in 0..4 {
        writeln!(out,"AluminOS: SMP-RECORDS CPU id={id} ticks={} frequency={frequency}",elapsed(id)).map_err(|_|"console")?;
    }
    writeln!(out,"AluminOS: SMP-RECORDS PASS cpus=4 rounds=256 reserved=exclusive editing=visible owners=retired").map_err(|_|"console")
}
