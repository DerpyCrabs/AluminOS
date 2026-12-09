//! MTL/ARL single-pipe display power ownership, before CDCLK/PHY programming.
//! Intel MIT Linux v6.18 intel_display_power{,_well,_map}.c hardware sequence.
//! No Linux power-domain/refcount objects and no implicit destructor MMIO.
#![forbid(unsafe_code)]
use super::intel_guc_upload::Bus;

const DC: u32 = 0x45504;
const DC_MASK: u32 = (1 << 30) | 0xb;
const HANDSHAKE: u32 = 0x46408;
const REQUEST: u32 = 0x45404;
const FUSES: u32 = 0x42000;
const PW1: u32 = 1 << 1;
const PWA: u32 = 1 << 11;

#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    Readback { register:u32, expected:u32, observed:u32 }, Io(E), Unavailable(u32), Surface, Clock, Timeout { register:u32, value:u32 }, Active,
}

fn read<B:Bus>(bus:&mut B,register:u32)->Result<u32,Error<B::Fault>> {
    let value=bus.read(register).map_err(Error::Io)?;
    if value==u32::MAX {return Err(Error::Unavailable(register));}
    Ok(value)
}
fn update<B:Bus>(bus:&mut B,register:u32,clear:u32,set:u32)->Result<(),Error<B::Fault>> {
    let value=read(bus,register)?;
    bus.write(register,(value&!clear)|set).map_err(Error::Io)
}
fn wait<B:Bus>(bus:&mut B,register:u32,mask:u32,expected:u32)->Result<u32,Error<B::Fault>> {
    let start=bus.now_ns();let mut previous=start;let mut value=0;
    for _ in 0..100_000 {
        let now=bus.now_ns();if now<previous{return Err(Error::Clock);}previous=now;
        value=read(bus,register)?;
        if value&mask==expected {return Ok(value);}
        if now-start>=10_000_000 {break;}
        bus.relax();
    }
    Err(Error::Timeout{register,value})
}

fn set_dbuf_demand<B: Bus>(bus: &mut B, demand: u32) -> Result<(), Error<B::Fault>> {
    wait(bus, 0x45234, 1 << 31, 0)?;
    update(bus, 0x45230, 0x30, demand)?;
    update(bus, 0x45234, 0, 1 << 31)?;
    wait(bus, 0x45234, 1 << 31, 0)?;
    Ok(())
}

/// Owns only newly acquired DRIVER request bits. Firmware/KVM/other requesters
/// are never cleared. On partial initialization failure the caller must retain
/// the PCI owner; no request or MMIO read is proof of scanout DMA retirement.
#[derive(Debug)]
pub struct Power { added:u32 }

const DBUF_SLICES: [u32; 4] = [0x45008, 0x44fe8, 0x44300, 0x44304];

pub struct Dbuf {
    slices: [u32; 4],
    demand: u32,
    mbus: u32,
    allocation: u32,
    display30: bool,
}

impl Power {
    pub fn acquire<B:Bus>(bus:&mut B)->Result<Self,Error<B::Fault>> {
        let original=read(bus,REQUEST)?;
        // Disabling deep DC states restores their saved registers synchronously.
        // DMC may transiently restore an older value: require seven matching
        // observations, with bounded rewrites, before touching the PHY domain.
        let target=read(bus,DC)?&!DC_MASK;
        bus.write(DC,target).map_err(Error::Io)?;
        let mut stable=0;
        for _ in 0..100 {
            let value=read(bus,DC)?;
            if value==target {stable+=1;if stable==7 {break;}}
            else {stable=0;bus.write(DC,target).map_err(Error::Io)?;}
        }
        if stable!=7 {return Err(Error::Timeout{register:DC,value:read(bus,DC)?});}
        // PCH and PICA reset handshakes precede PG1 on MTL.
        update(bus,HANDSHAKE,0,(1<<4)|(1<<6))?;
        wait(bus,FUSES,1<<27,1<<27)?; // PG0 fuse distribution before PG1
        update(bus,REQUEST,0,PW1)?;
        wait(bus,REQUEST,1,1)?;
        wait(bus,FUSES,1<<26,1<<26)?;
        update(bus,DC,(1<<20)|(1<<21),0)?;
        update(bus,REQUEST,0,PWA)?;
        wait(bus,REQUEST,1<<10,1<<10)?;
        wait(bus,FUSES,1<<21,1<<21)?; // PW_A is PG6
        Ok(Self{added:(!original)&(PW1|PWA)})
    }

    pub fn program_pipe<B: Bus>(&self, bus: &mut B, pipe: super::intel_display_timing::Pipe, timings: super::intel_display_timing::Timings)
        -> Result<(), Error<B::Fault>> {
        if read(bus, 0x70008 + pipe.offset())? & 0xc0000000 != 0 {
            return Err(Error::Active);
        }
        for (register, expected) in timings.registers(pipe) {
            bus.write(register, expected).map_err(Error::Io)?;
            let observed = read(bus, register)?;
            if observed != expected {
                return Err(Error::Readback { register, expected, observed });
            }
        }
        Ok(())
    }

    /// Stage the retained linear surface with both the plane and pipe idle.
    pub fn stage_primary_surface<B: Bus>(&self, bus: &mut B, timings: super::intel_display_timing::Timings) -> Result<(), Error<B::Fault>> {
        use super::intel_display_timing::{SCANOUT_GGTT, SCANOUT_BYTES};
        if read(bus, 0x70008)? & 0xc0000000 != 0 || read(bus, 0x70180)? & (1 << 31) != 0 {
            return Err(Error::Active);
        }
        let (size, pitch) = timings.linear_plane(SCANOUT_BYTES).ok_or(Error::Surface)?;
        let line_time = timings.line_time().ok_or(Error::Clock)?;
        bus.write(0x45270, line_time).map_err(Error::Io)?;
        // Match i915 WM0 for this surface: one line, sixteen 512-byte blocks.
        bus.write(0x70240, (1 << 31) | (1 << 14) | 16).map_err(Error::Io)?;
        // Pipe A is the only client in its DBUF bank. Preserve reserved bits.
        let a_credit = if read(bus, 0x4438c)? >> 31 != 0 { 12 } else { 8 };
        update(bus, 0x7003c, 0x01ffdfef, 0x0103ca40 | a_credit)?;
        // PLANE_SURF contains a GGTT surface address, not a DPT root.
        update(bus, 0x7026c, 0, 1 << 19)?;
        wait(bus, 0x7026c, 1 << 19, 1 << 19)?;
        // Linear RGB with no plane LUT or input CSC.
        bus.write(0x701cc, 1 << 13).map_err(Error::Io)?;
        for (register, expected) in [(0x70188, pitch / 64), (0x7018c, 0),
            (0x70190, size), (0x701a4, 0), (0x7019c, SCANOUT_GGTT)] {
            bus.write(register, expected).map_err(Error::Io)?;
            let observed = read(bus, register)?;
            // PLANE_STRIDE only defines bits 11:0 on this display engine.
            let mask = if register == 0x70188 { 0xfff } else { u32::MAX };
            if observed & mask != expected { return Err(Error::Readback {register, expected, observed}); }
        }
        Ok(())
    }

    /// MTL can join both DBUF banks for one pipe, or address each 2048-block
    /// bank independently. Change topology only while all pipes are idle.
    pub fn stage_dbuf<B: Bus>(&self, bus: &mut B, dual_pipe: bool) -> Result<Dbuf, Error<B::Fault>> {
        self.stage_dbuf_for(bus, dual_pipe, false)
    }

    pub fn stage_dbuf_for<B: Bus>(&self, bus: &mut B, dual_pipe: bool, display30: bool) -> Result<Dbuf, Error<B::Fault>> {
        for pipe in 0..4 {
            if read(bus, 0x70008 + pipe * 0x1000)? & 0xc0000000 != 0 { return Err(Error::Active); }
        }
        let mut saved = Dbuf { slices: [0;4], demand: read(bus, 0x45230)? & 0x30,
            mbus: read(bus, 0x4438c)?, allocation: read(bus, 0x7027c)?, display30 };
        for (slot, register) in saved.slices.iter_mut().zip(DBUF_SLICES) {
            *slot = read(bus, register)?;
            if !matches!(*slot >> 30, 0 | 3) { return Err(Error::Active); }
        }
        // Display 30 (Xe3LPD) removed active-DBUF tracking from PMDEMAND; bits 7:4
        // of 0x45230 are XE3_PMDEMAND_PIPES_MASK, not DBUFS.
        if !display30 {
            set_dbuf_demand(bus, 0x30)?; // four slices saturate the two-bit count
        }
        for register in DBUF_SLICES {
            update(bus, register, 0xf80000, (8 << 19) | (1 << 31))?;
            wait(bus, register, 0xc0000000, 0xc0000000)?;
        }
        let mbus = if dual_pipe { 0x1c000000 } else { 0xdc000000 };
        let blocks = if dual_pipe { 2048 } else { 4096 };
        let plane = (blocks - 45 - 1) << 16;
        update(bus, 0x4438c, 0xdc000000, mbus)?;
        bus.write(0x7027c, plane).map_err(Error::Io)?;
        wait(bus, 0x7027c, 0x0fff0fff, plane)?;
        Ok(saved)
    }

    pub fn retire_dbuf<B: Bus>(&self, bus: &mut B, saved: Dbuf) -> Result<(), Error<B::Fault>> {
        if read(bus, 0x70008)? & 0xc0000000 != 0 || read(bus, 0x70180)? >> 31 != 0 {
            return Err(Error::Active);
        }
        bus.write(0x7027c, saved.allocation).map_err(Error::Io)?;
        bus.write(0x4438c, saved.mbus).map_err(Error::Io)?;
        for (register, value) in DBUF_SLICES.into_iter().zip(saved.slices).rev() {
            bus.write(register, value).map_err(Error::Io)?;
            wait(bus, register, 0xc0000000, value & 0xc0000000)?;
        }
        if saved.display30 {
            Ok(())
        } else {
            set_dbuf_demand(bus, saved.demand)
        }
    }

    /// Only valid after all dependent producers and scanout are retired.
    /// Hardware may keep a well on for another requester, so require our request
    /// to clear, not an impossible global power-off acknowledgment.
    pub fn release<B:Bus>(self,bus:&mut B)->Result<(),Error<B::Fault>> {
        if read(bus,0x70008)?&0xc0000000!=0 || read(bus,0x64100)?&(1<<31)!=0
            || read(bus,0x641e0)?&0xff000000!=0 {return Err(Error::Active);}
        for request in [PWA,PW1] {
            if self.added&request!=0 {
                update(bus,REQUEST,request,0)?;
                wait(bus,REQUEST,request,0)?;
            }
        }
        // Do not re-enable a firmware deep-state policy without its DMC owner.
        Ok(())
    }
}

/// Readout for bring-up. Never interpreted as proof of an active HDMI signal.
pub fn snapshot<B:Bus>(bus:&mut B)->Result<[(u32,u32);11],Error<B::Fault>> {
    let mut result=[(0,0);11];
    for (out,register) in result.iter_mut().zip([
        DC,REQUEST,FUSES,0x46000,0x46070,0x641e0,0x64100,0x70008,0x64104,0x51004,0x46008,
    ]) {*out=(register,read(bus,register)?);}
    Ok(result)
}

/// Start the MTL 172.8 MHz initialization point on the idle HDMI qualification
/// board (38.4 MHz reference, ratio 16, 9/16 squash). Return to the observed
/// bypass configuration before allowing the outer power lease to retire.
pub fn with_core_clock<B: Bus, T>(bus: &mut B, power: &Power,
    use_clock: impl FnOnce(&mut B, &Power) -> T) -> Result<(u32, T), Error<B::Fault>> {
    let clock=CoreClock::acquire(bus,power)?;
    let locked=clock.locked;
    let result=use_clock(bus,power);
    clock.restore(bus)?;
    Ok((locked,result))
}

pub struct CoreClock { original:u32, control:u32, squash:u32, locked:u32, display30:bool }

impl CoreClock {
    /// Unscaled RGB on display 14 consumes at most two pixels per CDCLK.
    /// These operating points share the existing 38.4 MHz reference and PLL ratio.
    pub fn waveform_for_pixel_clock(hz:u32)->Option<(u32,u32)> {
        [(172_800,0x8f00ad5a),(192_000,0x8f00b6b6),(307_200,0)]
            .into_iter().find(|(khz,_)| hz <= khz * 2000)
    }

    /// Xe3LPD (Display 30, 38.4 MHz reference) operating points from
    /// Linux `xe3lpd_cdclk_table` (ratio, cdclk kHz, squash register value).
    pub fn xe3lpd_point_for_pixel_clock(hz: u32) -> Option<(u32, u32, u32)> {
        [
            (16, 172_800, 0x8f00ad5a),
            (16, 192_000, 0x8f00b6b6),
            (16, 307_200, 0x8f00ffff),
            (19, 364_800, 0x8f00ffff),
            (25, 480_000, 0x8f00ffff),
            (36, 691_200, 0x8f00ffff),
        ]
        .into_iter()
        .find(|(_, khz, _)| hz <= khz * 2000)
    }

    pub fn configure_idle_pipe<B:Bus>(&self,bus:&mut B,hz:u32)->Result<(),Error<B::Fault>> {
        for pipe in 0..4 {
            if read(bus,0x70008+pipe*0x1000)? & 0xc0000000 != 0 {return Err(Error::Active);}
        }
        if self.display30 {
            const PLL: u32 = 0x46070;
            const CONTROL: u32 = 0x46000;
            const SQUASH: u32 = 0x46008;
            const ENABLE: u32 = 1 << 31;
            const LOCK: u32 = 1 << 30;
            const FREQ_REQ: u32 = 1 << 23;
            const FREQ_ACK: u32 = 1 << 22;
            const MDCLK_PLL: u32 = 1 << 25;
            let (ratio, _khz, waveform) = Self::xe3lpd_point_for_pixel_clock(hz).ok_or(Error::Clock)?;
            let current_ratio = read(bus, PLL)? & 0xff;
            if current_ratio != ratio {
                // Never crawl and squash simultaneously: unsquash to full 16/16 first.
                bus.write(SQUASH, 0x8f00ffff).map_err(Error::Io)?;
                wait(bus, SQUASH, u32::MAX, 0x8f00ffff)?;
                bus.write(PLL, ENABLE | ratio).map_err(Error::Io)?;
                bus.write(PLL, ENABLE | FREQ_REQ | ratio).map_err(Error::Io)?;
                wait(bus, PLL, LOCK | FREQ_ACK, LOCK | FREQ_ACK)?;
                bus.write(PLL, ENABLE | ratio).map_err(Error::Io)?;
                wait(bus, PLL, ENABLE | LOCK | 0xff, ENABLE | LOCK | ratio)?;
            }
            bus.write(SQUASH, waveform).map_err(Error::Io)?;
            bus.write(CONTROL, MDCLK_PLL).map_err(Error::Io)?;
            wait(bus, SQUASH, u32::MAX, waveform)?;
            wait(bus, CONTROL, MDCLK_PLL, MDCLK_PLL)?;
            return Ok(());
        }
        let (khz,waveform)=Self::waveform_for_pixel_clock(hz).ok_or(Error::Clock)?;
        let decimal=(khz-1000+250)/500;
        bus.write(0x46008,waveform).map_err(Error::Io)?;
        update(bus,0x46000,0x7ff,decimal)?;
        wait(bus,0x46008,u32::MAX,waveform)?;
        wait(bus,0x46000,0x7ff,decimal)?;
        Ok(())
    }

    pub fn acquire<B:Bus>(bus:&mut B, power:&Power)->Result<Self,Error<B::Fault>> {
        Self::acquire_for(bus, power, false)
    }

    pub fn acquire_for<B:Bus>(bus:&mut B, _power:&Power, display30: bool)->Result<Self,Error<B::Fault>> {
        const PLL: u32 = 0x46070;
        const CONTROL: u32 = 0x46000;
        const SQUASH: u32 = 0x46008;
        const ENABLE: u32 = 1 << 31;
        const LOCK: u32 = 1 << 30;
        const MDCLK_PLL: u32 = 1 << 25;
        let original = read(bus, PLL)?;
        let control = read(bus, CONTROL)?;
        let squash = read(bus, SQUASH)?;
        if read(bus, 0x51004)? >> 29 != 2 || original & !0xff != 0 {
            return Err(Error::Clock);
        }
        for pipe in 0..4 {
            if read(bus, 0x70008 + pipe * 0x1000)? & 0xc0000000 != 0 {
                return Err(Error::Active);
            }
        }
        if read(bus, 0x641e0)? & 0xff000000 != 0 { return Err(Error::Active); }
        let enabled = (|| {
            bus.write(SQUASH, 0).map_err(Error::Io)?;
            bus.write(PLL, 16).map_err(Error::Io)?;
            bus.write(PLL, ENABLE | 16).map_err(Error::Io)?;
            let locked = wait(bus, PLL, ENABLE | LOCK | 0xff, ENABLE | LOCK | 16)?;
            bus.write(SQUASH, 0x8f00ad5a).map_err(Error::Io)?;
            if display30 {
                bus.write(CONTROL, MDCLK_PLL).map_err(Error::Io)?;
                wait(bus, CONTROL, MDCLK_PLL, MDCLK_PLL)?;
            } else {
                bus.write(CONTROL, 0x380158).map_err(Error::Io)?;
                wait(bus, CONTROL, u32::MAX, 0x380158)?;
            }
            wait(bus, SQUASH, u32::MAX, 0x8f00ad5a)?;
            Ok(locked)
        })();
        match enabled {
            Ok(locked)=>Ok(Self{original,control,squash,locked,display30}),
            Err(error)=>{
                Self{original,control,squash,locked:0,display30}.restore(bus)?;
                Err(error)
            }
        }
    }

    pub fn restore<B:Bus>(self,bus:&mut B)->Result<(),Error<B::Fault>> {
        const PLL: u32 = 0x46070;
        const CONTROL: u32 = 0x46000;
        const SQUASH: u32 = 0x46008;
        const ENABLE: u32 = 1 << 31;
        const LOCK: u32 = 1 << 30;
        let Self{original,control,squash,display30,..}=self;
        if read(bus, 0x641e0)? & 0xff000000 != 0 { return Err(Error::Active); }
        if display30 {
            // Wa_13012396614: select CD2XCLK as MDCLK source before disabling CDCLK PLL.
            bus.write(CONTROL, 0).map_err(Error::Io)?;
            wait(bus, CONTROL, 1 << 25, 0)?;
        }
        bus.write(SQUASH, 0).map_err(Error::Io)?;
        update(bus, PLL, ENABLE, 0)?;
        wait(bus, PLL, ENABLE | LOCK, 0)?;
        bus.write(PLL, original).map_err(Error::Io)?;
        bus.write(SQUASH, squash).map_err(Error::Io)?;
        bus.write(CONTROL, control).map_err(Error::Io)?;
        wait(bus, PLL, u32::MAX, original)?;
        wait(bus, SQUASH, u32::MAX, squash)?;
        wait(bus, CONTROL, u32::MAX, control)?;
        Ok(())
    }
}
