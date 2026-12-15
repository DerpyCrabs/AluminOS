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
const DISPLAY_CTL:u32=0x44200;
const DISPLAY_ENABLE:u32=1<<31;
const PLANE1_DONE:u32=1<<3;
const ENABLE:u32=0x190030;
const MASK:u32=0x190090;
#[derive(Debug,PartialEq,Eq)]
pub enum Error<E>{Io(E),Clock,Timeout,Pending{tile:u32,master:u32,bank:u32},Identity(u32),Count}

/// Restore only the interrupt bits borrowed by a diagnostic. Other display
/// clients can change the remaining bits while the capture is in progress.
pub fn restore_bits<B: Bus>(bus: &mut B, register: u32, mask: u32, saved: u32) -> Result<(), B::Fault> {
    let current = bus.read(register)?;
    bus.write(register, (current & !mask) | (saved & mask))
}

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
#[cfg(test)]
pub fn acknowledge<B:Bus>(bus:&mut B)->Result<u32,Error<B::Fault>>{
    acknowledge_sources(bus, 0)?.render.ok_or(Error::Identity(0))
}

/// Sources consumed from one root-tile interrupt. A pipe completion only
/// requests a surface readback; it cannot retire an RCS submission.
#[derive(Debug, PartialEq, Eq)]
pub struct Sources {
    pub render: Option<u32>,
    pub flipped_pipes: u8,
}

/// Serialized on the device home. One MSI can report simultaneous sources.
pub struct Interrupts {
    observed_msi: u64,
    render_count: u64,
    pending_flips: u8,
    plane_routes: [Option<(u32,u32)>;4],
    display_enabled: Option<u32>,
    render_identity: Option<u32>,
}
impl Interrupts {
    pub fn new(observed_msi: u64) -> Self {
        Self { observed_msi, render_count: 0, pending_flips: 0, plane_routes: [None;4], display_enabled: None, render_identity: None }
    }
    pub fn owned_pipes(&self) -> u8 {
        self.plane_routes.iter().enumerate().fold(0, |bits,(pipe,route)| bits | (u8::from(route.is_some()) << pipe))
    }

    pub fn enable_plane<B:Bus>(&mut self, bus:&mut B, pipe:usize) -> Result<(),Error<B::Fault>> {
        let route = self.plane_routes.get_mut(pipe).ok_or(Error::Count)?;
        if route.is_some() {return Ok(());}
        let offset = 16 * pipe as u32;
        let mask = bus.read(0x44404 + offset).map_err(Error::Io)?;
        let enable = bus.read(0x4440c + offset).map_err(Error::Io)?;
        if self.display_enabled.is_none() {
            self.display_enabled = Some(bus.read(DISPLAY_CTL).map_err(Error::Io)? & DISPLAY_ENABLE);
        }
        *route = Some((mask, enable));
        bus.write(0x44408 + offset, PLANE1_DONE).map_err(Error::Io)?;
        bus.write(0x4440c + offset, enable | PLANE1_DONE).map_err(Error::Io)?;
        bus.write(0x44404 + offset, mask & !PLANE1_DONE).map_err(Error::Io)?;
        bus.write(DISPLAY_CTL, DISPLAY_ENABLE).map_err(Error::Io)
    }

    /// Re-verify plane flip-done routing after Display 30 DMC DC5/DC6 transitions,
    /// preserving the original saved mask/enable bits for teardown restore.
    pub fn ensure_plane_enabled<B:Bus>(&mut self, bus:&mut B, pipe:usize) -> Result<(),Error<B::Fault>> {
        if self.plane_routes.get(pipe).ok_or(Error::Count)?.is_none() {
            return self.enable_plane(bus, pipe);
        }
        let offset = 16 * pipe as u32;
        let enable = bus.read(0x4440c + offset).map_err(Error::Io)?;
        let mask = bus.read(0x44404 + offset).map_err(Error::Io)?;
        let ctl = bus.read(DISPLAY_CTL).map_err(Error::Io)?;
        if enable & PLANE1_DONE == 0 {
            bus.write(0x4440c + offset, enable | PLANE1_DONE).map_err(Error::Io)?;
        }
        if mask & PLANE1_DONE != 0 {
            bus.write(0x44404 + offset, mask & !PLANE1_DONE).map_err(Error::Io)?;
        }
        if ctl & DISPLAY_ENABLE == 0 {
            bus.write(DISPLAY_CTL, DISPLAY_ENABLE).map_err(Error::Io)?;
        }
        Ok(())
    }

    pub fn restore_planes<B:Bus>(&mut self, bus:&mut B) -> Result<(),Error<B::Fault>> {
        for (pipe,route) in self.plane_routes.iter_mut().enumerate() {
            let Some((mask,enable)) = *route else {continue};
            let offset = 16 * pipe as u32;
            restore_bits(bus,0x44404+offset,PLANE1_DONE,mask).map_err(Error::Io)?;
            restore_bits(bus,0x4440c+offset,PLANE1_DONE,enable).map_err(Error::Io)?;
            bus.write(0x44408+offset,PLANE1_DONE).map_err(Error::Io)?;
            *route = None;
        }
        if let Some(saved) = self.display_enabled {
            bus.write(DISPLAY_CTL,saved).map_err(Error::Io)?;
            self.display_enabled = None;
        }
        Ok(())
    }

    pub fn observed_msi(&self) -> u64 { self.observed_msi }
    pub fn service<B:Bus>(&mut self, bus:&mut B, msi:u64, pipes:u8) -> Result<u64,Error<B::Fault>> {
        if msi == self.observed_msi {return Ok(self.render_count);}
        if self.observed_msi.checked_add(1) != Some(msi) {return Err(Error::Count);}
        let sources = match acknowledge_sources(bus, pipes) {
            Ok(sources) => sources,
            // Because TILE bit 0 is acknowledged before reading MASTER/BANK,
            // a source that arrived right after TILE=1 and was already consumed
            // by that same pass can leave TILE bit 0 re-latched with MASTER=0
            // on the next edge. Re-arm TILE cleanly (TILE=1 was already written
            // before reading MASTER in this call) and advance observed_msi.
            Err(Error::Pending { tile: 1, master: 0, bank: 0 }) => {
                bus.write(TILE, 1 << 31).map_err(Error::Io)?;
                bus.read(TILE).map_err(Error::Io)?;
                Sources { render: None, flipped_pipes: 0 }
            }
            Err(error) => return Err(error),
        };
        self.pending_flips |= sources.flipped_pipes;
        self.observed_msi = msi;
        if let Some(identity) = sources.render {
            // Pipelined RCS streaming can retire multiple batches on the same
            // engine identity before a caller drains take_render(); coalesce
            // matching identities while still rejecting mismatched ones.
            if let Some(previous) = self.render_identity {
                if previous != identity { return Err(Error::Count); }
            }
            self.render_count = self.render_count.checked_add(1).ok_or(Error::Count)?;
            self.render_identity = Some(identity);
        }
        Ok(self.render_count)
    }
    /// Drain notifications for the caller’s pipes. SURFLIVE must still match the armed surface.
    pub fn take_flips(&mut self, owned: u8) -> u8 {
        let ready = self.pending_flips & owned;
        self.pending_flips &= !ready;
        ready
    }
    pub fn take_render(&mut self) -> Option<u32> { self.render_identity.take() }
}

pub fn acknowledge_sources<B:Bus>(bus:&mut B, owned_pipes:u8)->Result<Sources,Error<B::Fault>> {
    // Four pipe IRQ banks precede the port bank at 0x44440. Higher
    // summary bits identify other display sources, never additional pipes.
    const PIPE_COUNT: u32 = 4;
    const PIPE_MASK: u32 = (1 << PIPE_COUNT) - 1;
    const DISPLAY: u32 = 1 << 16;

    bus.write(TILE,0).map_err(Error::Io)?;
    let tile=bus.read(TILE).map_err(Error::Io)?;
    if tile != 1 {
        let master=bus.read(MASTER).map_err(Error::Io)?;
        return Err(Error::Pending{tile,master,bank:0});
    }
    // Acknowledge TILE bit 0 BEFORE reading MASTER (matching Linux
    // dg1_irq_handler). Any new render or display interrupt arriving after this
    // write re-latches TILE bit 0 and fires a fresh MSI when TILE bit 31 is
    // re-enabled below.
    bus.write(TILE,1).map_err(Error::Io)?;
    let master=bus.read(MASTER).map_err(Error::Io)?;
    let render = master & 1 != 0;
    let display = master & DISPLAY != 0;
    let allowed = 1 | if owned_pipes != 0 { DISPLAY } else { 0 };
    if master == 0 || master & !allowed != 0 {
        return Err(Error::Pending{tile,master,bank:0});
    }
    let mut flipped_pipes = 0;
    if display {
        let summary = bus.read(DISPLAY_CTL).map_err(Error::Io)? & !(1 << 31);
        let pipes = (summary >> 16) & PIPE_MASK;
        if pipes == 0 || summary != pipes << 16 || pipes & !u32::from(owned_pipes) != 0 {
            return Err(Error::Pending{tile,master,bank:0});
        }
        for pipe in 0..PIPE_COUNT {
            if pipes & (1 << pipe) == 0 {continue;}
            let reg = 0x44408 + 16 * pipe;
            let bits = bus.read(reg).map_err(Error::Io)?;
            if bits & PLANE1_DONE == 0 {return Err(Error::Identity(bits));}
            flipped_pipes |= 1 << pipe;
        }
    }
    // Only read GEN11_GT_INTR_DW(0) (`BANK`) when `MASTER` reports Bank 0:
    // hardware locks DW(0) upon reading a non-zero value until it is written
    // back. Reading `BANK` on a display-only MSI would lock and wedge future
    // RCS interrupts if RCS completed between `read(MASTER)` and `read(BANK)`.
    let identity = if render {
        let bank=bus.read(BANK).map_err(Error::Io)?;
        if bank != 1 {
            return Err(Error::Pending{tile,master,bank});
        }
        Some(render_identity(bus)?)
    } else {
        None
    };
    // Acknowledge MASTER before clearing leaf sources (`DISPLAY` pipe IIR,
    // `IDENTITY`, and `BANK`) so any interrupt that re-asserts once a leaf is
    // unlocked re-latches MASTER and TILE instead of being cleared by a late
    // `MASTER` write.
    bus.write(MASTER,master).map_err(Error::Io)?;
    if display {
        bus.write(DISPLAY_CTL,0).map_err(Error::Io)?;
        for pipe in 0..PIPE_COUNT {
            if flipped_pipes & (1 << pipe) != 0 {
                bus.write(0x44408 + 16 * pipe,PLANE1_DONE).map_err(Error::Io)?;
            }
        }
        bus.write(DISPLAY_CTL,1<<31).map_err(Error::Io)?;
    }
    if render {
        bus.write(IDENTITY,1<<31).map_err(Error::Io)?;
        bus.write(BANK,1).map_err(Error::Io)?;
    }
    bus.write(TILE,1<<31).map_err(Error::Io)?;
    bus.read(TILE).map_err(Error::Io)?;
    Ok(Sources{render:identity,flipped_pipes})
}

fn render_identity<B:Bus>(bus:&mut B)->Result<u32,Error<B::Fault>> {
    bus.write(SELECTOR,1).map_err(Error::Io)?;
    let start=bus.now_ns();let mut previous=start;
    for _ in 0..100_000 {
        let identity=bus.read(IDENTITY).map_err(Error::Io)?;
        if identity&(1<<31)!=0 {
            // Engine class render=0, instance=0, user interrupt bit=0.
            if identity!=0x80000001{return Err(Error::Identity(identity));}
            return Ok(identity);
        }
        let now=bus.now_ns();if now<previous{return Err(Error::Clock);}previous=now;
        if now-start>=10_000_000{return Err(Error::Timeout);}
        bus.relax();
    }
    Err(Error::Timeout)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeBus {
        times: &'static [u64],
        time_idx: usize,
        identity: u32,
    }
    impl Bus for FakeBus {
        type Fault = ();
        fn read(&mut self, reg: u32) -> Result<u32, ()> {
            Ok(if reg == IDENTITY { self.identity } else { 0 })
        }
        fn write(&mut self, _reg: u32, _value: u32) -> Result<(), ()> { Ok(()) }
        fn publish(&mut self) {}
        fn now_ns(&mut self) -> u64 {
            let t = self.times[self.time_idx.min(self.times.len() - 1)];
            self.time_idx += 1;
            t
        }
        fn relax(&mut self) {}
    }

    #[test]
    fn render_identity_checks_register_before_timeout_after_preemption() {
        let mut bus = FakeBus { times: &[1_000, 50_000_000], time_idx: 0, identity: 0x80000001 };
        assert_eq!(render_identity(&mut bus), Ok(0x80000001));
    }
}
