//! Display version 14 Type-C AUX transport. The display owner supplies the
//! board's VBT port and AUX identifiers separately (routing can differ).
use super::intel_guc_upload::Bus;

const BUSY: u32 = 1 << 31;
const DONE: u32 = 1 << 30;
const TIMEOUT: u32 = 1 << 28;
const RECEIVE_ERROR: u32 = 1 << 25;
const POWER: u32 = 1 << 19;


#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> { Io(E), Unavailable, Busy, Size, Status(u32), Timeout }

#[derive(Clone, Copy)]
pub struct Port { index: u32, aux: u32, legacy: bool, edp: bool, display30: bool, lane_reversal: bool }

const PP_STATUS: u32 = 0xc7200;
const PP_CONTROL: u32 = 0xc7204;
const PP_ON: u32 = 1 << 31;
const PP_SEQUENCE_MASK: u32 = 3 << 28;
const PANEL_POWER_ON: u32 = 1 << 0;
const PANEL_POWER_RESET: u32 = 1 << 1;
const EDP_BLC_ENABLE: u32 = 1 << 2;

impl Port {
    const fn base(self) -> u32 {
        if self.edp { 0x16fa00 } else { 0x16f200 + self.index * 0x200 }
    }
    const fn aux_ctl(self) -> u32 {
        if self.edp { 0x16fa10 } else { 0x16f210 + self.aux * 0x200 }
    }
    const fn ddi_buf_ctl(self) -> u32 {
        if self.edp { 0x64000 } else { 0x64300 + self.index * 0x100 }
    }
    const fn d2d_reg(self) -> u32 {
        if self.display30 { self.ddi_buf_ctl() } else { self.base() }
    }
    const fn trans_clk_sel(self) -> u32 {
        if self.edp { 1 << 28 } else { (6 + self.index) << 28 }
    }
    const fn trans_ddi_select(self) -> u32 {
        if self.edp { 1 << 27 } else { (4 + self.index) << 27 }
    }
    const fn clock_ctl_clear_mask(self) -> u32 {
        if self.display30 { 0x1f503 } else { 0xf503 }
    }
    const fn clock_ctl_disable_mask(self) -> u32 {
        if self.display30 { 0x1f503 } else { 0xf503 }
    }
    const fn reversal_bit(self) -> u32 {
        if self.lane_reversal { 1 << 16 } else { 0 }
    }
    const fn pclk_ref_req(self) -> u32 {
        if self.lane_reversal { 1 << 25 } else { 1 << 29 }
    }
    const fn pclk_ref_ack(self) -> u32 {
        if self.lane_reversal { 1 << 24 } else { 1 << 28 }
    }
    const fn pclk_pll_req(self) -> u32 {
        if self.lane_reversal { 1 << 27 } else { 1 << 31 }
    }
    const fn pclk_pll_ack(self) -> u32 {
        if self.lane_reversal { 1 << 26 } else { 1 << 30 }
    }
    pub const fn with_lane_reversal(mut self, lane_reversal: bool) -> Self {
        self.lane_reversal = lane_reversal;
        self
    }
}

/// Ownership acquired for one physical DP connection. Keep this with the
/// scanout until its planes and link have stopped, then release in reverse order.
#[must_use]
pub struct Connection {
    port: Port,
    pub caps: [u8; 16],
    edp_link_rates: [u16; 8],
    max_lanes: u8,
    aux_power: bool,
    phy_owned: bool,
    port_power: bool,
    power_requests: u32,
    clock_owned: bool,
    stream_requested: bool,
    stream_running: bool,
    vrr_guardband: Option<u32>,
    plane_armed: bool,
    scaler_active: bool,
    panel_replay_active: bool,
    panel_replay_paused: bool,
    cursor_state: Option<(i32, i32, bool)>,
    surface_format: Option<(super::intel_c10_bus::PlaneLayout,u32,bool,super::intel_c10_bus::PlaneSurface)>,
    transport: Option<super::intel_display_timing::Pipe>,
}

impl Connection {
    pub fn pipe(&self)->Option<super::intel_display_timing::Pipe> {self.transport}
    pub fn stream_running(&self) -> bool { self.stream_running }

    pub fn link(&self) -> Option<aluminos_display::displayport::Link> {
        let lanes = self.caps[2] & 0x1f;
        if !matches!(lanes, 1 | 2 | 4) { return None; }
        aluminos_display::displayport::Link::from_dpcd(self.caps[1], lanes.min(self.max_lanes))
    }

    pub fn release<B: Bus>(&mut self, bus: &mut B) -> Result<(), Error<B::Fault>> {
        if self.clock_owned || self.power_requests != 0 { return Err(Error::Busy); }
        let aux = self.port.aux_ctl();
        let port = self.port.base();
        for (owned, reg, mask) in [
            (&mut self.aux_power, aux, POWER),
            (&mut self.phy_owned, port, 1 << 6),
            (&mut self.port_power, port, 1 << 5),
        ] {
            if *owned {
                let current = bus.read(reg).map_err(Error::Io)?;
                if current == u32::MAX { return Err(Error::Unavailable); }
                if reg == aux && current & BUSY != 0 { return Err(Error::Busy); }
                bus.write(reg, current & !mask).map_err(Error::Io)?;
                *owned = false;
            }
        }
        Ok(())
    }
}

impl Port {
    #[allow(dead_code, reason = "Shorthand exercised by host display tests")]
    pub fn from_vbt(dvo: u8, aux: u8, legacy: bool) -> Option<Self> {
        Self::from_vbt_for(dvo, aux, legacy, false)
    }

    pub fn from_vbt_for(dvo: u8, aux: u8, legacy: bool, display30: bool) -> Option<Self> {
        if display30 && dvo == 10 && aux == 0x40 {
            return Some(Self { index: 4, aux: 4, legacy: false, edp: true, display30: true, lane_reversal: false });
        }
        let index = match dvo { 13 => 0, 15 => 1, 17 => 2, 19 => 3, _ => return None };
        let aux = match aux { 0x60 => 0, 0x70 => 1, 0x80 => 2, 0x90 => 3, _ => return None };
        Some(Self { index, aux, legacy, edp: false, display30, lane_reversal: false })
    }

    fn wait<B: Bus>(bus: &mut B, mut complete: impl FnMut(&mut B) -> Result<bool, Error<B::Fault>>, ns:u64)
        -> Result<(), Error<B::Fault>> {
        let start = bus.now_ns();
        for _ in 0..1_000_000 {
            if complete(bus)? { return Ok(()); }
            if bus.now_ns().wrapping_sub(start) >= ns { break; }
            bus.relax();
        }
        Err(Error::Timeout)
    }

    fn delay_ns<B: Bus>(bus: &mut B, ns: u64) -> Result<(), Error<B::Fault>> {
        let start = bus.now_ns();
        let mut last = start;
        let mut stagnant = 0u32;
        while bus.now_ns().wrapping_sub(start) < ns {
            bus.relax();
            let now = bus.now_ns();
            if now == last {
                stagnant += 1;
                if stagnant >= 1_000_000 {
                    return Err(Error::Timeout);
                }
            } else {
                last = now;
                stagnant = 0;
            }
        }
        Ok(())
    }

    pub fn with_sink<B: Bus, T>(self, bus: &mut B,
        operation: impl FnOnce(&mut B, &Connection) -> Result<T,Error<B::Fault>>)
        -> Result<Option<T>, Error<B::Fault>> {
        let Some(mut connection) = self.connect(bus)? else { return Ok(None); };
        let result = operation(bus, &connection);
        connection.release(bus)?;
        result.map(Some)
    }

    pub fn connect<B: Bus>(self, bus: &mut B) -> Result<Option<Connection>, Error<B::Fault>> {
        let mut connection = Connection {
            port: self, caps: [0;16], edp_link_rates: [0;8], max_lanes: 0, aux_power: false, phy_owned: false, port_power: false, power_requests: 0, clock_owned: false, stream_requested: false, stream_running: false, vrr_guardband: None, plane_armed: false, scaler_active: false, panel_replay_active: false, panel_replay_paused: false, cursor_state: None, surface_format: None, transport: None,
        };
        let aux = self.aux_ctl();
        if self.edp {
            let pp_status = bus.read(PP_STATUS).map_err(Error::Io)?;
            if pp_status == u32::MAX { return Err(Error::Unavailable); }
            let just_powered = pp_status & PP_ON == 0;
            if just_powered {
                let pp_ctrl = bus.read(PP_CONTROL).map_err(Error::Io)?;
                if pp_ctrl == u32::MAX { return Err(Error::Unavailable); }
                // Power on panel VDD/reset while keeping backlight strictly OFF
                // until link training and 5-nit OLED clamping succeed.
                let next = (pp_ctrl & !EDP_BLC_ENABLE) | PANEL_POWER_ON | PANEL_POWER_RESET;
                bus.write(PP_CONTROL, next).map_err(Error::Io)?;
                Self::wait(bus, |bus| {
                    let s = bus.read(PP_STATUS).map_err(Error::Io)?;
                    if s == u32::MAX { return Err(Error::Unavailable); }
                    Ok(s & PP_ON != 0 && s & PP_SEQUENCE_MASK == 0)
                }, 1_000_000_000)?;
                // OLED TCON needs T3 settle time after VDD rises before answering AUX.
                Self::delay_ns(bus, 150_000_000)?;
            }
            connection.max_lanes = 4;
            let result = (|| {
                let ctl = bus.read(aux).map_err(Error::Io)?;
                if ctl == u32::MAX || ctl & BUSY != 0 { return Err(Error::Unavailable); }
                if ctl & POWER == 0 {
                    bus.write(aux, ctl | POWER).map_err(Error::Io)?;
                    connection.aux_power = true;
                    Self::delay_ns(bus, 600_000)?;
                }
                let mut caps = [0;16];
                let mut edp_rates = [0u16; 8];
                use aluminos_display::displayport::{read_dpcd, ReadError};
                for _ in 0..30 {
                    match read_dpcd(0, &mut caps, |tx, rx| self.exchange(bus, tx, rx)) {
                        Ok(()) => {
                            // DP 1.4+: Extended Receiver Caps at 0x2200 supersede 0x0000
                            // when DPCD[0x000E] bit 7 is set (required on eDP 1.4+ panels
                            // whose base DPCD[0x0001] MAX_LINK_RATE is 0x00).
                            if caps[0] >= 0x12 && caps[14] & 0x80 != 0 {
                                let mut ext = [0u8; 16];
                                for _ in 0..7 {
                                    match read_dpcd(0x2200, &mut ext, |tx, rx| self.exchange(bus, tx, rx)) {
                                        Ok(()) => {
                                            if ext[0] >= caps[0] && ext[1] != 0 {
                                                caps = ext;
                                            }
                                            break;
                                        }
                                        Err(ReadError::Defer) => {
                                            Self::delay_ns(bus, 400_000)?;
                                        }
                                        Err(_) => break,
                                    }
                                }
                            }
                            let mut raw_rates = [0u8; 16];
                            if read_dpcd(0x10, &mut raw_rates, |tx, rx| self.exchange(bus, tx, rx)).is_ok() {
                                for (dst, pair) in edp_rates.iter_mut().zip(raw_rates.chunks_exact(2)) {
                                    *dst = u16::from_le_bytes([pair[0], pair[1]]);
                                }
                            }
                            // Immediately clamp eDP OLED luminance to safe minimum (5 nits)
                            // now that TCON AUX is live, before any backlight activation.
                            self.clamp_oled_backlight(bus, false);
                            return Ok(Some((caps, edp_rates)));
                        }
                        Err(ReadError::Defer) => {
                            Self::delay_ns(bus, 400_000)?;
                        }
                        Err(ReadError::Transport(Error::Status(s))) if s & (TIMEOUT | RECEIVE_ERROR) != 0 => {
                            Self::delay_ns(bus, 10_000_000)?;
                        }
                        Err(ReadError::Transport(e)) => return Err(e),
                        Err(_) => return Err(Error::Unavailable),
                    }
                }
                Err(Error::Timeout)
            })();
            return match result {
                Ok(Some((caps, edp_rates))) => {
                    connection.caps = caps;
                    connection.edp_link_rates = edp_rates;
                    Ok(Some(connection))
                }
                other => { connection.release(bus)?; other.map(|_| None) }
            };
        }
        if self.legacy {
            let ctl=bus.read(0xc4034).map_err(Error::Io)?;
            if ctl==u32::MAX {return Err(Error::Unavailable);}
            let enable=8 << (4*self.index);
            if ctl & enable==0 {
                // Preserve enables on other ports without acknowledging short/long pulses.
                bus.write(0xc4034,(ctl & !0x3333)|enable).map_err(Error::Io)?;
                bus.read(0xc4034).map_err(Error::Io)?;
            }
        }
        // VBT describes the available wiring. The live HPD source determines
        // whether the current connection uses fixed wiring or DP Alt Mode.
        let pica = bus.read(0x16fe50).map_err(Error::Io)?;
        if pica == u32::MAX { return Err(Error::Unavailable); }
        let alt_hpd = 1 << (16 + self.index);
        let (status, hpd, fixed) = if pica & alt_hpd != 0 {
            (0x16fe50, alt_hpd, false)
        } else if self.legacy {
            let pch = bus.read(0xc4000).map_err(Error::Io)?;
            if pch == u32::MAX { return Err(Error::Unavailable); }
            let legacy_hpd = 1 << (24 + self.index);
            if pch & legacy_hpd == 0 { return Ok(None); }
            (0xc4000, legacy_hpd, true)
        } else {
            return Ok(None);
        };
        let port = self.base();
        let original = bus.read(port).map_err(Error::Io)?;
        if original == u32::MAX { return Err(Error::Unavailable); }
        let power_up = original & (1 << 5) == 0;
        if power_up {
            bus.write(port, original | (1 << 5)).map_err(Error::Io)?;
            connection.port_power = true;
        }
        let result = (|| {
            Self::wait(bus, |bus| {
                let ready = bus.read(0x161500 + self.index * 4).map_err(Error::Io)?;
                let buffer = bus.read(port).map_err(Error::Io)?;
                if ready == u32::MAX || buffer == u32::MAX { return Err(Error::Unavailable); }
                Ok(ready & 4 != 0 && buffer & (1 << 4) != 0)
            }, 500_000_000)?;
            let buffer = bus.read(port).map_err(Error::Io)?;
            if buffer & (1 << 6) == 0 {
                bus.write(port, buffer | (1 << 6)).map_err(Error::Io)?;
                connection.phy_owned = true;
            }
            let live = bus.read(status).map_err(Error::Io)?;
            if live == u32::MAX { return Err(Error::Unavailable); }
            if live & hpd == 0 { return Ok(None); }
            // MTL has two Type-C ports per modular FIA. Only pins C/E
            // dedicate all four lanes to DP. Pin D shares the cable with USB.
            connection.max_lanes = if fixed { 4 } else {
            let fia = [0x163880, 0x16e880][(self.index / 2) as usize];
            let pins = bus.read(fia).map_err(Error::Io)?;
            if pins == u32::MAX { return Err(Error::Unavailable); }
            match (pins >> (4 * (self.index % 2))) & 15 {
                3 | 5 => 4,
                4 => 2,
                _ => return Err(Error::Unavailable),
            }
            };
            let ctl = bus.read(aux).map_err(Error::Io)?;
            if ctl == u32::MAX || ctl & BUSY != 0 { return Err(Error::Unavailable); }
            if ctl & POWER == 0 {
                bus.write(aux, ctl | POWER).map_err(Error::Io)?;
                connection.aux_power = true;
                // MTL AUX power status does not indicate completion of power-up.
                let start = bus.now_ns();
                Self::wait(bus, |bus| Ok(bus.now_ns().wrapping_sub(start) >= 600_000), 2_000_000)?;
            }
            let mut caps = [0;16];
            use aluminos_display::displayport::{read_dpcd, ReadError};
            for _ in 0..7 {
                match read_dpcd(0, &mut caps, |tx, rx| self.exchange(bus, tx, rx)) {
                    Ok(()) => return Ok(Some(caps)),
                    Err(ReadError::Defer) => {
                        let start = bus.now_ns();
                        Self::wait(bus, |bus| Ok(bus.now_ns().wrapping_sub(start) >= 400_000), 2_000_000)?;
                    }
                    Err(ReadError::Transport(e)) => return Err(e),
                    Err(_) => return Err(Error::Unavailable),
                }
            }
            Err(Error::Timeout)
        })();
        match result {
            Ok(Some(caps)) => { connection.caps = caps; Ok(Some(connection)) }
            other => { connection.release(bus)?; other.map(|_| None) }
        }
    }

    fn clamp_oled_backlight<B: Bus>(self, bus: &mut B, enable_display: bool) {
        use aluminos_display::displayport::{
            BacklightProtocol, DEFAULT_OLED_NITS, EdpBacklightCaps, OLED_MAX_NITS, read_dpcd,
            read_edp_luminance_millinits, write_dpcd, write_edp_luminance_millinits,
        };
        let mut raw = [0u8; 4];
        if read_dpcd(0x700, &mut raw, |tx, rx| self.exchange(bus, tx, rx)).is_err() {
            return;
        }
        let Some(caps) = EdpBacklightCaps::parse(raw) else { return; };
        if caps.protocol() != Some(BacklightProtocol::LuminanceMillinits) {
            return;
        }
        #[cfg(not(test))]
        let target_millinits = if super::intel_backlight::is_available() {
            super::intel_backlight::current_nits().saturating_mul(1000)
        } else {
            match read_edp_luminance_millinits(|tx, rx| self.exchange(bus, tx, rx)) {
                Ok(prev) if (5_000..=OLED_MAX_NITS * 1000).contains(&prev) => prev,
                _ => DEFAULT_OLED_NITS.saturating_mul(1000),
            }
        };
        #[cfg(test)]
        let target_millinits = DEFAULT_OLED_NITS.saturating_mul(1000);
        if let Ok(_applied) = write_edp_luminance_millinits(target_millinits, |tx, rx| self.exchange(bus, tx, rx)) {
            // Host AUX tests exercise the wire transaction without the kernel UI.
            #[cfg(not(test))]
            super::intel_backlight::mark_available(_applied / 1000);
        }
        // Only toggle DPCD 0x720 bit 0 when the panel advertises AUX enable cap;
        // PIN-enable panels (e.g. ThinkPad OLED general_cap1=0x9b) enable via PP_CONTROL.
        if enable_display && caps.general_cap1 & 0x04 != 0 {
            let mut ctl = [0u8; 1];
            if read_dpcd(0x720, &mut ctl, |tx, rx| self.exchange(bus, tx, rx)).is_ok() {
                let _ = write_dpcd(0x720, &[ctl[0] | 0x01], |tx, rx| self.exchange(bus, tx, rx));
            }
        }
    }

    /// E-DDC segment/offset writes followed by 16-byte I2C-over-AUX reads.
    /// Finish even an interrupted MOT sequence with an address-only STOP.
    pub fn edid_block<B: Bus>(self,bus:&mut B,block:u8)->Result<[u8;128], Error<B::Fault>> {
        if block >= 16 { return Err(Error::Size); }
        let mut bytes = [0;128];
        let result = (|| {
            if block >= 2 {
                // Keep MOT=1 across the E-DDC segment pointer write so the sink
                // retains the segment through the subsequent offset write and reads.
                self.i2c(bus, &[0x40,0,0x30,0,block/2], &mut [])?;
            }
            self.i2c(bus, &[0x40,0,0x50,0,(block%2)*128], &mut [])?;
            for chunk in bytes.chunks_exact_mut(16) {
                self.i2c(bus, &[0x50,0,0x50,15], chunk)?;
            }
            Ok(())
        })();
        let stop = self.i2c(bus, &[0x10,0,0x50], &mut []);
        result?;
        stop?;
        Ok(bytes)
    }

    fn i2c<B:Bus>(self,bus:&mut B,request:&[u8],out:&mut [u8])->Result<(),Error<B::Fault>> {
        let mut reply = [0;17];
        for _ in 0..7 {
            let n = self.exchange(bus,request,&mut reply[..1+out.len()])?;
            match reply[0] >> 4 {
                0 if n == out.len()+1 => {
                    out.copy_from_slice(&reply[1..n]);
                    return Ok(());
                }
                2 | 8 => {
                    let start = bus.now_ns();
                    Self::wait(bus, |bus| Ok(bus.now_ns().wrapping_sub(start) >= 400_000), 2_000_000)?;
                }
                _ => return Err(Error::Status(u32::from(reply[0]))),
            }
        }
        Err(Error::Timeout)
    }

    /// One AUX message with an already powered, owned DP-alt or eDP PHY.
    pub fn exchange<B: Bus>(self, bus: &mut B, send: &[u8], recv: &mut [u8])
        -> Result<usize, Error<B::Fault>> {
        if !(1..=20).contains(&send.len()) || !(1..=20).contains(&recv.len()) { return Err(Error::Size); }
        let ctl = self.aux_ctl();
        let before = bus.read(ctl).map_err(Error::Io)?;
        if before == u32::MAX || before & POWER == 0 { return Err(Error::Unavailable); }
        if before & BUSY != 0 { return Err(Error::Busy); }
        for (i, chunk) in send.chunks(4).enumerate() {
            let mut word = [0; 4];
            word[..chunk.len()].copy_from_slice(chunk);
            bus.write(ctl + 4 + 4*i as u32, u32::from_be_bytes(word)).map_err(Error::Io)?;
        }
        let clear = DONE | TIMEOUT | RECEIVE_ERROR;
        bus.write(ctl, BUSY | clear | POWER | (3 << 26) | ((send.len() as u32) << 20)
            | (17 << 5) | 31).map_err(Error::Io)?;
        let start = bus.now_ns();
        for _ in 0..100_000 {
            let status = bus.read(ctl).map_err(Error::Io)?;
            if status == u32::MAX { return Err(Error::Unavailable); }
            if status & BUSY == 0 {
                bus.write(ctl, status | clear).map_err(Error::Io)?;
                if status & clear != DONE { return Err(Error::Status(status)); }
                let n = ((status >> 20) & 31) as usize;
                if n == 0 || n > recv.len() { return Err(Error::Size); }
                for (i, chunk) in recv[..n].chunks_mut(4).enumerate() {
                    let word = bus.read(ctl + 4 + 4*i as u32).map_err(Error::Io)?.to_be_bytes();
                    chunk.copy_from_slice(&word[..chunk.len()]);
                }
                return Ok(n);
            }
            if bus.now_ns().wrapping_sub(start) >= 10_000_000 { break; }
            bus.relax();
        }
        Err(Error::Timeout)
    }
}

/// Borrowed while the active display owner holds the four-lane C20 PHY and
/// the enabled SST transport. The transcoder and AUX can have different indices.
pub struct Training<'a, B> {
    pub connection: &'a Connection,
    pub bus: &'a mut B,
    pub pipe: super::intel_display_timing::Pipe,
}

#[derive(Debug)]
pub enum TrainFault<E> {
    Aux(Error<E>),
    Phy(super::intel_c10_bus::Error<E>),
    Reply(aluminos_display::displayport::ReadError<Error<E>>),
    Configuration,
}

impl<B: Bus> Training<'_, B> {
    fn native<T>(&mut self, mut request: impl FnMut(Port, &mut B)
        -> Result<T, aluminos_display::displayport::ReadError<Error<B::Fault>>>)
        -> Result<T, TrainFault<B::Fault>> {
        for _ in 0..7 {
            match request(self.connection.port, self.bus) {
                Ok(v) => return Ok(v),
                Err(aluminos_display::displayport::ReadError::Defer) => self.wait_us(400)?,
                Err(e) => return Err(TrainFault::Reply(e)),
            }
        }
        Err(TrainFault::Aux(Error::Timeout))
    }

    fn write(&mut self, addr: u32, data: &[u8]) -> Result<(), TrainFault<B::Fault>> {
        self.native(|port,bus| aluminos_display::displayport::write_dpcd(addr, data,
            |tx,rx| port.exchange(bus,tx,rx)))
    }

    fn wait_us(&mut self, us: u32) -> Result<(), TrainFault<B::Fault>> {
        let start = self.bus.now_ns();
        let ns = u64::from(us) * 1000;
        Port::wait(self.bus, |bus| Ok(bus.now_ns().saturating_sub(start) >= ns), ns + 1_000_000)
            .map_err(TrainFault::Aux)
    }
}

impl<B: Bus> aluminos_display::displayport::TrainingPort for Training<'_, B> {
    type Error = TrainFault<B::Fault>;

    fn configure(&mut self, rate: u8, lanes: u8, enhanced: bool) -> Result<(), Self::Error> {
        if lanes != 4 || self.connection.max_lanes < lanes { return Err(TrainFault::Configuration); }
        let downspread = if self.connection.port.display30 && self.connection.port.edp { 0x80 } else { 0 };
        self.write(0x107, &[downspread, 1])?; // VRR MSA ignore on Display 30 eDP, ANSI 8b/10b link coding.
        if self.connection.port.edp {
            let target_200khz = u16::from(rate).saturating_mul(1350);
            if let Some(index) = self.connection.edp_link_rates.iter().position(|&r| r == target_200khz) {
                self.write(0x115, &[index as u8])?;
            }
        }
        self.write(0x100, &[rate, lanes | (u8::from(enhanced) << 7)])
    }

    fn pattern(&mut self, pattern: u8) -> Result<(), Self::Error> {
        let hw = match pattern {
            0 => 3, 1 => 0, 2 => 1, 3 => 4, 7 => 5, _ => return Err(TrainFault::Configuration),
        };
        let reg = 0x60540 + self.pipe.offset();
        let ctl = self.bus.read(reg).map_err(|e| TrainFault::Aux(Error::Io(e)))?;
        if ctl == u32::MAX || ctl >> 31 == 0 { return Err(TrainFault::Configuration); }
        self.bus.write(reg, (ctl & !(7 << 8)) | (hw << 8))
            .map_err(|e| TrainFault::Aux(Error::Io(e)))?;
        let disable_scrambling = matches!(pattern, 1..=3);
        self.write(0x102, &[pattern | (u8::from(disable_scrambling) << 5)])
    }

    fn levels(&mut self, swing: u8, emphasis: u8, lanes: u8) -> Result<(), Self::Error> {
        if lanes != 4 || self.connection.max_lanes < lanes { return Err(TrainFault::Configuration); }
        let reg = self.connection.port.base() + 0x40;
        let mut bus = super::intel_c10_bus::MessageBus::new_for(self.bus, reg, self.connection.port.display30);
        if self.connection.port.edp {
            super::intel_c10_bus::set_four_lane_c10_edp_levels(&mut bus, swing, emphasis).map_err(TrainFault::Phy)?;
        } else {
            super::intel_c20::set_four_lane_levels(&mut bus, swing, emphasis).map_err(TrainFault::Phy)?;
        }
        let setting = swing | (emphasis << 3) | (u8::from(swing == 3 - emphasis) << 2)
            | (u8::from(emphasis == 3) << 5);
        self.write(0x103, &[setting; 4])
    }

    fn delay_us(&mut self, us: u32) -> Result<(), Self::Error> { self.wait_us(us) }

    fn status(&mut self) -> Result<[u8;6], Self::Error> {
        let mut status = [0;6];
        self.native(|port,bus| aluminos_display::displayport::read_dpcd(0x202, &mut status,
            |tx,rx| port.exchange(bus,tx,rx)))?;
        Ok(status)
    }
}

impl Connection {
    pub fn symbol_errors<B: Bus>(&self, bus:&mut B) -> Result<[Option<u16>;4],TrainFault<B::Fault>> {
        let pipe=self.transport.ok_or(TrainFault::Configuration)?;
        let mut counts=[0;8];
        Training{connection:self,bus,pipe}.native(|port,bus|
            aluminos_display::displayport::read_dpcd(0x210,&mut counts,|tx,rx|port.exchange(bus,tx,rx)))?;
        Ok(core::array::from_fn(|i|{
            let word=u16::from_le_bytes([counts[i*2],counts[i*2+1]]);
            (word & 0x8000 != 0).then_some(word & 0x7fff)
        }))
    }

    /// Set up a disabled transcoder after the port PLL locks. Enabling the
    /// stream is a separate commit after training and plane preparation.
    pub fn prepare_stream<B: Bus>(&mut self, bus: &mut B, pipe: super::intel_display_timing::Pipe,
        mode: &super::intel_display_timing::DpMode) -> Result<(), Error<B::Fault>> {
        let offset = pipe.offset();
        let link = self.link().ok_or(Error::Unavailable)?;
        let expected = link.stream_m_n(mode.mode.pixel_clock_hz, 8).ok_or(Error::Size)?;
        if expected != mode.stream_m_n { return Err(Error::Size); }
        for (reg, active) in [(0x70008 + offset, 3 << 30), (0x60400 + offset, 1 << 31)] {
            let value = bus.read(reg).map_err(Error::Io)?;
            if value == u32::MAX { return Err(Error::Unavailable); }
            if value & active != 0 { return Err(Error::Busy); }
        }
        let clock = bus.read(self.port.base() + 0x60).map_err(Error::Io)?;
        if clock == u32::MAX || clock & self.port.pclk_pll_ack() == 0 { return Err(Error::Unavailable); }
        // TC1..4 clock sources are PHY F..I, while the DDI function
        // selector uses port TC1..4. eDP DDI A uses PHY A (1<<28) and PORT A (1<<27).
        let clock_reg = match pipe {
            super::intel_display_timing::Pipe::A => 0x46140,
            super::intel_display_timing::Pipe::B => 0x46144,
        };
        bus.write(clock_reg, self.port.trans_clk_sel()).map_err(Error::Io)?;
        for (reg,value) in mode.timings.registers(pipe) {
            bus.write(reg,value).map_err(Error::Io)?;
        }
        for (reg,value) in [0x60030,0x60034,0x60040,0x60044].into_iter().zip(expected) {
            bus.write(reg + offset,value).map_err(Error::Io)?;
        }
        // Display 30 (Xe3LPD) always uses the VRR timing generator in fixed-RR mode
        // (Linux intel_vrr_always_use_vrr_tg): program vmin=vmax=flipline=vtotal-1.
        if self.port.display30 {
            let vtotal_m1 = mode.mode.vtotal.saturating_sub(1);
            let vsync_start = mode.mode.vtotal.saturating_sub(mode.mode.vsync_start);
            let vsync_end = mode.mode.vtotal.saturating_sub(mode.mode.vsync_end);
            let vblank = mode.mode.vtotal.saturating_sub(mode.mode.height);
            let ctx_latency = u32::from(vblank > 2);
            bus.write(0x6007c + offset, ctx_latency).map_err(Error::Io)?; // TRANS_SET_CONTEXT_LATENCY
            bus.write(0x60434 + offset, vtotal_m1).map_err(Error::Io)?; // TRANS_VRR_VMIN
            bus.write(0x60424 + offset, vtotal_m1).map_err(Error::Io)?; // TRANS_VRR_VMAX
            bus.write(0x60438 + offset, vtotal_m1).map_err(Error::Io)?; // TRANS_VRR_FLIPLINE
            bus.write(0x60078 + offset, (vsync_end << 16) | vsync_start).map_err(Error::Io)?; // TRANS_VRR_VSYNC
            bus.write(0x60204 + offset, vsync_start).map_err(Error::Io)?; // EMP_AS_SDP_TL
            self.vrr_guardband = Some(vblank.saturating_sub(ctx_latency).min(58));
        } else {
            self.vrr_guardband = None;
        }
        // RGB, eight bits per component, synchronous stream clock.
        bus.write(0x60410 + offset, 0x21).map_err(Error::Io)?;
        let lanes = (self.caps[2] & 31).min(self.max_lanes);
        let function = self.port.trans_ddi_select() | (2 << 24)
            | (u32::from(mode.mode.hsync_positive) << 16)
            | (u32::from(mode.mode.vsync_positive) << 17)
            | (u32::from(lanes - 1) << 1);
        bus.write(0x60400 + offset,function).map_err(Error::Io)
    }
}

/// C10/C20 clock sequencing for an owned four-lane DP/eDP port. After admission
/// the caller keeps the connection until stop_clock succeeds, including when
/// programming fails between the reset and PLL acknowledgement.
impl Connection {
    pub fn start_clock<B: Bus>(&mut self, bus: &mut B)
        -> Result<(), super::intel_c10_bus::Error<B::Fault>> {
        use super::intel_c10_bus::{Error as E, MessageBus, poll_register};
        let rate = self.caps[1];
        if self.max_lanes != 4 || self.caps[2] & 31 != 4 ||
            !matches!(rate, 0x06 | 0x0a | 0x14 | 0x1e) { return Err(E::Address); }
        let base = self.port.base();
        let ddi = self.port.ddi_buf_ctl();
        poll_register(bus, ddi, 1 << 31, 0, 0)?;
        if !self.port.edp {
            poll_register(bus, base, 1 << 6, 1 << 6, 0)?;
        }
        poll_register(bus, base + 0x60, 0xff000000, 0, 0)?;
        poll_register(bus, 0x46070, 3 << 30, 3 << 30, 0)?;
        self.clock_owned = true;
        if self.port.display30 {
            // Program Display 30 PMDEMAND with active CDCLK/DDI/PHY/Pipe/PLL counts
            // before starting the port PLL (Linux intel_pmdemand.c).
            let cdclk_ratio = bus.read(0x46070).map_err(E::Io)? & 0xff;
            let cdclk_mhz = ((cdclk_ratio * 384) / 20).max(173);
            let ddiclk_mhz = (u32::from(rate) * 27).min(0x7ff);
            let params1 = (200u32 << 16) | (1u32 << 12) | (1u32 << 4) | 1u32;
            let params2 = ((cdclk_mhz & 0x7ff) << 20) | ((ddiclk_mhz & 0x7ff) << 8) | 2u32;
            let _ = poll_register(bus, 0x45234, 1 << 31, 0, 10_000_000);
            bus.write(0x45230, params1).map_err(E::Io)?;
            bus.write(0x45234, params2).map_err(E::Io)?;
            bus.write(0x45234, params2 | (1 << 31)).map_err(E::Io)?;
            let _ = poll_register(bus, 0x45234, 1 << 31, 0, 10_000_000);
        }
        for lane in 0..2 {
            update_phy(bus, base + 0x58 + lane * 4, 0xffffff, 0xa000)?;
        }
        update_phy(bus, base, 1 << 16, self.port.reversal_bit())?;
        let clock_sel = 0x8400 | if self.port.lane_reversal { 1 << 8 } else { 0 };
        update_phy(bus, base + 0x60, self.port.clock_ctl_clear_mask(), clock_sel)?;
        poll_register(bus, base, 1 << 24, 1 << 24, 1_000_000)?;
        update_phy(bus, base + 4, 3 << 30, 3 << 30)?;
        poll_register(bus, base + 4, 3 << 28, 3 << 28, 1_000_000)?;
        update_phy(bus, base + 0x60, 0x22000000, self.port.pclk_ref_req())?;
        poll_register(bus, base + 0x60, 0x11000000, self.port.pclk_ref_ack(), 1_000_000)?;
        set_lane_power(bus, base, 2)?;
        update_phy(bus, base + 4, 0xf0, 0x20)?;
        update_phy(bus, base + 8, 0xff0f, 0)?;
        update_phy(bus, base + 4, 3 << 30, 0)?;
        poll_register(bus, base + 4, 3 << 28, 0, 15_000_000)?;
        set_lane_power(bus, base, 2)?;
        let mut sideband = MessageBus::new_for(bus, base + 0x40, self.port.display30);
        if self.port.edp {
            super::intel_c10_bus::program_four_lane_c10_dp(&mut sideband, rate)?;
        } else {
            super::intel_c20::program_four_lane_dp(&mut sideband, rate).map_err(|err| match err {
                super::intel_c20::Error::Rate => E::Address,
                super::intel_c20::Error::Write(err) => err,
            })?;
            for lane in 0..2 {
                for tx in [0x402, 0x602] {
                    let old = sideband.read(lane, tx)?;
                    sideband.write(lane, tx, old & !0x40, true)?;
                }
            }
        }
        bus.write(ddi + 0x30, u32::from(rate) * 27_000).map_err(E::Io)?;
        update_phy(bus, base + 0x60, 0x88000000, self.port.pclk_pll_req())?;
        poll_register(bus, base + 0x60, 0x44000000, self.port.pclk_pll_ack(), 3_200_000)?;
        Ok(())
    }

    pub fn stop_clock<B: Bus>(&mut self, bus: &mut B)
        -> Result<(), super::intel_c10_bus::Error<B::Fault>> {
        use super::intel_c10_bus::poll_register;
        if !self.clock_owned { return Ok(()); }
        let base = self.port.base();
        let ddi = self.port.ddi_buf_ctl();
        poll_register(bus, ddi, 1 << 31, 0, 0)?;
        update_phy(bus, base + 4, 3 << 30, 0)?;
        poll_register(bus, base + 4, 3 << 28, 0, 15_000_000)?;
        set_lane_power(bus, base, 9)?;
        update_phy(bus, base + 0x60, 0xaa000000, 0)?;
        bus.write(ddi + 0x30, 0).map_err(super::intel_c10_bus::Error::Io)?;
        poll_register(bus, base + 0x60, 0x55000000, 0, 3_200_000)?;
        update_phy(bus, base + 0x60, self.port.clock_ctl_disable_mask(), 0)?;
        self.clock_owned = false;
        Ok(())
    }
}

fn update_phy<B: Bus>(bus: &mut B, reg: u32, mask: u32, bits: u32)
    -> Result<(), super::intel_c10_bus::Error<B::Fault>> {
    use super::intel_c10_bus::Error;
    let old = bus.read(reg).map_err(Error::Io)?;
    if old == u32::MAX { return Err(Error::Unavailable(reg)); }
    bus.write(reg, (old & !mask) | bits).map_err(Error::Io)
}

fn set_lane_power<B: Bus>(bus: &mut B, base: u32, state: u32)
    -> Result<(), super::intel_c10_bus::Error<B::Fault>> {
    use super::intel_c10_bus::poll_register;
    update_phy(bus, base + 4, 0xff0000, state * 0x110000)?;
    for lane in 0..2 { poll_register(bus, base + 0x40 + 4 * lane, 1 << 31, 0, 1_000_000)?; }
    update_phy(bus, base + 4, 3 << 24, 3 << 24)?;
    poll_register(bus, base + 4, 3 << 24, 0, 1_000_000)?;
    Ok(())
}

impl Connection {
    /// Start one SST transport on a disabled transcoder. The stream stays
    /// disabled until the plane owner has prepared its first scanout.
    pub fn train_stream<B: Bus>(&mut self, bus: &mut B, pipe: super::intel_display_timing::Pipe,
        mode: &super::intel_display_timing::DpMode)
        -> Result<(), aluminos_display::displayport::TrainingError<TrainFault<B::Fault>>> {
        use aluminos_display::displayport::TrainingError::Port;
        use super::intel_c10_bus::{poll_register, MessageBus};
        let link = self.link().ok_or(Port(TrainFault::Configuration))?;
        let ctl = 0x60540 + pipe.offset();
        let clock_select = 0x46140 + pipe.offset() / 0x400;
        let base = self.port.base();
        let ddi = self.port.ddi_buf_ctl();
        let d2d = self.port.d2d_reg();
        {
            // Type-C needs PG2 on either route; pipe B additionally needs PG7.
            // eDP on Pipe A uses PW_1 + PW_A already owned by Power::acquire.
            let wells: &[(u32, u32)] = match (self.port.edp, pipe) {
                (true, super::intel_display_timing::Pipe::A) => &[],
                (true, super::intel_display_timing::Pipe::B) => &[(13, 20)],
                (false, super::intel_display_timing::Pipe::A) => &[(3, 25)],
                (false, super::intel_display_timing::Pipe::B) => &[(3, 25), (13, 20)],
            };
            for &(request_bit, fuse_bit) in wells {
                let mask = 1 << request_bit;
                let request = bus.read(0x45404).map_err(|e| Port(TrainFault::Aux(Error::Io(e))))?;
                if request == u32::MAX { return Err(Port(TrainFault::Configuration)); }
                if request & mask == 0 {
                    update_phy(bus, 0x45404, 0, mask).map_err(|e| Port(TrainFault::Phy(e)))?;
                    self.power_requests |= mask;
                }
                poll_register(bus, 0x45404, mask >> 1, mask >> 1, 10_000_000).map_err(|e| Port(TrainFault::Phy(e)))?;
                poll_register(bus, 0x42000, 1 << fuse_bit, 1 << fuse_bit, 10_000_000).map_err(|e| Port(TrainFault::Phy(e)))?;
            }
        }
        for (reg, mask) in [(clock_select, 0xf0000000), (ctl, 1 << 31),
            (0x70008 + pipe.offset(), 3 << 30), (d2d, 3 << 28)] {
            poll_register(bus, reg, mask, 0, 0).map_err(|e| Port(TrainFault::Phy(e)))?;
        }
        self.start_clock(bus).map_err(|e| Port(TrainFault::Phy(e)))?;
        self.transport = Some(pipe);
        self.prepare_stream(bus, pipe, mode).map_err(|e| Port(TrainFault::Aux(e)))?;
        let caps = self.caps;
        if caps[0] >= 0x11 {
            let mut port = Training { bus, connection: self, pipe };
            port.write(0x600, &[1]).map_err(Port)?;
            port.wait_us(1000).map_err(Port)?;
        }
        let enhanced = u32::from(caps[2] & 0x80 != 0);
        bus.write(ctl, (1 << 31) | (enhanced << 18)).map_err(|e| Port(TrainFault::Aux(Error::Io(e))))?;
        poll_register(bus, ctl, 1 << 31, 1 << 31, 0).map_err(|e| Port(TrainFault::Phy(e)))?;
        update_phy(bus, d2d, 1 << 29, 1 << 29).map_err(|e| Port(TrainFault::Phy(e)))?;
        poll_register(bus, d2d, 1 << 28, 1 << 28, 100_000).map_err(|e| Port(TrainFault::Phy(e)))?;
        let mut sideband = MessageBus::new_for(bus, base + 0x40, self.port.display30);
        if self.port.edp {
            super::intel_c10_bus::set_four_lane_c10_edp_levels(&mut sideband, 0, 0)
                .map_err(|e| Port(TrainFault::Phy(e)))?;
        } else {
            super::intel_c20::set_four_lane_levels(&mut sideband, 0, 0)
                .map_err(|e| Port(TrainFault::Phy(e)))?;
        }
        let reversal = self.port.reversal_bit();
        update_phy(bus, base, (3 << 18) | (1 << 16) | (1 << 11) | 14, 6 | reversal)
            .map_err(|e| Port(TrainFault::Phy(e)))?;
        update_phy(bus, ddi, (1 << 31) | (3 << 18) | (1 << 16) | 14, (1 << 31) | 6 | reversal)
            .map_err(|e| Port(TrainFault::Phy(e)))?;
        poll_register(bus, base, 1 << 7, 0, 10_000_000).map_err(|e| Port(TrainFault::Phy(e)))?;
        if self.port.display30 && self.port.edp && pipe.index() == 0 {
            let mut pr_cap = [0u8; 2];
            if aluminos_display::displayport::read_dpcd(0x00b0, &mut pr_cap, |tx, rx| self.port.exchange(bus, tx, rx)).is_ok()
                && (pr_cap[0] & 0x05) == 0x05
            {
                // BSpec step 6.k: configure PORT_ALPM_CTL/LFPS and enable C10 PHY
                // MAC LFPS transmission before link training so AUX-less ALPM wake
                // pulses actually reach the eDP sink after Panel Replay SLEEP.
                bus.write(base + 0x2c, 0x80f0_0069).map_err(|e| Port(TrainFault::Aux(Error::Io(e))))?;
                bus.write(base + 0x30, 0x0313_1313).map_err(|e| Port(TrainFault::Aux(Error::Io(e))))?;
                let mut sideband = MessageBus::new_for(bus, base + 0x40, true);
                super::intel_c10_bus::enable_c10_mac_transmit_lfps(&mut sideband)
                    .map_err(|e| Port(TrainFault::Phy(e)))?;
                let _ = aluminos_display::displayport::write_dpcd(0x01b0, &[0x01], |tx, rx| self.port.exchange(bus, tx, rx));
            }
        }
        link.train(&mut Training { bus, connection:self, pipe }, &caps)
    }

    /// Start the trained SST stream and measure its period using the display
    /// engine's microsecond timestamp latched at the start of each vblank.
    pub fn start_stream<B: Bus>(&mut self, bus: &mut B) -> Result<u32, super::intel_c10_bus::Error<B::Fault>> {
        use super::intel_c10_bus::{poll_register, Error as E};
        let pipe = self.transport.ok_or(E::Active)?;
        let offset = pipe.offset();
        poll_register(bus, 0x60540 + offset, (1 << 31) | (7 << 8), (1 << 31) | (3 << 8), 0)?;
        poll_register(bus, 0x70008 + offset, 3 << 30, 0, 0)?;
        bus.write(0x70030 + offset, if self.port.display30 { (1 << 23) | (1 << 8) } else { 0 }).map_err(E::Io)?;
        super::intel_c10_bus::configure_pipe_chicken(bus, pipe)?;
        if !self.port.display30 {
            super::intel_c10_bus::write_pipe_misc2_bubble(bus, pipe, false)?;
        }
        // Explicitly clear background color, cursor (with CUR_BASE arming + DDB),
        // overlay planes 2..5 (with PLANE_SURF arming + DDB), both pipe scalers
        // (with PS_WIN_SZ arming), and Plane 1 auxiliary/upper watermark slots
        // so no firmware-inherited state or DDB overlap can bleed into letterboxed regions.
        let ps_base = pipe.index() * 0x800;
        for reg in [
            0x70034 + offset, // PIPE_BOTTOM_COLOR (black)
            0x70080 + offset, // CUR_CTL (disabled)
            0x70088 + offset, // CUR_POS
            0x7017c + offset, // CUR_BUF_CFG (DDB empty)
            0x70084 + offset, // CUR_BASE (arming write for CUR_CTL)
            0x70280 + offset, // PLANE_CTL_2
            0x7037c + offset, // PLANE_BUF_CFG_2
            0x7029c + offset, // PLANE_SURF_2 (arming)
            0x70380 + offset, // PLANE_CTL_3
            0x7047c + offset, // PLANE_BUF_CFG_3
            0x7039c + offset, // PLANE_SURF_3 (arming)
            0x70480 + offset, // PLANE_CTL_4
            0x7057c + offset, // PLANE_BUF_CFG_4
            0x7049c + offset, // PLANE_SURF_4 (arming)
            0x70580 + offset, // PLANE_CTL_5
            0x7067c + offset, // PLANE_BUF_CFG_5
            0x7059c + offset, // PLANE_SURF_5 (arming)
            0x68180 + ps_base, // PS_1_CTRL
            0x68170 + ps_base, // PS_1_WIN_POS
            0x68174 + ps_base, // PS_1_WIN_SZ (arming)
            0x68280 + ps_base, // PS_2_CTRL
            0x68270 + ps_base, // PS_2_WIN_POS
            0x68274 + ps_base, // PS_2_WIN_SZ (arming)
            0x701c0 + offset, // PLANE_AUX_DIST_1
            0x70244 + offset, // PLANE_WM_1
            0x70248 + offset, // PLANE_WM_2
            0x7024c + offset, // PLANE_WM_3
            0x70250 + offset, // PLANE_WM_4
            0x70254 + offset, // PLANE_WM_5
        ] {
            bus.write(reg, 0).map_err(E::Io)?;
        }
        if self.port.display30 {
            // Re-latch M/N and timings after DP_TP_CTL reaches NORMAL (matching Linux
            // hsw_configure_cpu_transcoder order after link training).
            for reg in [0x60030, 0x60034, 0x60040, 0x60044, 0x60000, 0x60004, 0x60008, 0x6000c, 0x60010, 0x60014, 0x6001c, 0x6007c, 0x60434, 0x60424, 0x60438, 0x60078, 0x60204, 0x60410] {
                let v = bus.read(reg + offset).map_err(E::Io)?;
                bus.write(reg + offset, v).map_err(E::Io)?;
            }
        }
        update_phy(bus, 0x604e0 + offset, 1 << 4, 1 << 15)?;
        self.stream_requested = true;
        update_phy(bus, 0x60400 + offset, 0, 1 << 31)?;
        if let Some(guardband) = self.vrr_guardband {
            bus.write(0x60a70 + offset, 1 << 31).map_err(E::Io)?; // TRANS_PUSH_EN
            bus.write(0x60420 + offset, (1 << 31) | (1 << 29) | (guardband & 0xffff))
                .map_err(E::Io)?; // VRR_CTL_VRR_ENABLE | VRR_CTL_FLIP_LINE_EN | guardband
        }
        update_phy(bus, 0x70008 + offset, 0, 1 << 31)?;
        poll_register(bus, 0x70008 + offset, 3 << 30, 3 << 30, 50_000_000)?;
        let frame_reg = 0x70040 + offset;
        let frame = poll_register(bus, frame_reg, 0, 0, 0)?;
        poll_register(bus, frame_reg, 1, (frame ^ 1) & 1, 75_000_000)?;
        let first = poll_register(bus, 0x70048 + offset, 0, 0, 0)?;
        poll_register(bus, frame_reg, 1, frame & 1, 75_000_000)?;
        let second = poll_register(bus, 0x70048 + offset, 0, 0, 0)?;
        self.stream_running = true;
        if self.port.edp {
            // Re-enforce 5-nit OLED floor and turn on panel backlight only once
            // the trained eDP stream is actively framing.
            self.port.clamp_oled_backlight(bus, true);
            update_phy(bus, PP_CONTROL, 0, EDP_BLC_ENABLE)?;
        }
        Ok(second.wrapping_sub(first))
    }

    /// Program or hide the 64x64 ARGB8888 hardware cursor plane during direct scanout.
    /// Caller holds the Display 30 DMC wakelock.
    pub fn sync_cursor<B: Bus>(
        &mut self,
        bus: &mut B,
        ggtt_base: u32,
        x: i32,
        y: i32,
        visible: bool,
    ) -> Result<(), super::intel_c10_bus::Error<B::Fault>> {
        use super::intel_c10_bus::Error as E;
        let Some(pipe) = self.transport.filter(|_| self.stream_running) else {
            return Ok(());
        };
        let next = (x, y, visible);
        if self.cursor_state == Some(next) {
            return Ok(());
        }
        let offset = pipe.offset();
        if !visible || ggtt_base == 0 {
            bus.write(0x70080 + offset, 0).map_err(E::Io)?; // CUR_CTL
            bus.write(0x70084 + offset, 0).map_err(E::Io)?; // CUR_BASE (arms)
            self.cursor_state = Some(next);
            return Ok(());
        }
        let was_visible = self.cursor_state.is_some_and(|(_, _, v)| v);
        if !was_visible {
            let mbus_joined = (bus.read(0x4438c).map_err(E::Io)? & (1 << 31)) != 0;
            let allocation = if mbus_joined { 3986 } else { 2003 };
            let ddb_start = if mbus_joined { 0 } else { pipe.index() * 2048 };
            let cur_start = ddb_start + allocation;
            let cur_end = cur_start + 31;
            let cur_ddb = (cur_end << 16) | cur_start;
            let cur_wm = (1 << 31) | (2 << 14) | 8;
            for (reg, val) in [
                (0x7017c + offset, cur_ddb), // CUR_BUF_CFG (32 blocks above primary DDB)
                (0x70140 + offset, cur_wm),  // CUR_WM_0
                (0x70144 + offset, cur_wm),  // CUR_WM_1
                (0x70148 + offset, cur_wm),  // CUR_WM_2
                (0x7014c + offset, cur_wm),  // CUR_WM_3
                (0x70150 + offset, cur_wm),  // CUR_WM_4
                (0x70154 + offset, cur_wm),  // CUR_WM_5
                (0x70158 + offset, cur_wm),  // CUR_WM_SAGV
                (0x70168 + offset, (1 << 31) | 8), // CUR_WM_TRANS
            ] {
                bus.write(reg, val).map_err(E::Io)?;
            }
            if self.port.display30 {
                bus.write(0x70174 + offset, (1 << 31) | (8 << 16) | 8).map_err(E::Io)?;
            }
            bus.write(0x700a0 + offset, 0).map_err(E::Io)?; // CUR_FBC_CTL
        }
        let pos_x = (x.unsigned_abs() & 0x1fff) | if x < 0 { 1 << 15 } else { 0 };
        let pos_y = (y.unsigned_abs() & 0x1fff) | if y < 0 { 1 << 15 } else { 0 };
        bus.write(0x70088 + offset, (pos_y << 16) | pos_x).map_err(E::Io)?; // CUR_POS
        if !was_visible {
            bus.write(0x70080 + offset, 0x27).map_err(E::Io)?; // CUR_CTL: 64x64 ARGB8888 premul
        }
        bus.write(0x70084 + offset, ggtt_base).map_err(E::Io)?; // CUR_BASE (arms)
        self.cursor_state = Some(next);
        Ok(())
    }

    pub fn arm_linear<B: Bus>(&mut self, bus: &mut B, mode: &super::intel_display_timing::DpMode,
        address: u32) -> Result<(), super::intel_c10_bus::Error<B::Fault>> {
        self.arm_linear_damage(bus, mode, address, &aluminos_scene::DamageRegion::Full)
    }

    pub fn arm_linear_damage<B: Bus>(&mut self, bus: &mut B, mode: &super::intel_display_timing::DpMode,
        address: u32, damage: &aluminos_scene::DamageRegion) -> Result<(), super::intel_c10_bus::Error<B::Fault>> {
        self.arm_surface_damage(bus,mode,address,super::intel_c10_bus::PlaneLayout::Linear,mode.pitch,false,damage)
    }

    #[allow(dead_code, reason = "Native-extent shorthand exercised by host display tests")]
    pub fn arm_surface<B: Bus>(&mut self, bus:&mut B, mode:&super::intel_display_timing::DpMode,
        address:u32, layout:super::intel_c10_bus::PlaneLayout, pitch:u32, immediate:bool)
        -> Result<(),super::intel_c10_bus::Error<B::Fault>> {
        self.arm_surface_damage(bus, mode, address, layout, pitch, immediate, &aluminos_scene::DamageRegion::Full)
    }

    pub fn arm_surface_damage<B: Bus>(&mut self, bus:&mut B, mode:&super::intel_display_timing::DpMode,
        address:u32, layout:super::intel_c10_bus::PlaneLayout, pitch:u32, immediate:bool,
        damage: &aluminos_scene::DamageRegion)
        -> Result<(),super::intel_c10_bus::Error<B::Fault>> {
        let surface = super::intel_c10_bus::PlaneSurface {
            width: mode.mode.width,
            height: mode.mode.height,
            rgbx: false,
        };
        self.arm_surface_scaled(bus, mode, address, layout, pitch, surface, immediate, damage)
    }

    pub fn arm_surface_scaled<B: Bus>(&mut self, bus:&mut B, mode:&super::intel_display_timing::DpMode,
        address:u32, layout:super::intel_c10_bus::PlaneLayout, pitch:u32,
        surface: super::intel_c10_bus::PlaneSurface, immediate:bool,
        damage: &aluminos_scene::DamageRegion)
        -> Result<(),super::intel_c10_bus::Error<B::Fault>> {
        let _psr2_su = Psr2SelectiveUpdate::from_damage(*damage, mode.mode.width, mode.mode.height);
        use super::intel_c10_bus::{Error as E, ScalerPlan, aspect_fit, poll_register, write_plane_scaler};
        let pipe=self.transport.filter(|_|self.stream_running).ok_or(E::Active)?;
        let offset=pipe.offset();
        if address == 0 || address & 4095 != 0 { return Err(E::Address); }
        let min_pitch = surface.width.checked_mul(4).ok_or(E::Address)?;
        if pitch < min_pitch { return Err(E::Address); }
        let plan = aspect_fit(surface.width, surface.height, mode.mode.width, mode.mode.height)
            .ok_or(E::Address)?;
        let scaled = match plan {
            ScalerPlan::Native => None,
            ScalerPlan::Scaled(rect) => Some(rect),
        };
        let display30 = self.port.display30;
        super::intel_dmc::acquire_wakelock(bus, display30).map_err(E::Io)?;
        let result = (|| -> Result<(), E<B::Fault>> {
            let mbus_joined = (bus.read(0x4438c).map_err(E::Io)? & (1 << 31)) != 0;
            if mbus_joined && pipe.index() != 0 {
                return Err(E::Active);
            }
            if !self.plane_armed {
                poll_register(bus, 0x70180 + offset, 1 << 31, 0, 0)?;
            }
            if self.port.display30
                && layout == super::intel_c10_bus::PlaneLayout::Tile4
                && self.panel_replay_active
            {
                self.pause_panel_replay(bus, pipe);
            }
            let same_layout=self.surface_format.is_some_and(|(old,stride,_,old_surface)|old==layout && stride==pitch && old_surface==surface);
            // Display 14 forbids async page flips while a plane scaler is bound,
            // and Display 30 eDP Panel Replay Selective Update forbids async
            // plane updates (matching Linux intel_psr.c psr2_sel_fetch_pipe_state_supported):
            // arming PLANE_SURF_ASYNC_UPDATE while Panel Replay is active blanks the panel.
            // Uncapped rendering on Panel Replay panels supersedes queued frames in the
            // ANV presenter while scanning out synchronously at panel refresh.
            let asynchronous = immediate && same_layout && scaled.is_none() && !self.panel_replay_active && !self.port.display30;
            // On Display 30 (Xe3LPD / Panther Lake), the async flip control bit
            // moved from PLANE_CTL[9] to PLANE_SURF[0] (`PLANE_SURF_ASYNC_UPDATE`).
            let ctl_async = asynchronous && !self.port.display30;
            let (control,stride)=layout.registers_with_order(pitch,ctl_async,surface.rgbx).ok_or(E::Address)?;
            let stride = if self.port.display30 && layout == super::intel_c10_bus::PlaneLayout::Tile4 {
                stride.max(8).next_power_of_two()
            } else {
                stride
            };
            if !same_layout {
                let size = ((surface.height - 1) << 16) | (surface.width - 1);
                let lp0_lp1 = bus.read(0x45780).map_err(E::Io)?;
                let lp2_lp3 = bus.read(0x45784).ok().filter(|&v| v != u32::MAX).unwrap_or(0);
                let lp4_lp5 = bus.read(0x45788).ok().filter(|&v| v != u32::MAX).unwrap_or(0);
                let block_time = bus.read(0x4578c).map_err(E::Io)? & 0x1fff;
                let allocation = if mbus_joined { 3986 } else { 2003 };
                let wm = compute_lp_watermarks(
                    lp0_lp1,
                    lp2_lp3,
                    lp4_lp5,
                    block_time,
                    mode,
                    layout,
                    allocation,
                )
                .ok_or(E::Address)?;
                let dbox = if mbus_joined { 0x0103ca4c } else { 0x0103ca48 };
                update_phy(bus, 0x7003c + offset, 0x01ffdfef, dbox)?;
                if !self.port.display30 {
                    update_phy(bus, 0x7026c + offset, 0, 1 << 19)?;
                }
                let ddb_start = if mbus_joined { 0 } else { pipe.index() * 2048 };
                let ddb_cfg = ((ddb_start + allocation - 1) << 16) | ddb_start;
                for (register, value) in [
                    (0x45270 + offset / 0x400, mode.timings.line_time().ok_or(E::Address)?),
                    (0x7027c + offset, ddb_cfg),
                    (0x70244 + offset, wm.levels[1]),
                    (0x70248 + offset, wm.levels[2]),
                    (0x7024c + offset, wm.levels[3]),
                    (0x70250 + offset, wm.levels[4]),
                    (0x70254 + offset, wm.levels[5]),
                    (0x70258 + offset, wm.sagv),
                    (0x7025c + offset, wm.sagv_trans),
                    (0x70268 + offset, wm.trans),
                    (0x70240 + offset, wm.levels[0]),
                    (0x701cc + offset, 1 << 13),
                    (0x70188 + offset, stride),
                    (0x7018c + offset, 0),
                    (0x70190 + offset, size),
                    (0x701a4 + offset, 0),
                ] {
                    bus.write(register, value).map_err(E::Io)?;
                }
                if self.port.display30 {
                    bus.write(0x46460, pkg_c_latency(lp0_lp1, lp2_lp3, lp4_lp5)).map_err(E::Io)?;
                    let wm0_blocks = wm.levels[0] & 0x1fff;
                    let min_ddb = (wm0_blocks + wm0_blocks.div_ceil(10) + 1).min(allocation);
                    let interim_base = wm.levels.iter().rev()
                        .find_map(|&w| (w & (1 << 31) != 0).then_some(w & 0x1fff))
                        .unwrap_or(wm0_blocks);
                    let interim_ddb = (interim_base + interim_base.div_ceil(10) + 1).min(allocation).max(min_ddb);
                    bus.write(0x70274 + offset, (1 << 31) | ((min_ddb & 0xfff) << 16) | (interim_ddb & 0xfff)).map_err(E::Io)?;
                }
                if scaled.is_some() || self.scaler_active {
                    write_plane_scaler(
                        bus,
                        pipe,
                        scaled.map(|_| (surface.width, surface.height)),
                        scaled,
                    )?;
                    self.scaler_active = scaled.is_some();
                }
            }
            if asynchronous || self.surface_format!=Some((layout,pitch,asynchronous,surface)) {
                bus.write(0x70180 + offset,control).map_err(E::Io)?;
            }
            if self.panel_replay_active {
                // Program Display 30 Panel Replay Selective Update + Early Transport
                // full-screen update registers (matching Linux xe/i915 Xe3LPD) before
                // arming PLANE_SURF and pulsing TRANS_PUSH_SEND.
                let w = mode.mode.width;
                let h = mode.mode.height;
                bus.write(0x70890 + offset, 0x8000_0000).map_err(E::Io)?; // PLANE_SEL_FETCH_CTL
                bus.write(0x70894 + offset, 0).map_err(E::Io)?; // PLANE_SEL_FETCH_POS
                bus.write(0x70898 + offset, ((h - 1) << 16) | (w - 1)).map_err(E::Io)?; // PLANE_SEL_FETCH_SIZE
                bus.write(0x7089c + offset, 0).map_err(E::Io)?; // PLANE_SEL_FETCH_OFF
                bus.write(0x60910 + offset, 0x8000_0000 | ((h - 1) & 0x1fff)).map_err(E::Io)?; // PSR2_MAN_TRK_CTL
                bus.write(0x70074 + offset, ((w - 1) << 16) | (h - 1)).map_err(E::Io)?; // PIPE_SRCSZ_ERLY_TPT
            }
            self.plane_armed=true;
            let surf = if asynchronous && self.port.display30 { address | 1 } else { address };
            bus.write(0x7019c + offset,surf).map_err(E::Io)?;
            self.surface_format=Some((layout,pitch,asynchronous,surface));
            if layout == super::intel_c10_bus::PlaneLayout::Linear {
                let _ = self.sync_cursor(bus, 0, 0, 0, false);
            }
            if !self.panel_replay_active && layout == super::intel_c10_bus::PlaneLayout::Linear {
                if self.panel_replay_paused {
                    self.resume_panel_replay(bus, pipe, mode);
                } else {
                    self.try_enable_panel_replay(bus, pipe, mode);
                }
            }
            if self.panel_replay_active || self.vrr_guardband.is_some() {
                // On Display 20/30 (HAS_PSR_TRANS_PUSH_FRAME_CHANGE), TRANS_PUSH_SEND with
                // LNL_TRANS_PUSH_PSR_PR_EN triggers both the VRR push and the Panel Replay
                // Frame Change event so the sink receives every updated frame instead of
                // remaining frozen in Panel Replay SLEEP.
                let push_en = if self.vrr_guardband.is_some() { 1 << 31 } else { 0 };
                let pr_en = if self.panel_replay_active { 1 << 16 } else { 0 };
                bus.write(0x60a70 + offset, push_en | (1 << 30) | pr_en).map_err(E::Io)?;
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = super::intel_dmc::release_wakelock(bus, display30);
        }
        result
    }

    /// Enable eDP Panel Replay Selective Update (Early Transport) with AUX-less ALPM
    /// on Display 30 (Xe3LPD), matching Linux xe/i915 register programming verbatim.
    /// Every flip updates `PLANE_SEL_FETCH_*`, `PSR2_MAN_TRK_CTL`, `PIPE_SRCSZ_ERLY_TPT`,
    /// `PLANE_SURF`, and pulses `TRANS_PUSH_SEND | LNL_TRANS_PUSH_PSR_PR_EN` so Panel
    /// Replay exits SLEEP, transmits the updated frame, and re-enters SLEEP + DC6 when idle.
    fn try_enable_panel_replay<B: Bus>(
        &mut self,
        bus: &mut B,
        pipe: super::intel_display_timing::Pipe,
        mode: &super::intel_display_timing::DpMode,
    ) {
        use aluminos_display::displayport::{read_dpcd, write_dpcd};
        if self.panel_replay_active || !self.port.display30 || !self.port.edp || pipe.index() != 0 {
            return;
        }
        let mut pr_cap = [0u8; 2];
        if read_dpcd(0x00b0, &mut pr_cap, |tx, rx| self.port.exchange(bus, tx, rx)).is_err() {
            return;
        }
        // Require Panel Replay + Selective Update + Early Transport (0x07).
        if (pr_cap[0] & 0x07) != 0x07 {
            return;
        }
        if write_dpcd(0x0116, &[0x07], |tx, rx| self.port.exchange(bus, tx, rx)).is_err() {
            return;
        }
        // Enable Panel Replay Selective Update + Early Transport, VSC SDP CRC, and ALPM.
        if write_dpcd(0x01b0, &[0xfb, 0x02], |tx, rx| self.port.exchange(bus, tx, rx)).is_err() {
            let _ = write_dpcd(0x0116, &[0x00], |tx, rx| self.port.exchange(bus, tx, rx));
            return;
        }
        let _ = write_dpcd(0x01b2, &[0x00], |tx, rx| self.port.exchange(bus, tx, rx));
        let offset = pipe.offset();
        let base = self.port.base();
        let w = mode.mode.width;
        let h = mode.mode.height;
        let push_en = if self.vrr_guardband.is_some() { 1 << 31 } else { 0 };
        let programmed = (|| -> Result<(), B::Fault> {
            // VSC SDP header for Panel Replay (rev=0x07, type=0x07, len=0x13).
            bus.write(0x60320 + offset, 0x1307_0700)?;
            for reg in (0x60324u32..=0x6033cu32).step_by(4) {
                bus.write(reg + offset, 0)?;
            }
            bus.write(0x60200 + offset, 0x0410_0010)?; // VIDEO_DIP_CTL: VSC SDP
            // Port & transcoder AUX-less ALPM (matching Linux xe/i915 Xe3LPD live values).
            bus.write(base + 0x2c, 0x80f0_0069)?; // PORT_ALPM_CTL
            bus.write(base + 0x30, 0x0313_1313)?; // PORT_ALPM_LFPS_CTL
            bus.write(0x60948 + offset, 0x0000_0011)?; // PR_ALPM_CTL: AS_SDP_DISABLE | T1
            bus.write(0x60950 + offset, 0xc004_0011)?; // ALPM_CTL: enable + AUX-less
            bus.write(0x60954 + offset, 0x0000_0003)?; // ALPM_CTL2: 3 ML PHY sleep sequences
            bus.write(0x60800 + offset, 0x0000_0001)?; // EDP_PSR_CTL: idle_frames=1
            bus.write(0x60860 + offset, 0x0400_0000)?; // EDP_PSR_DEBUG: MASK_MEMUP
            bus.write(0x60a70 + offset, push_en | (1 << 16))?; // TRANS_PUSH: LNL_TRANS_PUSH_PSR_PR_EN
            bus.write(0x60900 + offset, 0x0800_0000)?; // EDP_PSR2_CTL: LNL_EDP_PSR2_SU_REGION_ET_ENABLE
            bus.write(0x70890 + offset, 0x8000_0000)?; // PLANE_SEL_FETCH_CTL
            bus.write(0x70894 + offset, 0)?; // PLANE_SEL_FETCH_POS
            bus.write(0x70898 + offset, ((h - 1) << 16) | (w - 1))?; // PLANE_SEL_FETCH_SIZE
            bus.write(0x7089c + offset, 0)?; // PLANE_SEL_FETCH_OFF
            bus.write(0x70074 + offset, ((w - 1) << 16) | (h - 1))?; // PIPE_SRCSZ_ERLY_TPT
            bus.write(0x60910 + offset, 0x8000_0000 | ((h - 1) & 0x1fff))?; // PSR2_MAN_TRK_CTL: full-screen SU
            bus.write(0x600a0 + offset, 0x4000_0000)?; // TRANS_DP2_CTL: PANEL_REPLAY_ENABLE
            Ok(())
        })();
        if programmed.is_ok() {
            self.panel_replay_active = true;
            let _ = super::intel_dmc::enable_dc6_held(bus);
        } else {
            let _ = bus.write(0x600a0 + offset, 0);
            let _ = bus.write(0x70890 + offset, 0);
            let _ = bus.write(0x60a70 + offset, push_en);
            let _ = write_dpcd(0x01b0, &[0x00, 0x00], |tx, rx| self.port.exchange(bus, tx, rx));
            let _ = write_dpcd(0x0116, &[0x00], |tx, rx| self.port.exchange(bus, tx, rx));
        }
    }

    fn pause_panel_replay<B: Bus>(&mut self, bus: &mut B, pipe: super::intel_display_timing::Pipe) {
        use super::intel_c10_bus::poll_register;
        if !self.panel_replay_active {
            return;
        }
        let offset = pipe.offset();
        let push_en = if self.vrr_guardband.is_some() { 1 << 31 } else { 0 };
        let _ = super::intel_dmc::suspend_dc6(bus);
        let _ = bus.write(0x600a0 + offset, 0);
        let _ = poll_register(bus, 0x60940 + offset, 0xf000_0000, 0, 50_000_000);
        let _ = bus.write(0x70890 + offset, 0);
        let _ = bus.write(0x60a70 + offset, push_en);
        self.panel_replay_active = false;
        self.panel_replay_paused = true;
    }

    fn resume_panel_replay<B: Bus>(
        &mut self,
        bus: &mut B,
        pipe: super::intel_display_timing::Pipe,
        mode: &super::intel_display_timing::DpMode,
    ) {
        if !self.panel_replay_paused || self.panel_replay_active {
            return;
        }
        let offset = pipe.offset();
        let w = mode.mode.width;
        let h = mode.mode.height;
        let push_en = if self.vrr_guardband.is_some() { 1 << 31 } else { 0 };
        let ok = (|| -> Result<(), B::Fault> {
            bus.write(0x60a70 + offset, push_en | (1 << 16))?;
            bus.write(0x70890 + offset, 0x8000_0000)?;
            bus.write(0x70894 + offset, 0)?;
            bus.write(0x70898 + offset, ((h - 1) << 16) | (w - 1))?;
            bus.write(0x7089c + offset, 0)?;
            bus.write(0x70074 + offset, ((w - 1) << 16) | (h - 1))?;
            bus.write(0x60910 + offset, 0x8000_0000 | ((h - 1) & 0x1fff))?;
            bus.write(0x600a0 + offset, 0x4000_0000)?;
            Ok(())
        })();
        if ok.is_ok() {
            self.panel_replay_active = true;
            self.panel_replay_paused = false;
            let _ = super::intel_dmc::enable_dc6_held(bus);
        }
    }

    fn disable_panel_replay<B: Bus>(&mut self, bus: &mut B, pipe: super::intel_display_timing::Pipe) {
        use aluminos_display::displayport::write_dpcd;
        use super::intel_c10_bus::poll_register;
        if self.port.display30 {
            let _ = super::intel_dmc::suspend_dc6(bus);
        }
        if !self.panel_replay_active && !self.panel_replay_paused {
            return;
        }
        let offset = pipe.offset();
        let base = self.port.base();
        let push_en = if self.vrr_guardband.is_some() { 1 << 31 } else { 0 };
        let _ = bus.write(0x600a0 + offset, 0);
        let _ = poll_register(bus, 0x60940 + offset, 0xf000_0000, 0, 50_000_000);
        let _ = bus.write(0x70890 + offset, 0);
        let _ = bus.write(0x70074 + offset, 0);
        let _ = bus.write(0x60910 + offset, 0);
        let _ = bus.write(0x60800 + offset, 0);
        let _ = bus.write(0x60a70 + offset, push_en);
        let _ = bus.write(0x60900 + offset, 0);
        let _ = bus.write(0x60954 + offset, 0);
        let _ = bus.write(0x60950 + offset, 0);
        let _ = bus.write(0x60948 + offset, 0);
        let _ = bus.write(base + 0x2c, 0);
        let _ = bus.write(0x60200 + offset, 0);
        let _ = write_dpcd(0x01b0, &[0x00, 0x00], |tx, rx| self.port.exchange(bus, tx, rx));
        let _ = write_dpcd(0x0116, &[0x00], |tx, rx| self.port.exchange(bus, tx, rx));
        self.panel_replay_active = false;
        self.panel_replay_paused = false;
    }
    #[allow(dead_code, reason = "Non-Display-30 shorthand exercised by host display tests")]
    pub fn poll_linear<B: Bus>(bus: &mut B, pipe:super::intel_display_timing::Pipe, address:u32) -> Result<Option<u64>,super::intel_c10_bus::Error<B::Fault>> {
        Self::poll_linear_for(bus, pipe, address, false)
    }
    pub fn poll_linear_for<B: Bus>(bus: &mut B, pipe:super::intel_display_timing::Pipe, address:u32, display30: bool) -> Result<Option<u64>,super::intel_c10_bus::Error<B::Fault>> {
        use super::intel_c10_bus::{Error as E, poll_register, frame_timestamp_ns};
        super::intel_dmc::acquire_wakelock(bus, display30).map_err(E::Io)?;
        let live=poll_register(bus,0x701ac+pipe.offset(),0,0,0)?;
        if live & 0xfffff000 != address {return Ok(None);}
        let stamp = frame_timestamp_ns(bus,pipe);
        let _ = super::intel_dmc::release_wakelock(bus, display30);
        stamp.map(Some)
    }
    pub fn present_linear<B: Bus>(&mut self, bus: &mut B, mode: &super::intel_display_timing::DpMode,
        address:u32)->Result<u64,super::intel_c10_bus::Error<B::Fault>> {
        self.arm_linear(bus,mode,address)?;
        let pipe=self.transport.ok_or(super::intel_c10_bus::Error::Active)?;
        let display30 = self.port.display30;
        let result = (|| {
            super::intel_c10_bus::poll_register(bus,0x701ac+pipe.offset(),0xfffff000,address,200_000_000)?;
            super::intel_c10_bus::frame_timestamp_ns(bus,pipe)
        })();
        let _ = super::intel_dmc::release_wakelock(bus, display30);
        result
    }

    // A standalone swapchain can go away while the trained stream stays up.
    pub fn retire_plane<B: Bus>(&mut self, bus: &mut B)
        -> Result<(), super::intel_c10_bus::Error<B::Fault>> {
        use super::intel_c10_bus::Error;
        let pipe = self.transport.ok_or(Error::Active)?;
        super::intel_dmc::acquire_wakelock(bus, self.port.display30).map_err(Error::Io)?;
        let result = self.disable_plane(bus, pipe);
        let release = super::intel_dmc::release_wakelock(bus, self.port.display30).map_err(Error::Io);
        result.and(release)
    }

    fn disable_plane<B: Bus>(&mut self, bus: &mut B, pipe: super::intel_display_timing::Pipe)
        -> Result<(), super::intel_c10_bus::Error<B::Fault>> {
        use super::intel_c10_bus::poll_register;
        self.disable_panel_replay(bus, pipe);
        if self.plane_armed {
            use super::intel_c10_bus::{Error as E, write_plane_scaler};
            if self.scaler_active {
                write_plane_scaler(bus, pipe, None, None)?;
                self.scaler_active = false;
            }
            bus.write(0x70180 + pipe.offset(),0).map_err(E::Io)?;
            bus.write(0x7019c + pipe.offset(),0).map_err(E::Io)?;
            let frame = poll_register(bus,0x70040 + pipe.offset(),0,0,0)?;
            poll_register(bus,0x70040 + pipe.offset(),1,(frame ^ 1) & 1,75_000_000)?;
            poll_register(bus,0x70040 + pipe.offset(),1,frame & 1,75_000_000)?;
            self.plane_armed = false;
            self.surface_format=None;
        }
        Ok(())
    }

    fn stop_stream<B: Bus>(&mut self, bus: &mut B, pipe: super::intel_display_timing::Pipe)
        -> Result<(), super::intel_c10_bus::Error<B::Fault>> {
        use super::intel_c10_bus::poll_register;
        self.disable_plane(bus, pipe)?;
        if self.stream_requested {
            poll_register(bus, 0x70180 + pipe.offset(), 1 << 31, 0, 0)?;
            update_phy(bus, 0x70008 + pipe.offset(), 1 << 31, 0)?;
            poll_register(bus, 0x70008 + pipe.offset(), 3 << 30, 0, 75_000_000)?;
            if self.vrr_guardband.is_some() {
                bus.write(0x60420 + pipe.offset(), 0).map_err(super::intel_c10_bus::Error::Io)?;
                let _ = poll_register(bus, 0x6042c + pipe.offset(), 1 << 27, 0, 50_000_000);
                bus.write(0x60a70 + pipe.offset(), 0).map_err(super::intel_c10_bus::Error::Io)?;
            }
            update_phy(bus, 0x60400 + pipe.offset(), 1 << 31, 0)?;
            self.stream_requested = false;
            self.stream_running = false;
        }
        Ok(())
    }

    /// Change the SST timing while keeping the trained link and PHY clock.
    pub fn retime_stream<B: Bus>(&mut self, bus: &mut B, mode: &super::intel_display_timing::DpMode)
        -> Result<u32, TrainFault<B::Fault>> {
        let pipe = self.transport.ok_or(TrainFault::Aux(Error::Unavailable))?;
        // Validate the new link budget before blanking the active plane.
        let link = self.link().ok_or(TrainFault::Aux(Error::Unavailable))?;
        if link.stream_m_n(mode.mode.pixel_clock_hz,8) != Some(mode.stream_m_n) {
            return Err(TrainFault::Aux(Error::Size));
        }
        self.stop_stream(bus,pipe).map_err(TrainFault::Phy)?;
        self.prepare_stream(bus,pipe,mode).map_err(TrainFault::Aux)?;
        self.start_stream(bus).map_err(TrainFault::Phy)
    }

    pub fn stop_transport<B: Bus>(&mut self, bus: &mut B)
        -> Result<(), super::intel_c10_bus::Error<B::Fault>> {
        use super::intel_c10_bus::poll_register;
        if self.port.display30 {
            let _ = super::intel_dmc::suspend_dc6(bus);
        }
        if self.port.edp {
            let _ = update_phy(bus, PP_CONTROL, EDP_BLC_ENABLE, 0);
        }
        if let Some(pipe) = self.transport {
            let base = self.port.base();
            let ddi = self.port.ddi_buf_ctl();
            let d2d = self.port.d2d_reg();
            self.stop_stream(bus,pipe)?;
            poll_register(bus, 0x70008 + pipe.offset(), 3 << 30, 0, 0)?;
            update_phy(bus, ddi, 1 << 31, 0)?;
            poll_register(bus, base, 1 << 7, 1 << 7, 10_000_000)?;
            update_phy(bus, 0x60540 + pipe.offset(), 1 << 31, 0)?;
            update_phy(bus, d2d, 1 << 29, 0)?;
            poll_register(bus, d2d, 1 << 28, 0, 1_000_000)?;
            update_phy(bus, 0x46140 + pipe.offset() / 0x400, 0xf0000000, 0)?;
            self.transport = None;
        }
        self.stop_clock(bus)?;
        if self.port.edp {
            let _ = update_phy(bus, PP_CONTROL, PANEL_POWER_ON | EDP_BLC_ENABLE, 0);
            let _ = poll_register(bus, PP_STATUS, PP_ON, 0, 600_000_000);
        }
        for mask in [1 << 13, 1 << 3] {
            if self.power_requests & mask != 0 {
                update_phy(bus, 0x45404, mask, 0)?;
                self.power_requests &= !mask;
            }
        }
        Ok(())
    }
}

/// Intel Display 14/20/30 plane watermarks across all six memory-latency levels
/// (`WM0..WM5`), SAGV, and transition registers. Programming `WM1..WM5` lets the
/// display engine tolerate LP/self-refresh latencies and unlock Package C2/C6/C8.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaneWatermarks {
    pub levels: [u32; 6],
    pub sagv: u32,
    pub sagv_trans: u32,
    pub trans: u32,
}

/// Compute `LNL_PKG_C_LATENCY` (`0x46460`) for Display 20/30 from the fused
/// LP0..LP5 memory read latencies (applying `WaWmMemoryReadLatency` +6 us when LP0==0).
pub fn pkg_c_latency(lp0_lp1: u32, lp2_lp3: u32, lp4_lp5: u32) -> u32 {
    let raw = [
        lp0_lp1 & 0x1fff,
        (lp0_lp1 >> 16) & 0x1fff,
        lp2_lp3 & 0x1fff,
        (lp2_lp3 >> 16) & 0x1fff,
        lp4_lp5 & 0x1fff,
        (lp4_lp5 >> 16) & 0x1fff,
    ];
    let bump = if raw[0] == 0 { 6 } else { 0 };
    let mut max_lat = if raw[0] == 0 { 6 } else { raw[0] };
    for &l in &raw[1..] {
        if l != 0 {
            max_lat = max_lat.max(l.saturating_add(bump));
        }
    }
    max_lat.saturating_add(4).min(0x1fff)
}

pub fn compute_lp_watermarks(
    lp0_lp1: u32,
    lp2_lp3: u32,
    lp4_lp5: u32,
    block_time: u32,
    mode: &super::intel_display_timing::DpMode,
    layout: super::intel_c10_bus::PlaneLayout,
    allocation: u32,
) -> Option<PlaneWatermarks> {
    use super::intel_c10_bus::PlaneLayout;
    let raw = [
        lp0_lp1 & 0x1fff,
        (lp0_lp1 >> 16) & 0x1fff,
        lp2_lp3 & 0x1fff,
        (lp2_lp3 >> 16) & 0x1fff,
        lp4_lp5 & 0x1fff,
        (lp4_lp5 >> 16) & 0x1fff,
    ];
    // WaWmMemoryReadLatency: Display 14+ firmware can report 0 us for LP0;
    // match Linux adjust_wm_latency() by adding 6 us to LP0 and every nonzero LP level.
    let mut lat = raw;
    if raw[0] == 0 {
        lat[0] = 6;
        for l in &mut lat[1..] {
            if *l != 0 {
                *l = l.saturating_add(6);
            }
        }
    }
    let wm_for = |delay: u32| match layout {
        PlaneLayout::Linear => mode.timings.linear_watermark(delay, allocation),
        PlaneLayout::Tile4 => mode.timings.tile4_watermark(delay, allocation),
    };
    let wm0 = wm_for(lat[0])?;
    let mut levels = [wm0, 0, 0, 0, 0, 0];
    let mut prev_blocks = wm0 & 0x1fff;
    let mut prev_lines = (wm0 >> 14) & 0x1fff;
    for i in 1..6 {
        if lat[i] == 0 {
            break;
        }
        let Some(cand) = wm_for(lat[i]) else {
            break;
        };
        let blocks = (cand & 0x1fff).max(prev_blocks);
        let lines = ((cand >> 14) & 0x1fff).max(prev_lines);
        let fits = match layout {
            PlaneLayout::Linear => blocks + blocks.div_ceil(10) <= allocation,
            PlaneLayout::Tile4 => blocks < allocation,
        };
        if !fits || lines > 0x1fff || blocks > 0x1fff {
            break;
        }
        levels[i] = (1 << 31) | (lines << 14) | blocks;
        prev_blocks = blocks;
        prev_lines = lines;
    }
    let sagv = if block_time == 0 {
        0
    } else {
        wm_for(lat[0].saturating_add(block_time))?
    };
    let transition = |wm: u32| {
        let selected = (wm & 0x1fff).saturating_sub(1);
        let tile_min = if layout == PlaneLayout::Tile4 {
            2 * ((mode.mode.width * 16).div_ceil(512) + 1)
        } else {
            0
        };
        let blocks = selected.max(tile_min) + 15;
        if wm != 0 && blocks < allocation {
            (1 << 31) | blocks
        } else {
            0
        }
    };
    Some(PlaneWatermarks {
        levels,
        sagv,
        sagv_trans: transition(sagv),
        trans: transition(wm0),
    })
}

/// Intel Display 14 PSR2 Selective Update (SU) tracking parameters computed from
/// the per-frame panel RFB delta (`DamageRegion`), 4-scanline aligned for
/// `PSR2_MAN_TRK_CTL` and `PLANE_SEL_FETCH_*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Psr2SelectiveUpdate {
    pub su_y_start: u32,
    pub su_y_end: u32,
    pub plane_rect: aluminos_scene::DamageRect,
    pub full_frame: bool,
}

impl Psr2SelectiveUpdate {
    pub fn from_damage(damage: aluminos_scene::DamageRegion, width: u32, height: u32) -> Option<Self> {
        if width == 0 || height == 0 || damage.is_clean() {
            return None;
        }
        let full = aluminos_scene::DamageRect::new(0, 0, width, height);
        if damage.is_full() {
            return Some(Self { su_y_start: 0, su_y_end: height, plane_rect: full, full_frame: true });
        }
        let rect = damage.bounding_rect(width, height)?;
        let aligned_y0 = rect.y & !3;
        let aligned_y1 = rect.bottom().saturating_add(3).min(height) & !3;
        let su_y_end = if aligned_y1 <= aligned_y0 { height } else { aligned_y1 };
        let full_frame = aligned_y0 == 0 && su_y_end == height && rect.x == 0 && rect.width == width;
        Some(Self {
            su_y_start: aligned_y0,
            su_y_end,
            plane_rect: aluminos_scene::DamageRect::new(
                rect.x,
                aligned_y0,
                rect.width,
                su_y_end - aligned_y0,
            ),
            full_frame,
        })
    }
}
