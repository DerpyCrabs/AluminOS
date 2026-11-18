//! IP 12.74 root-tile RCS user interrupt, exclusively owned after FLR.
//! Intel MIT intel_gt_irq.c / i915_irq.c: shared identity must be serviced
//! before clearing its bank. No display, GuC or other engine is enabled here.
#![forbid(unsafe_code)]
use super::intel_guc_upload::Bus;
pub const TILE:u32=0x190008;
pub const MASTER:u32=0x190010;
pub const BANK:u32=0x190018;
pub const IDENTITY:u32=0x190060;
pub const SELECTOR:u32=0x190070;
const ENABLE:u32=0x190030;
const MASK:u32=0x190090;
#[derive(Debug,PartialEq,Eq)]
pub enum Error<E>{Io(E),Clock,Timeout,Pending{tile:u32,master:u32,bank:u32},Identity(u32)}

/// Stop our source before route teardown, attempting every masking operation.
pub fn mask<B:Bus>(bus:&mut B)->Result<(),Error<B::Fault>>{
    let top=bus.write(TILE,0).map_err(Error::Io);
    let enable=bus.write(ENABLE,0).map_err(Error::Io);
    let mask=bus.write(MASK,u32::MAX).map_err(Error::Io);
    let posting=bus.read(TILE).map_err(Error::Io);
    top?;enable?;mask?;posting?;Ok(())
}
/// Caller already admitted a permanent MSI destination. Reject stale state;
/// silently clearing an earlier GPU completion would conceal ownership bugs.
pub fn arm<B:Bus>(bus:&mut B)->Result<(),Error<B::Fault>>{
    mask(bus)?;
    let tile=bus.read(TILE).map_err(Error::Io)?;
    let master=bus.read(MASTER).map_err(Error::Io)?;
    let bank=bus.read(BANK).map_err(Error::Io)?;
    if tile!=0 || master!=0 || bank!=0{return Err(Error::Pending{tile,master,bank});}
    bus.write(ENABLE,1<<16).map_err(Error::Io)?;
    bus.write(MASK,!(1<<16)).map_err(Error::Io)?;
    bus.write(TILE,1<<31).map_err(Error::Io)?;
    bus.read(TILE).map_err(Error::Io)?;
    Ok(())
}
/// Drain exactly the expected RCS0 user interrupt, then restore delivery for this route.
/// A CPU IRQ count alone does not establish that the intended engine fired.
pub fn acknowledge<B:Bus>(bus:&mut B)->Result<u32,Error<B::Fault>>{
    bus.write(TILE,0).map_err(Error::Io)?;
    let tile=bus.read(TILE).map_err(Error::Io)?;
    let master=bus.read(MASTER).map_err(Error::Io)?;
    let bank=bus.read(BANK).map_err(Error::Io)?;
    if tile!=1 || master!=1 || bank!=1{return Err(Error::Pending{tile,master,bank});}
    // Validate the full render route before acknowledging either summary.
    bus.write(TILE,1).map_err(Error::Io)?;
    bus.write(MASTER,1).map_err(Error::Io)?;
    bus.write(SELECTOR,1).map_err(Error::Io)?;
    let start=bus.now_ns();let mut previous=start;
    for _ in 0..100_000 {
        let now=bus.now_ns();if now<previous{return Err(Error::Clock);}previous=now;
        if now-start>=100_000{return Err(Error::Timeout);}
        let identity=bus.read(IDENTITY).map_err(Error::Io)?;
        if identity&(1<<31)!=0 {
            // Engine class render=0, instance=0, user interrupt bit=0.
            if identity!=0x80000001{return Err(Error::Identity(identity));}
            bus.write(IDENTITY,1<<31).map_err(Error::Io)?;
            bus.write(BANK,1).map_err(Error::Io)?;
            bus.write(TILE,1<<31).map_err(Error::Io)?;
            bus.read(TILE).map_err(Error::Io)?;
            return Ok(identity);
        }
        bus.relax();
    }
    Err(Error::Timeout)
}
