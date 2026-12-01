//! Fresh KVM CLOCK_REALTIME pairing. No launch-stamp extrapolation or fallback.
use core::{cell::UnsafeCell, marker::PhantomData, sync::atomic::{AtomicBool, Ordering, compiler_fence}};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error { Unsupported, InvalidMemory, WrongCpu, Busy, Hypercall(i64), InvalidTime, Counter, Overflow }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Conduit { Intel, Amd }
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Pairing { pub seconds:i64, pub nanos:i64, pub tsc:u64, pub flags:u32, pub reserved:[u32;9] }
const _: () = assert!(core::mem::size_of::<Pairing>()==64 && core::mem::align_of::<Pairing>()==8);
pub fn discover(cpu:[u32;3], hypervisor:bool, highest:u32, kvm:[u32;3])->Result<Conduit,Error> {
    if !hypervisor || highest<0x40000001 || highest>=0x40000100 || kvm!=[0x4b4d564b,0x564b4d56,0x4d] {return Err(Error::Unsupported);}
    match cpu {
        [0x756e6547,0x49656e69,0x6c65746e]=>Ok(Conduit::Intel), // EBX, EDX, ECX
        [0x68747541,0x69746e65,0x444d4163]=>Ok(Conduit::Amd),
        _=>Err(Error::Unsupported),
    }
}
/// Exclusive retained, contiguous, initialized Normal RAM with a truthful GPA.
/// # Safety
/// The complete extent remains mapped RW/NX and alive until drop; no aliases,
/// hypervisor/device users, remapping or mutable byte borrows escape this lease.
/// GPA is the authentic allocation's physical range, never a caller/VA cast.
pub unsafe trait Ram {
    fn address(&self)->*mut u8;
    fn gpa(&self)->u64;
    fn bytes(&self)->usize;
}
/// A fixed CPU conduit. Mask acquisition cannot allocate/borrow HostState.
/// # Safety
/// mask() disables local interrupts until its guard drops; invoke completes all
/// hypervisor writes synchronously, preserves the specified ABI, and has a full
/// compiler memory clobber. counter is the admitted invariant TSC on home().
pub unsafe trait Platform {
    type Mask;
    fn mask(&self)->Self::Mask;
    fn home(&self)->u32;
    fn ticks(&self)->u64;
    fn frequency(&self)->u64;
    fn conduit(&self)->Conduit;
    unsafe fn invoke(&self,conduit:Conduit,gpa:u64)->i64;
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sample {pub unix_ns:u64,pub paired_ns:u64,pub received_ns:u64}
fn nanos(ticks:u64,hz:u64)->Result<u64,Error> {
    if hz==0{return Err(Error::Counter);}
    u64::try_from(u128::from(ticks)*1_000_000_000/u128::from(hz)).map_err(|_|Error::Overflow)
}
pub fn decode(pair:Pairing,before:u64,after:u64,hz:u64)->Result<Sample,Error> {
    if pair.seconds<0 || !(0..1_000_000_000).contains(&pair.nanos) || pair.flags!=0 || pair.reserved!=[0;9] {return Err(Error::InvalidTime);}
    if before>pair.tsc || pair.tsc>after || nanos(after.checked_sub(before).ok_or(Error::Counter)?,hz)?>1_000_000_000 {return Err(Error::Counter);}
    let unix_ns=(pair.seconds as u64).checked_mul(1_000_000_000).and_then(|n|n.checked_add(pair.nanos as u64)).ok_or(Error::Overflow)?;
    Ok(Sample{unix_ns,paired_ns:nanos(pair.tsc,hz)?,received_ns:nanos(after,hz)?})
}
/// No Clone/Send/Sync: fixed-home, affine RAM owner, synchronous copied samples.
/// Services publication does not confer another CPU's sampling authority.
pub struct Source<L:Ram,P:Platform> {
    ram:UnsafeCell<L>, platform:P, conduit:Conduit, home:u32, busy:AtomicBool,
    _local:PhantomData<*mut ()>,
}
struct Busy<'a>(&'a AtomicBool);
impl Drop for Busy<'_>{fn drop(&mut self){self.0.store(false,Ordering::Release)}}
impl<L:Ram,P:Platform> Source<L,P> {
    pub fn new(ram:L,platform:P)->Result<Self,Error> {
        let address=ram.address() as usize;let gpa=ram.gpa();
        if address==0 || address%8!=0 || gpa%8!=0 || ram.bytes()<64 || address.checked_add(64).is_none() || gpa.checked_add(64).is_none() || platform.frequency()==0 {return Err(Error::InvalidMemory);}
        let home=platform.home();let conduit=platform.conduit();
        Ok(Self{ram:UnsafeCell::new(ram),platform,conduit,home,busy:AtomicBool::new(false),_local:PhantomData})
    }
    pub fn sample(&self)->Result<Sample,Error> {
        let _mask=self.platform.mask();
        if self.platform.home()!=self.home{return Err(Error::WrongCpu);}
        if self.busy.compare_exchange(false,true,Ordering::Acquire,Ordering::Relaxed).is_err(){return Err(Error::Busy);}
        let _busy=Busy(&self.busy);
        // SAFETY: the local mask/fixed CPU and atomic guard exclude every other
        // read/reentrant call. No Rust reference overlaps the synchronous write.
        let ram=unsafe{&*self.ram.get()};let pointer=ram.address();
        unsafe{core::ptr::write_bytes(pointer,0xff,64)};
        compiler_fence(Ordering::SeqCst);
        let before=self.platform.ticks();
        let status=unsafe{self.platform.invoke(self.conduit,ram.gpa())};
        let after=self.platform.ticks();
        compiler_fence(Ordering::SeqCst);
        if status!=0{return Err(Error::Hypercall(status));}
        // Volatile copy only after successful completion. Poison makes partial
        // writes fail the ABI/field validation; failed calls return no old UTC.
        let pair=unsafe{core::ptr::read_volatile(pointer.cast::<Pairing>())};
        decode(pair,before,after,self.platform.frequency())
    }
}

/// Bounded per-CPU sources. The caller supplies its authenticated CPU index;
/// each retained Source independently rejects execution on a different CPU.
/// Busy rejection also prevents recursive initialization from aliasing storage.
pub struct Sources<L:Ram,P:Platform,const N:usize> {
    slots:[UnsafeCell<Option<Source<L,P>>>;N],
    busy:[AtomicBool;N],
}
impl<L:Ram,P:Platform,const N:usize> Sources<L,P,N> {
    pub fn new()->Self {
        Self{slots:core::array::from_fn(|_|UnsafeCell::new(None)),busy:core::array::from_fn(|_|AtomicBool::new(false))}
    }
    pub fn sample(&self,cpu:usize,initialize:impl FnOnce()->Result<Source<L,P>,Error>)->Result<Sample,Error>{
        let busy=self.busy.get(cpu).ok_or(Error::WrongCpu)?;
        if busy.compare_exchange(false,true,Ordering::Acquire,Ordering::Relaxed).is_err(){return Err(Error::Busy)}
        let _busy=Busy(busy);
        // SAFETY: this slot's guard excludes every other access, including
        // initialization and reentry. Neither source nor RAM reference escapes.
        let slot=unsafe{&mut *self.slots[cpu].get()};
        if slot.is_none(){*slot=Some(initialize()?);}
        slot.as_ref().unwrap().sample()
    }
}

/// Fresh UTC validation owns the *paired* TSC origin, not the caller's epoch.
pub struct Anchor {unix_ns:u64,paired_ns:u64}
impl Anchor {
    pub fn origin_ns(&self)->u64{self.paired_ns}
    pub fn new(stamp:u64,sample:Sample)->Result<Self,Error> {
        if (sample.unix_ns/1_000_000_000).checked_sub(stamp).ok_or(Error::InvalidTime)?>300 {return Err(Error::InvalidTime);}
        Ok(Self{unix_ns:sample.unix_ns,paired_ns:sample.paired_ns})
    }
    pub fn read(&self,sample:Sample)->Result<(u64,u32),Error> {
        let elapsed=sample.paired_ns.checked_sub(self.paired_ns).ok_or(Error::Counter)?;
        let expected=self.unix_ns.checked_add(elapsed).ok_or(Error::Overflow)?;
        if sample.unix_ns.abs_diff(expected)>300_000_000_000 {return Err(Error::InvalidTime);}
        Ok((sample.unix_ns/1_000_000_000,(sample.unix_ns%1_000_000_000)as u32))
    }
}

#[cfg(all(target_arch="x86_64",not(test)))]
mod native {
    use super::*;
    use core::arch::{asm,x86_64::__cpuid};
    pub struct Hardware {hz:u64,conduit:Conduit}
    impl Hardware {
        pub fn discover()->Result<Self,Error> {
            let cpu=__cpuid(0);let one=__cpuid(1);let kvm=__cpuid(0x40000000);
            let conduit=super::discover([cpu.ebx,cpu.edx,cpu.ecx],one.ecx&(1<<31)!=0,kvm.eax,[kvm.ebx,kvm.ecx,kvm.edx])?;
            if one.edx&(1<<4)==0 || __cpuid(0x80000000).eax<0x80000007 || __cpuid(0x80000007).edx&(1<<8)==0 {return Err(Error::Unsupported);}
            let architectural=if cpu.eax>=0x15 {let l=__cpuid(0x15);super::super::time::cpuid_frequency(l.eax,l.ebx,l.ecx).ok()}else{None};
            let hz=architectural.or_else(||if kvm.eax>=0x40000010 {super::super::time::kvm_cpuid_frequency([kvm.ebx,kvm.ecx,kvm.edx],kvm.eax,__cpuid(0x40000010).eax).ok()}else{None}).ok_or(Error::Unsupported)?;
            Ok(Self{hz,conduit})
        }
    }
    pub struct Mask {restore:bool}
    impl Drop for Mask {fn drop(&mut self){if self.restore {unsafe{asm!("sti",options(nostack))}}}}
    unsafe impl Platform for Hardware {
        type Mask=Mask;
        fn mask(&self)->Mask {let flags:u64;unsafe{asm!("pushfq","pop {}","cli",out(reg) flags)};Mask{restore:flags&(1<<9)!=0}}
        fn home(&self)->u32{__cpuid(1).ebx>>24}
        fn ticks(&self)->u64 {let lo:u32;let hi:u32;unsafe{asm!("lfence","rdtsc","lfence",out("eax")lo,out("edx")hi,options(nostack,preserves_flags))};u64::from(hi)<<32|u64::from(lo)}
        fn frequency(&self)->u64{self.hz}
        fn conduit(&self)->Conduit{self.conduit}
        unsafe fn invoke(&self,conduit:Conduit,gpa:u64)->i64 {unsafe{hypercall(conduit,gpa)}}
    }
    // RBX is callee-saved and reserved by LLVM in some code models. Save it
    // explicitly; RDI is only a carrier, never an additional hypercall argument.
    // No nomem/readonly/pure/preserves_flags: host writes the GPA synchronously.
    pub unsafe fn hypercall(conduit:Conduit,gpa:u64)->i64 {
        let result:i64;
        match conduit {
            Conduit::Intel=>unsafe{asm!("push rbx","mov rbx, rdi","vmcall","pop rbx",in("rdi")gpa,inout("rax")9_i64=>result,inout("rcx")0_u64=>_,inout("rdx")0_u64=>_,inout("rsi")0_u64=>_)},
            Conduit::Amd=>unsafe{asm!("push rbx","mov rbx, rdi","vmmcall","pop rbx",in("rdi")gpa,inout("rax")9_i64=>result,inout("rcx")0_u64=>_,inout("rdx")0_u64=>_,inout("rsi")0_u64=>_)},
        }
        result
    }
}
#[cfg(all(target_arch="x86_64",not(test)))]
pub use native::Hardware;

#[cfg(test)]
#[path="../../tests/x86-platform/clock_protocol.rs"]
mod tests;

/// Diagnostic cadence only; never supplies or modifies returned time.
pub struct Cadence {initial:AtomicBool,boundary:AtomicBool,minute:core::sync::atomic::AtomicU64}
impl Cadence {
    pub const fn new()->Self{Self{initial:AtomicBool::new(false),boundary:AtomicBool::new(false),minute:core::sync::atomic::AtomicU64::new(0)}}
    pub fn due(&self,elapsed_ns:u64)->u8 {
        let mut reason=0;
        if !self.initial.swap(true,Ordering::Relaxed){reason|=1;}
        if elapsed_ns>=450_000_000_000 && !self.boundary.swap(true,Ordering::Relaxed){reason|=2;}
        let minute=elapsed_ns/60_000_000_000;
        if minute>self.minute.load(Ordering::Relaxed){self.minute.store(minute,Ordering::Relaxed);reason|=4;}
        reason
    }
}

/// Sample a battery-backed MC146818 in UTC. Require two complete equal
/// snapshots outside the update interval, including status and century.
pub fn cmos_seconds(century: Option<u8>, mut read: impl FnMut(u8) -> Option<u8>) -> Option<u64> {
    fn number(raw: u8, binary: bool) -> Option<u32> {
        if binary { return Some(u32::from(raw)); }
        let (hi, lo) = (raw >> 4, raw & 15);
        (hi < 10 && lo < 10).then_some(u32::from(hi) * 10 + u32::from(lo))
    }
    let mut previous = None;
    for _ in 0..128 {
        if read(0x0a)? & 0x80 != 0 { continue; }
        if read(0x0d)? & 0x80 == 0 { return None; }
        let sample = [read(0x0b)?, read(0)?, read(2)?, read(4)?, read(7)?, read(8)?, read(9)?,
            match century { Some(register) => read(register)?, None => 0 }];
        if read(0x0a)? & 0x80 != 0 { previous = None; continue; }
        if previous.replace(sample) != Some(sample) { continue; }
        let [status, second, minute, raw_hour, day, month, year, high] = sample;
        if status & 0x80 != 0 { return None; }
        let binary = status & 4 != 0;
        let second = number(second, binary)?;
        let minute = number(minute, binary)?;
        let hour = if status & 2 != 0 { number(raw_hour, binary)? } else {
            let hour = number(raw_hour & 0x7f, binary)?;
            if !(1..=12).contains(&hour) { return None; }
            hour % 12 + if raw_hour & 0x80 != 0 { 12 } else { 0 }
        };
        let year = number(year, binary)?;
        if year > 99 { return None; }
        let year = if century.is_some() { number(high, binary)? * 100 + year }
            else if year < 70 { 2000 + year } else { 1900 + year };
        if !(1970..=9999).contains(&year) || hour > 23 || minute > 59 || second > 59 { return None; }
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let months = [31, 28 + u32::from(leap), 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        let month = number(month, binary)?.checked_sub(1)? as usize;
        let day = number(day, binary)?;
        if day == 0 || day > *months.get(month)? { return None; }
        let leap_days = |y: u32| y / 4 - y / 100 + y / 400;
        let days = (year - 1970) * 365 + leap_days(year - 1) - leap_days(1969)
            + months[..month].iter().sum::<u32>() + day - 1;
        return Some(u64::from(days) * 86400 + u64::from(hour * 3600 + minute * 60 + second));
    }
    None
}

#[cfg(test)]
mod cmos_tests {
    use super::*;
    #[test]
    fn leap_day_bcd_pm_and_invalid_battery() {
        let mut bytes = [0; 128];
        for (reg, value) in [(0xd, 0x80), (4, 0x92), (7, 0x29), (8, 2), (9, 0x24), (0x32, 0x20)] {
            bytes[reg] = value;
        }
        let sample = |regs: &[u8; 128]| cmos_seconds(Some(0x32), |reg| Some(regs[reg as usize]));
        assert_eq!(sample(&bytes), Some(1_709_208_000));
        bytes[9] = 0x23;
        assert_eq!(sample(&bytes), None);
        bytes[9] = 0x24;
        bytes[0xd] = 0;
        assert_eq!(sample(&bytes), None);
    }
}
