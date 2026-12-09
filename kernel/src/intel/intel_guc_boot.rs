//! GuC 70 ADS and scratch parameters for the initial hardware-discovery boot.
//! Intel MIT intel_guc_fwif.h/intel_guc.c and xe_guc_ads_populate_minimal,
//! Linux 7.3.1. The minimal ADS admits no engines; admit_rcs adds initial
//! RCS0 registration metadata. Engine execution/recovery setup is separate.
#![forbid(unsafe_code)]
pub const ADS_BASE:u64=0x0300_0000;
pub const LOG_BASE:u64=0x0400_0000;
pub const LOG_BYTES:usize=4*4096; // state page, debug, crash, capture: 4 KiB each
pub const ADS_HEADER:usize=4572;
pub const POLICIES:usize=ADS_HEADER;
pub const SYSTEM_INFO:usize=POLICIES+96;
pub const PRIVATE:usize=0x6000; // includes reserved engine-usage backing
pub const GOLDEN_RCS:u64=0x0720_0000;
pub const VCS_GOLDEN_BYTES: usize = 2 * 4096;
pub const GOLDEN_BYTES:usize=14*4096;

#[derive(Debug,PartialEq,Eq)]
pub enum Error {Size,Address,Overlap,Identity,Doorbells}

pub fn ads_bytes(private:u32)->Result<usize,Error>{
    if private==0 || private>32*1024*1024 || private%4096!=0{return Err(Error::Size);}
    Ok(PRIVATE+private as usize)
}

fn span(base:u64,bytes:usize)->Result<core::ops::Range<u64>,Error>{
    let end=base.checked_add(bytes as u64).ok_or(Error::Address)?;
    if base==0 || base%4096!=0 || bytes==0 || bytes%4096!=0 || end>1<<32 {
        return Err(Error::Address);
    }
    Ok(base..end)
}

fn put(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

/// Zero-initialized boot-only ADS. GuC owns private storage after publication.
/// The doorbell count comes from the owned GT register, never a host profile.
pub fn initialize_ads(bytes:&mut[u8],base:u64,private:u32,doorbells:u32)->Result<(),Error>{
    let size=ads_bytes(private)?;
    if bytes.len()!=size{return Err(Error::Size);}
    span(base,size)?;
    if !(1..=256).contains(&doorbells){return Err(Error::Doorbells);}
    bytes.fill(0);
    put(bytes,4100,(base+POLICIES as u64) as u32);
    put(bytes,4104,(base+SYSTEM_INFO as u64) as u32);
    put(bytes,4244,(base+PRIVATE as u64) as u32);
    put(bytes,POLICIES+64,500_000); // DPC promote time, microseconds
    put(bytes,POLICIES+68,1); // valid policy
    put(bytes,POLICIES+72,15); // maximum work items
    put(bytes,POLICIES+76,1); // no automatic engine reset before full engine setup
    bytes[SYSTEM_INFO..SYSTEM_INFO+512].fill(32); // invalid instance mapping
    // generic_gt_sysinfo[2]: doorbells per SQIDI. All engine masks stay zero.
    put(bytes,SYSTEM_INFO+512+64+2*4,doorbells);
    Ok(())
}

/// Admit RCS0 before firmware boot, retaining reserved golden backing. Like
/// i915's guc_prep_golden_context, the actual engine state is filled only after
/// its first execution. Automatic engine reset remains disabled; this is not
/// a completed reset/recovery register set or a license to submit work.
pub fn admit_rcs(bytes:&mut[u8],base:u64,private:u32,golden:u64)->Result<(),Error>{
    admit_engine(bytes, base, private, LOG_BASE, golden, 0, GOLDEN_BYTES)
}

pub fn admit_vcs0(bytes: &mut [u8], base: u64, private: u32, log: u64, golden: u64) -> Result<(), Error> {
    admit_engine(bytes, base, private, log, golden, 1, VCS_GOLDEN_BYTES)
}

fn admit_engine(bytes: &mut [u8], base: u64, private: u32, log: u64,
    golden: u64, class: usize, context_bytes: usize) -> Result<(), Error> {
    if bytes.len()!=ads_bytes(private)?{return Err(Error::Size);}
    let ads=span(base,bytes.len())?;let state=span(golden,context_bytes)?;
    let log=span(log,LOG_BYTES)?;
    if [ads,log].iter().any(|r|r.start<state.end && state.start<r.end){return Err(Error::Overlap);}
    let read=|at|u32::from_le_bytes(bytes[at..at+4].try_into().unwrap());
    if read(POLICIES+76)!=1 || read(4104)!=(base+SYSTEM_INFO as u64) as u32 {
        return Err(Error::Identity);
    }
    bytes[SYSTEM_INFO + 32 * class]=0; // logical instance 0 -> physical 0
    let slot = 4 * class;
    bytes[SYSTEM_INFO+512+slot..SYSTEM_INFO+516+slot].copy_from_slice(&1u32.to_le_bytes());
    bytes[4116+slot..4120+slot].copy_from_slice(&(golden as u32).to_le_bytes());
    let engine_bytes=(context_bytes-4096-96*4) as u32;
    bytes[4180+slot..4184+slot].copy_from_slice(&engine_bytes.to_le_bytes());
    Ok(())
}

/// Fixed 4-KiB log sections use zero size fields (ABI encodes count minus one).
/// Address validation completes before any caller can write scratch registers.
pub fn parameters(ads:u64,ads_size:usize,log:u64,id:u16,revision:u8)->Result<[u32;14],Error>{
    let a=span(ads,ads_size)?;let l=span(log,LOG_BYTES)?;
    if ads_size<PRIVATE{return Err(Error::Size);}
    if a.start<l.end && l.start<a.end{return Err(Error::Overlap);}
    let wa_flags = match (id, revision) {
        (0x7d51, 3) => (1 << 16) | (1 << 22), // ARL/MTL RCS-CCS switchout, RC6 TSC check
        (0xb080, 4) => 1 << 11,               // PTL B0 verified GuC WA flags
        _ => return Err(Error::Identity),
    };
    let mut words=[0;14];
    words[0]=log as u32|3; // valid, half-full notification
    words[1]=wa_flags;
    words[4]=((ads>>12)<<1) as u32;
    words[5]=((id as u32)<<16)|revision as u32;
    Ok(words)
}

/// Xe-LPG GuC shared power-control ABI. Override only the GTPERF enable pair.
pub fn initialize_slpc(bytes: &mut [u8]) -> Result<(), Error> {
    if bytes.len() != 8192 { return Err(Error::Size); }
    bytes.fill(0);
    put(bytes, 0, 8192);
    let overrides = 3 * 64;
    put(bytes, overrides, 3);
    put(bytes, overrides + 256 / 8, 1);
    Ok(())
}
