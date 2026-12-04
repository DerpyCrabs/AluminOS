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
pub struct Port { index: u32, aux: u32, legacy: bool }

/// Ownership acquired for one physical DP connection. Keep this with the
/// scanout until its planes and link have stopped, then release in reverse order.
#[must_use]
pub struct Connection {
    port: Port,
    pub caps: [u8; 16],
    max_lanes: u8,
    aux_power: bool,
    phy_owned: bool,
    port_power: bool,
    power_requests: u32,
    clock_owned: bool,
    stream_requested: bool,
    stream_running: bool,
    plane_armed: bool,
    scaler_active: bool,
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
        let aux = 0x16f210 + self.port.aux * 0x200;
        let port = 0x16f200 + self.port.index * 0x200;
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
    pub fn from_vbt(dvo: u8, aux: u8, legacy: bool) -> Option<Self> {
        let index = match dvo { 13 => 0, 15 => 1, 17 => 2, 19 => 3, _ => return None };
        let aux = match aux { 0x60 => 0, 0x70 => 1, 0x80 => 2, 0x90 => 3, _ => return None };
        Some(Self { index, aux, legacy })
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

    pub fn with_sink<B: Bus, T>(self, bus: &mut B,
        operation: impl FnOnce(&mut B, &Connection) -> Result<T,Error<B::Fault>>)
        -> Result<Option<T>, Error<B::Fault>> {
        let Some(mut connection) = self.connect(bus)? else { return Ok(None); };
        let result = operation(bus, &connection);
        connection.release(bus)?;
        result.map(Some)
    }

    pub fn connect<B: Bus>(self, bus: &mut B) -> Result<Option<Connection>, Error<B::Fault>> {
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
        let port = 0x16f200 + self.index * 0x200;
        let aux = 0x16f210 + self.aux * 0x200;
        let original = bus.read(port).map_err(Error::Io)?;
        if original == u32::MAX { return Err(Error::Unavailable); }
        let mut connection = Connection {
            port: self, caps: [0;16], max_lanes: 0, aux_power: false, phy_owned: false, port_power: false, power_requests: 0, clock_owned: false, stream_requested: false, stream_running: false, plane_armed: false, scaler_active: false, surface_format: None, transport: None,
        };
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

    /// E-DDC segment/offset writes followed by 16-byte I2C-over-AUX reads.
    /// Finish even an interrupted MOT sequence with an address-only STOP.
    pub fn edid_block<B: Bus>(self,bus:&mut B,block:u8)->Result<[u8;128], Error<B::Fault>> {
        if block >= 16 { return Err(Error::Size); }
        if block >= 2 {
            self.i2c(bus, &[0,0,0x30,0,block/2], &mut [])?;
        }
        let mut bytes = [0;128];
        let result = (|| {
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

    /// One AUX message with an already powered, owned DP-alt PHY.
    pub fn exchange<B: Bus>(self, bus: &mut B, send: &[u8], recv: &mut [u8])
        -> Result<usize, Error<B::Fault>> {
        if !(1..=20).contains(&send.len()) || !(1..=20).contains(&recv.len()) { return Err(Error::Size); }
        let ctl = 0x16f210 + self.aux * 0x200;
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
        self.write(0x107, &[0, 1])?; // Fixed timing, ANSI 8b/10b link coding.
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
        let reg = 0x16f240 + self.connection.port.index * 0x200;
        let mut bus = super::intel_c10_bus::MessageBus::new(self.bus, reg);
        super::intel_c20::set_four_lane_levels(&mut bus, swing, emphasis).map_err(TrainFault::Phy)?;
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
    pub fn prepare_stream<B: Bus>(&self, bus: &mut B, pipe: super::intel_display_timing::Pipe,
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
        let clock = bus.read(0x16f260 + self.port.index * 0x200).map_err(Error::Io)?;
        if clock == u32::MAX || clock & (1 << 30) == 0 { return Err(Error::Unavailable); }
        // TC1..4 clock sources are PHY F..I, while the DDI function
        // selector uses port TC1..4. They have distinct hardware encodings.
        let clock_reg = match pipe {
            super::intel_display_timing::Pipe::A => 0x46140,
            super::intel_display_timing::Pipe::B => 0x46144,
        };
        bus.write(clock_reg, (6 + self.port.index) << 28).map_err(Error::Io)?;
        for (reg,value) in mode.timings.registers(pipe) {
            bus.write(reg,value).map_err(Error::Io)?;
        }
        for (reg,value) in [0x60030,0x60034,0x60040,0x60044].into_iter().zip(expected) {
            bus.write(reg + offset,value).map_err(Error::Io)?;
        }
        // RGB, eight bits per component, synchronous stream clock.
        bus.write(0x60410 + offset, 0x21).map_err(Error::Io)?;
        let lanes = (self.caps[2] & 31).min(self.max_lanes);
        let function = ((4 + self.port.index) << 27) | (2 << 24)
            | (u32::from(mode.mode.hsync_positive) << 16)
            | (u32::from(mode.mode.vsync_positive) << 17)
            | (u32::from(lanes - 1) << 1);
        bus.write(0x60400 + offset,function).map_err(Error::Io)
    }
}

/// C20 clock sequencing for an owned four-lane DP-alt port. After admission
/// the caller keeps the connection until stop_clock succeeds, including when
/// programming fails between the reset and PLL acknowledgement.
impl Connection {
    pub fn start_clock<B: Bus>(&mut self, bus: &mut B)
        -> Result<(), super::intel_c10_bus::Error<B::Fault>> {
        use super::intel_c10_bus::{Error as E, MessageBus, poll_register};
        let rate = self.caps[1];
        if self.max_lanes != 4 || self.caps[2] & 31 != 4 ||
            !matches!(rate, 0x06 | 0x0a | 0x14 | 0x1e) { return Err(E::Address); }
        let base = 0x16f200 + self.port.index * 0x200;
        let ddi = 0x64300 + self.port.index * 0x100;
        poll_register(bus, ddi, 1 << 31, 0, 0)?;
        poll_register(bus, base, 1 << 6, 1 << 6, 0)?;
        poll_register(bus, base + 0x60, 0xff000000, 0, 0)?;
        poll_register(bus, 0x46070, 3 << 30, 3 << 30, 0)?;
        self.clock_owned = true;
        for lane in 0..2 {
            update_phy(bus, base + 0x58 + lane * 4, 0xffffff, 0xa000)?;
        }
        update_phy(bus, base, 1 << 16, 0)?;
        update_phy(bus, base + 0x60, 0xf503, 0x8400)?;
        poll_register(bus, base, 1 << 24, 1 << 24, 1_000_000)?;
        update_phy(bus, base + 4, 3 << 30, 3 << 30)?;
        poll_register(bus, base + 4, 3 << 28, 3 << 28, 1_000_000)?;
        update_phy(bus, base + 0x60, 0x22000000, 0x20000000)?;
        poll_register(bus, base + 0x60, 0x11000000, 0x10000000, 1_000_000)?;
        set_lane_power(bus, base, 2)?;
        update_phy(bus, base + 4, 0xf0, 0x20)?;
        update_phy(bus, base + 8, 0xff0f, 0)?;
        update_phy(bus, base + 4, 3 << 30, 0)?;
        poll_register(bus, base + 4, 3 << 28, 0, 15_000_000)?;
        set_lane_power(bus, base, 2)?;
        let mut sideband = MessageBus::new(bus, base + 0x40);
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
        bus.write(ddi + 0x30, u32::from(rate) * 27_000).map_err(E::Io)?;
        update_phy(bus, base + 0x60, 0x88000000, 0x80000000)?;
        poll_register(bus, base + 0x60, 0x44000000, 0x40000000, 3_200_000)?;
        Ok(())
    }

    pub fn stop_clock<B: Bus>(&mut self, bus: &mut B)
        -> Result<(), super::intel_c10_bus::Error<B::Fault>> {
        use super::intel_c10_bus::poll_register;
        if !self.clock_owned { return Ok(()); }
        let base = 0x16f200 + self.port.index * 0x200;
        poll_register(bus, 0x64300 + self.port.index * 0x100, 1 << 31, 0, 0)?;
        update_phy(bus, base + 4, 3 << 30, 0)?;
        poll_register(bus, base + 4, 3 << 28, 0, 15_000_000)?;
        set_lane_power(bus, base, 9)?;
        update_phy(bus, base + 0x60, 0xaa000000, 0)?;
        poll_register(bus, base + 0x60, 0x55000000, 0, 3_200_000)?;
        update_phy(bus, base + 0x60, 0xf403, 0)?;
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
        let base = 0x16f200 + self.port.index * 0x200;
        let ddi = 0x64300 + self.port.index * 0x100;
        {
            // Type-C needs PG2 on either route; pipe B additionally needs PG7.
            let wells:&[(u32,u32)]=match pipe {
                super::intel_display_timing::Pipe::A=>&[(3,25)],
                super::intel_display_timing::Pipe::B=>&[(3,25),(13,20)],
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
            (0x70008 + pipe.offset(), 3 << 30), (base, 3 << 28)] {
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
        update_phy(bus, base, 1 << 29, 1 << 29).map_err(|e| Port(TrainFault::Phy(e)))?;
        poll_register(bus, base, 1 << 28, 1 << 28, 100_000).map_err(|e| Port(TrainFault::Phy(e)))?;
        super::intel_c20::set_four_lane_levels(&mut MessageBus::new(bus, base + 0x40), 0, 0)
            .map_err(|e| Port(TrainFault::Phy(e)))?;
        update_phy(bus, base, (3 << 18) | (1 << 16) | (1 << 11) | 14, 6)
            .map_err(|e| Port(TrainFault::Phy(e)))?;
        update_phy(bus, ddi, (1 << 31) | 14, (1 << 31) | 6).map_err(|e| Port(TrainFault::Phy(e)))?;
        poll_register(bus, base, 1 << 7, 0, 10_000_000).map_err(|e| Port(TrainFault::Phy(e)))?;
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
        bus.write(0x70030 + offset, 0).map_err(E::Io)?;
        super::intel_c10_bus::configure_pipe_chicken(bus, pipe)?;
        super::intel_c10_bus::write_pipe_misc2_bubble(bus, pipe, false)?;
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
        update_phy(bus, 0x604e0 + offset, 1 << 4, 1 << 15)?;
        self.stream_requested = true;
        update_phy(bus, 0x60400 + offset, 0, 1 << 31)?;
        update_phy(bus, 0x70008 + offset, 0, 1 << 31)?;
        poll_register(bus, 0x70008 + offset, 3 << 30, 3 << 30, 50_000_000)?;
        let frame_reg = 0x70040 + offset;
        let frame = poll_register(bus, frame_reg, 0, 0, 0)?;
        poll_register(bus, frame_reg, 1, (frame ^ 1) & 1, 75_000_000)?;
        let first = poll_register(bus, 0x70048 + offset, 0, 0, 0)?;
        poll_register(bus, frame_reg, 1, frame & 1, 75_000_000)?;
        let second = poll_register(bus, 0x70048 + offset, 0, 0, 0)?;
        self.stream_running = true;
        Ok(second.wrapping_sub(first))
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
        use super::intel_c10_bus::{Error as E, PlaneLayout, ScalerPlan, aspect_fit, poll_register, write_plane_scaler};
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
        if !self.plane_armed {
            poll_register(bus, 0x4438c, 1 << 31, 0, 0)?; // independent DBUF banks
            poll_register(bus, 0x70180 + offset, 1 << 31, 0, 0)?;
        }
        let same_layout=self.surface_format.is_some_and(|(old,stride,_,old_surface)|old==layout && stride==pitch && old_surface==surface);
        // Display 14 forbids async page flips while a plane scaler is bound.
        let asynchronous=immediate && same_layout && scaled.is_none();
        let (control,stride)=layout.registers_with_order(pitch,asynchronous,surface.rgbx).ok_or(E::Address)?;
        if !same_layout {
            let size = ((surface.height - 1) << 16) | (surface.width - 1);
            let latency=bus.read(0x45780).map_err(E::Io)? & 0x1fff;
            // WaWmMemoryReadLatency: display 14 firmware can omit the
            // six-microsecond read latency from the level-zero response.
            let latency=if latency==0 {6} else {latency};
            let block_time=bus.read(0x4578c).map_err(E::Io)? & 0x1fff;
            let allocation=2003;
            let watermark_for=|delay|match layout {
                PlaneLayout::Linear=>mode.timings.linear_watermark(delay,allocation),
                PlaneLayout::Tile4=>mode.timings.tile4_watermark(delay,allocation),
            };
            let watermark=watermark_for(latency).ok_or(E::Address)?;
            let sagv=if block_time==0 {0} else {
                watermark_for(latency+block_time).ok_or(E::Address)?
            };
            // Linear transition threshold uses WM0's blocks plus the MTL
            // minimum (4) and transition allocation (10), without line count.
            let transition=|wm:u32| {
                let selected=(wm & 0x1fff).saturating_sub(1);
                let tile_min=if layout==PlaneLayout::Tile4 {2*((mode.mode.width*16).div_ceil(512)+1)} else {0};
                let blocks=selected.max(tile_min)+15;
                if wm!=0 && blocks<allocation {(1<<31)|blocks} else {0}
            };
            update_phy(bus, 0x7003c + offset, 0x01ffdfef, 0x0103ca48)?;
            update_phy(bus, 0x7026c + offset, 0, 1 << 19)?;
            let ddb_start = pipe.index() * 2048;
            let ddb_cfg = ((ddb_start + allocation - 1) << 16) | ddb_start;
            for (register,value) in [(0x45270 + offset / 0x400,mode.timings.line_time().ok_or(E::Address)?),
                (0x7027c + offset,ddb_cfg),(0x70258 + offset,sagv),(0x7025c + offset,transition(sagv)),
                (0x70268 + offset,transition(watermark)),(0x70240 + offset,watermark),(0x701cc + offset,1 << 13),
                (0x70188 + offset,stride),(0x7018c + offset,0),(0x70190 + offset,size),(0x701a4 + offset,0)] {
                bus.write(register,value).map_err(E::Io)?;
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
        self.plane_armed=true;
        bus.write(0x7019c + offset,address).map_err(E::Io)?;
        self.surface_format=Some((layout,pitch,asynchronous,surface));
        Ok(())
    }
    pub fn poll_linear<B: Bus>(bus: &mut B, pipe:super::intel_display_timing::Pipe, address:u32) -> Result<Option<u64>,super::intel_c10_bus::Error<B::Fault>> {
        use super::intel_c10_bus::{poll_register,frame_timestamp_ns};
        let live=poll_register(bus,0x701ac+pipe.offset(),0,0,0)?;
        if live & 0xfffff000 != address {return Ok(None);}
        frame_timestamp_ns(bus,pipe).map(Some)
    }
    pub fn present_linear<B: Bus>(&mut self, bus: &mut B, mode: &super::intel_display_timing::DpMode,
        address:u32)->Result<u64,super::intel_c10_bus::Error<B::Fault>> {
        self.arm_linear(bus,mode,address)?;
        let pipe=self.transport.ok_or(super::intel_c10_bus::Error::Active)?;
        super::intel_c10_bus::poll_register(bus,0x701ac+pipe.offset(),0xfffff000,address,75_000_000)?;
        super::intel_c10_bus::frame_timestamp_ns(bus,pipe)
    }

    fn stop_stream<B: Bus>(&mut self, bus: &mut B, pipe: super::intel_display_timing::Pipe)
        -> Result<(), super::intel_c10_bus::Error<B::Fault>> {
        use super::intel_c10_bus::poll_register;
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
        if self.stream_requested {
            poll_register(bus, 0x70180 + pipe.offset(), 1 << 31, 0, 0)?;
            update_phy(bus, 0x70008 + pipe.offset(), 1 << 31, 0)?;
            poll_register(bus, 0x70008 + pipe.offset(), 3 << 30, 0, 75_000_000)?;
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
        if let Some(pipe) = self.transport {
            let base = 0x16f200 + self.port.index * 0x200;
            let ddi = 0x64300 + self.port.index * 0x100;
            self.stop_stream(bus,pipe)?;
            poll_register(bus, 0x70008 + pipe.offset(), 3 << 30, 0, 0)?;
            update_phy(bus, ddi, 1 << 31, 0)?;
            poll_register(bus, base, 1 << 7, 1 << 7, 10_000_000)?;
            update_phy(bus, 0x60540 + pipe.offset(), 1 << 31, 0)?;
            update_phy(bus, base, 1 << 29, 0)?;
            poll_register(bus, base, 1 << 28, 0, 1_000_000)?;
            update_phy(bus, 0x46140 + pipe.offset() / 0x400, 0xf0000000, 0)?;
            self.transport = None;
        }
        self.stop_clock(bus)?;
        for mask in [1 << 13, 1 << 3] {
            if self.power_requests & mask != 0 {
                update_phy(bus, 0x45404, mask, 0)?;
                self.power_requests &= !mask;
            }
        }
        Ok(())
    }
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
