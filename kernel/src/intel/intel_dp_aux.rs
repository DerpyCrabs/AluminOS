//! Intel DisplayPort AUX bus and display owner adapters.
use super::intel_c10_bus::{Error as PhyError, PlaneLayout, PlaneSurface};
use super::intel_display_timing::{DpMode, Pipe};
use super::intel_guc_upload::Bus;
use crate::derpl_bridge::intel_dp_aux as dp;
use aluminos_display::displayport::{Link, ReadError, TrainingError};
use aluminos_scene::{DamageRect, DamageRegion};
use core::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    Io(E),
    Unavailable,
    Busy,
    Size,
    Status(u32),
    Timeout,
}

#[derive(Debug)]
pub enum TrainFault<E> {
    Aux(Error<E>),
    Phy(PhyError<E>),
    Reply(ReadError<Error<E>>),
    Configuration,
}

// The callback borrows the bus for one synchronous call. Keep the concrete
// bus fault on this side so callers can recover it without encoding it.
fn access<'a, B: Bus>(
    bus: &'a mut B,
    error: &'a mut Option<B::Fault>,
) -> impl FnMut(u32, u32, u32) -> dp::Sample + 'a {
    move |op, reg, value| {
        let result = match op {
            0 => bus.read(reg).map(u64::from),
            1 => bus.write(reg, value).map(|()| 0),
            2 => Ok(bus.now_ns()),
            3 => {
                bus.relax();
                Ok(0)
            }
            _ => return dp::Sample { value: 0, fault: 1 },
        };
        match result {
            Ok(value) => dp::Sample { value, fault: 0 },
            Err(e) => {
                *error = Some(e);
                dp::Sample { value: 0, fault: 1 }
            }
        }
    }
}

struct Failure<E> {
    fault: dp::Fault,
    io: Option<E>,
}

impl<E> Failure<E> {
    fn check(fault: dp::Fault, io: Option<E>) -> Result<(), Self> {
        if fault.code == 0 { Ok(()) } else { Err(Self { fault, io }) }
    }

    fn aux(self) -> Error<E> {
        match self.fault.code {
            dp::IO => self.io.map_or(Error::Unavailable, Error::Io),
            dp::BUSY => Error::Busy,
            dp::SIZE | dp::BOUNDS => Error::Size,
            dp::STATUS => Error::Status(self.fault.detail),
            dp::TIMEOUT => Error::Timeout,
            _ => Error::Unavailable,
        }
    }

    fn phy(self) -> PhyError<E> {
        let f = self.fault;
        match f.code {
            dp::IO => self.io.map_or(PhyError::Unavailable(f.reg), PhyError::Io),
            dp::CLOCK => PhyError::Clock,
            dp::TIMEOUT => PhyError::Timeout {
                register: f.reg,
                mask: f.mask,
                expected: f.expected,
                observed: f.detail,
            },
            dp::RESPONSE => PhyError::Response(f.detail),
            dp::ADDRESS => PhyError::Address,
            dp::ACTIVE | dp::BUSY => PhyError::Active,
            _ => PhyError::Unavailable(f.detail),
        }
    }

    fn train(self) -> TrainFault<E> {
        match self.fault.code {
            dp::CONFIG => TrainFault::Configuration,
            dp::NACK => TrainFault::Reply(ReadError::Nack),
            dp::DEFER => TrainFault::Reply(ReadError::Defer),
            dp::INVALID => TrainFault::Reply(ReadError::InvalidReply),
            dp::BOUNDS => TrainFault::Reply(ReadError::Bounds),
            dp::STATUS => TrainFault::Reply(ReadError::Transport(self.aux())),
            dp::CLOCK | dp::RESPONSE | dp::ADDRESS | dp::ACTIVE => TrainFault::Phy(self.phy()),
            dp::TIMEOUT if self.fault.reg != 0 => TrainFault::Phy(self.phy()),
            _ => TrainFault::Aux(self.aux()),
        }
    }
}

fn panel_level() -> (bool, u32) {
    #[cfg(not(test))]
    {
        use super::intel_backlight;
        (intel_backlight::is_available(), intel_backlight::current_nits())
    }
    #[cfg(test)]
    {
        (false, 0)
    }
}

fn report_level(light: dp::Light) {
    #[cfg(not(test))]
    if light.valid {
        super::intel_backlight::mark_available(light.applied / 1000);
    }
    #[cfg(test)]
    let _ = light;
}

#[derive(Clone, Copy)]
pub struct Port {
    dvo: u8,
    aux: u8,
    legacy: bool,
    display30: bool,
    lane_reversal: bool,
    ctl: u32,
    ddi: u8,
    channel: u8,
}

impl Port {
    #[allow(dead_code, reason = "Shorthand exercised by host display tests")]
    pub fn from_vbt(dvo: u8, aux: u8, legacy: bool) -> Option<Self> {
        Self::from_vbt_for(dvo, aux, legacy, false)
    }

    pub fn from_vbt_for(dvo: u8, aux: u8, legacy: bool, display30: bool) -> Option<Self> {
        let route = dp::route(dvo.into(), aux.into(), legacy, display30, false);
        (route.base != 0).then_some(Self {
            dvo,
            aux,
            legacy,
            display30,
            lane_reversal: false,
            ctl: route.aux,
            ddi: route.index as u8,
            channel: route.channel as u8,
        })
    }

    pub const fn with_lane_reversal(mut self, lane_reversal: bool) -> Self {
        self.lane_reversal = lane_reversal;
        self
    }

    pub fn with_sink<B: Bus, T>(
        self,
        bus: &mut B,
        operation: impl FnOnce(&mut B, &Connection) -> Result<T, Error<B::Fault>>,
    ) -> Result<Option<T>, Error<B::Fault>> {
        let Some(mut connection) = self.connect(bus)? else { return Ok(None) };
        let result = operation(bus, &connection);
        connection.release(bus)?;
        result.map(Some)
    }

    pub fn connect<B: Bus>(self, bus: &mut B) -> Result<Option<Connection>, Error<B::Fault>> {
        let ddi = self.ddi as usize;
        let channel = self.channel as usize;
        for slot in &PENDING[ddi] {
            Lease::recover(bus, slot)?;
        }
        for row in &PENDING {
            Lease::recover(bus, &row[channel])?;
        }
        let (known, nits) = panel_level();
        let mut io = None;
        let state = dp::acquire(
            &mut access(bus, &mut io),
            self.dvo.into(),
            self.aux.into(),
            self.legacy,
            self.display30,
            self.lane_reversal,
            known,
            nits,
        );
        // Acquisition can return a live key if its own rollback failed.
        let lease = Lease { key: state.key, pending: &PENDING[ddi][channel] };
        if state.error.code == dp::ABSENT {
            return Ok(None);
        }
        Failure::check(state.error, io).map_err(Failure::aux)?;
        report_level(state.light);
        let mut caps = [0; 16];
        caps.copy_from_slice(&state.caps.bytes[..16]);
        Ok(Some(Connection { lease, caps }))
    }

    pub fn edid_block<B: Bus>(self, bus: &mut B, block: u8) -> Result<[u8; 128], Error<B::Fault>> {
        let mut io = None;
        let result = dp::edid_block(&mut access(bus, &mut io), self.ctl, block.into());
        Failure::check(result.error, io).map_err(Failure::aux)?;
        Ok(result.bytes)
    }

    #[allow(dead_code, reason = "Raw AUX interface exercised by host display tests")]
    pub fn exchange<B: Bus>(
        self,
        bus: &mut B,
        send: &[u8],
        recv: &mut [u8],
    ) -> Result<usize, Error<B::Fault>> {
        let mut tx = dp::Packet::default();
        tx.bytes.get_mut(..send.len()).ok_or(Error::Size)?.copy_from_slice(send);
        tx.len = send.len() as u32;
        let capacity = recv.len().try_into().map_err(|_| Error::Size)?;
        let mut io = None;
        let reply = dp::exchange(&mut access(bus, &mut io), self.ctl, tx, capacity);
        Failure::check(reply.error, io).map_err(Failure::aux)?;
        let count = reply.data.len as usize;
        recv[..count].copy_from_slice(&reply.data.bytes[..count]);
        Ok(count)
    }
}

// A bus is borrowed only while running a command. If the owner goes away
// before release succeeds, pass its key to the next owner of either resource.
// The registry excludes any second lease on that DDI or AUX channel.
static PENDING: [[AtomicU64; 5]; 5] = [const { [const { AtomicU64::new(0) }; 5] }; 5];

struct Lease {
    key: u64,
    pending: &'static AtomicU64,
}

impl Drop for Lease {
    fn drop(&mut self) {
        if self.key != 0 {
            self.pending.store(self.key, Ordering::Release);
        }
    }
}

impl Lease {
    fn recover<B: Bus>(bus: &mut B, pending: &'static AtomicU64) -> Result<(), Error<B::Fault>> {
        let key = pending.swap(0, Ordering::AcqRel);
        if key == 0 {
            return Ok(());
        }
        let mut lease = Self { key, pending };
        let state = dp::inspect(key);
        if state.trained || state.clock || state.requests != 0 {
            lease.execute(bus, command(dp::STOP)).map_err(Failure::aux)?;
        }
        lease.release(bus)
    }

    fn execute<B: Bus>(&self, bus: &mut B, cmd: dp::Command) -> Result<dp::Completion, Failure<B::Fault>> {
        let mut io = None;
        let out = dp::execute(&mut access(bus, &mut io), self.key, cmd);
        Failure::check(out.state.error, io)?;
        Ok(out)
    }

    fn release<B: Bus>(&mut self, bus: &mut B) -> Result<(), Error<B::Fault>> {
        if self.key != 0 {
            self.execute(bus, command(dp::RELEASE)).map_err(Failure::aux)?;
            self.key = 0;
        }
        Ok(())
    }
}

fn command(op: u32) -> dp::Command {
    dp::Command { op, ..Default::default() }
}

fn mode_args(mode: &DpMode) -> dp::Mode {
    let m = mode.mode;
    let [data_m, data_n, link_m, link_n] = mode.stream_m_n;
    dp::Mode {
        width: m.width,
        height: m.height,
        hz: m.pixel_clock_hz,
        htotal: m.htotal,
        hs: m.hsync_start,
        he: m.hsync_end,
        vtotal: m.vtotal,
        vs: m.vsync_start,
        ve: m.vsync_end,
        hpos: m.hsync_positive,
        vpos: m.vsync_positive,
        ratios: dp::Ratios { data_m, data_n, link_m, link_n },
    }
}

/// Keep ownership until the planes and transport have stopped, then release on the same bus.
#[must_use]
pub struct Connection {
    lease: Lease,
    #[allow(dead_code, reason = "Raw capabilities for host display tests")]
    pub caps: [u8; 16],
}

impl Connection {
    pub fn pipe(&self) -> Option<Pipe> {
        match dp::inspect(self.lease.key).pipe {
            0 => Some(Pipe::A),
            1 => Some(Pipe::B),
            _ => None,
        }
    }

    pub fn stream_running(&self) -> bool {
        dp::inspect(self.lease.key).running
    }

    pub fn link(&self) -> Option<Link> {
        let link = dp::inspect(self.lease.key).link;
        Link::from_dpcd(link.rate as u8, link.lanes as u8)
    }

    pub fn release<B: Bus>(&mut self, bus: &mut B) -> Result<(), Error<B::Fault>> {
        self.lease.release(bus)
    }

    pub fn symbol_errors<B: Bus>(&self, bus: &mut B) -> Result<[Option<u16>; 4], TrainFault<B::Fault>> {
        let out = self.lease.execute(bus, command(dp::SYMBOLS)).map_err(Failure::train)?;
        Ok(out.symbols.map(|count| u16::try_from(count).ok()))
    }

    #[allow(dead_code, reason = "Individual setup stages exercised by host display tests")]
    pub fn prepare_stream<B: Bus>(
        &mut self,
        bus: &mut B,
        pipe: Pipe,
        mode: &DpMode,
    ) -> Result<(), Error<B::Fault>> {
        let cmd = dp::Command { pipe: pipe.index(), mode: mode_args(mode), ..command(dp::PREPARE) };
        self.lease.execute(bus, cmd).map_err(Failure::aux)?;
        Ok(())
    }

    #[allow(dead_code, reason = "Individual setup stages exercised by host display tests")]
    pub fn start_clock<B: Bus>(&mut self, bus: &mut B) -> Result<(), PhyError<B::Fault>> {
        self.lease.execute(bus, command(dp::CLOCK_ON)).map_err(Failure::phy)?;
        Ok(())
    }

    #[allow(dead_code, reason = "Individual setup stages exercised by host display tests")]
    pub fn stop_clock<B: Bus>(&mut self, bus: &mut B) -> Result<(), PhyError<B::Fault>> {
        self.lease.execute(bus, command(dp::CLOCK_OFF)).map_err(Failure::phy)?;
        Ok(())
    }

    pub fn train_stream<B: Bus>(
        &mut self,
        bus: &mut B,
        pipe: Pipe,
        mode: &DpMode,
    ) -> Result<(), TrainingError<TrainFault<B::Fault>>> {
        let cmd = dp::Command { pipe: pipe.index(), mode: mode_args(mode), ..command(dp::TRAIN) };
        self.lease.execute(bus, cmd).map_err(|e| match e.fault.code {
            dp::CR => TrainingError::ClockRecovery,
            dp::EQ => TrainingError::Equalization,
            dp::INTERVAL => TrainingError::Interval,
            _ => TrainingError::Port(e.train()),
        })?;
        Ok(())
    }

    pub fn start_stream<B: Bus>(&mut self, bus: &mut B) -> Result<u32, PhyError<B::Fault>> {
        let (known, nits) = panel_level();
        let cmd = dp::Command { known, nits, ..command(dp::START) };
        let out = self.lease.execute(bus, cmd).map_err(Failure::phy)?;
        report_level(out.state.light);
        Ok(out.value as u32)
    }

    pub fn retime_stream<B: Bus>(
        &mut self,
        bus: &mut B,
        mode: &DpMode,
    ) -> Result<u32, TrainFault<B::Fault>> {
        let (known, nits) = panel_level();
        let cmd = dp::Command { known, nits, mode: mode_args(mode), ..command(dp::RETIME) };
        let out = self.lease.execute(bus, cmd).map_err(Failure::train)?;
        report_level(out.state.light);
        Ok(out.value as u32)
    }

    pub fn stop_transport<B: Bus>(&mut self, bus: &mut B) -> Result<(), PhyError<B::Fault>> {
        self.lease.execute(bus, command(dp::STOP)).map_err(Failure::phy)?;
        Ok(())
    }

    pub fn sync_cursor<B: Bus>(
        &mut self,
        bus: &mut B,
        ggtt_base: u32,
        x: i32,
        y: i32,
        visible: bool,
    ) -> Result<(), PhyError<B::Fault>> {
        let cmd =
            dp::Command { address: ggtt_base, cursor: dp::Cursor { x, y, visible }, ..command(dp::CURSOR) };
        self.lease.execute(bus, cmd).map_err(Failure::phy)?;
        Ok(())
    }

    #[allow(dead_code, reason = "Shorthand exercised by host display tests")]
    pub fn arm_linear<B: Bus>(
        &mut self,
        bus: &mut B,
        mode: &DpMode,
        address: u32,
    ) -> Result<(), PhyError<B::Fault>> {
        self.arm_linear_damage(bus, mode, address, &DamageRegion::Full)
    }

    pub fn arm_linear_damage<B: Bus>(
        &mut self,
        bus: &mut B,
        mode: &DpMode,
        address: u32,
        damage: &DamageRegion,
    ) -> Result<(), PhyError<B::Fault>> {
        self.arm_surface_damage(bus, mode, address, PlaneLayout::Linear, mode.pitch, false, damage)
    }

    #[allow(dead_code, reason = "Native extent shorthand exercised by host display tests")]
    pub fn arm_surface<B: Bus>(
        &mut self,
        bus: &mut B,
        mode: &DpMode,
        address: u32,
        layout: PlaneLayout,
        pitch: u32,
        immediate: bool,
    ) -> Result<(), PhyError<B::Fault>> {
        self.arm_surface_damage(bus, mode, address, layout, pitch, immediate, &DamageRegion::Full)
    }

    pub fn arm_surface_damage<B: Bus>(
        &mut self,
        bus: &mut B,
        mode: &DpMode,
        address: u32,
        layout: PlaneLayout,
        pitch: u32,
        immediate: bool,
        damage: &DamageRegion,
    ) -> Result<(), PhyError<B::Fault>> {
        let surface = PlaneSurface { width: mode.mode.width, height: mode.mode.height, rgbx: false };
        self.arm_surface_scaled(bus, mode, address, layout, pitch, surface, immediate, damage)
    }

    pub fn arm_surface_scaled<B: Bus>(
        &mut self,
        bus: &mut B,
        mode: &DpMode,
        address: u32,
        layout: PlaneLayout,
        pitch: u32,
        surface: PlaneSurface,
        immediate: bool,
        _damage: &DamageRegion,
    ) -> Result<(), PhyError<B::Fault>> {
        // The scanout command takes a complete surface. Selective update geometry
        // is exposed separately through Psr2SelectiveUpdate.
        let cmd = dp::Command {
            address,
            mode: mode_args(mode),
            surface: dp::Surface {
                width: surface.width,
                height: surface.height,
                pitch,
                tiled: layout == PlaneLayout::Tile4,
                rgbx: surface.rgbx,
                immediate,
            },
            ..command(dp::ARM)
        };
        self.lease.execute(bus, cmd).map_err(Failure::phy)?;
        Ok(())
    }

    #[allow(dead_code, reason = "Shorthand exercised by host display tests")]
    pub fn poll_linear<B: Bus>(
        bus: &mut B,
        pipe: Pipe,
        address: u32,
    ) -> Result<Option<u64>, PhyError<B::Fault>> {
        Self::poll_linear_for(bus, pipe, address, false)
    }

    pub fn poll_linear_for<B: Bus>(
        bus: &mut B,
        pipe: Pipe,
        address: u32,
        display30: bool,
    ) -> Result<Option<u64>, PhyError<B::Fault>> {
        let mut io = None;
        let stamp = dp::poll_linear(&mut access(bus, &mut io), pipe.index(), address, display30);
        Failure::check(stamp.error, io).map_err(Failure::phy)?;
        Ok(stamp.ready.then_some(stamp.ns))
    }

    pub fn present_linear<B: Bus>(
        &mut self,
        bus: &mut B,
        mode: &DpMode,
        address: u32,
    ) -> Result<u64, PhyError<B::Fault>> {
        let cmd = dp::Command {
            address,
            mode: mode_args(mode),
            surface: dp::Surface {
                width: mode.mode.width,
                height: mode.mode.height,
                pitch: mode.pitch,
                ..Default::default()
            },
            ..command(dp::PRESENT)
        };
        Ok(self.lease.execute(bus, cmd).map_err(Failure::phy)?.value)
    }

    pub fn retire_plane<B: Bus>(&mut self, bus: &mut B) -> Result<(), PhyError<B::Fault>> {
        self.lease.execute(bus, command(dp::RETIRE)).map_err(Failure::phy)?;
        Ok(())
    }
}

#[allow(dead_code, reason = "Standalone calculation for host display tests")]
pub type PlaneWatermarks = dp::PlaneWatermarks;

#[allow(dead_code, reason = "Standalone calculation for host display tests")]
pub fn pkg_c_latency(lp0_lp1: u32, lp2_lp3: u32, lp4_lp5: u32) -> u32 {
    dp::pkg_c_latency(lp0_lp1, lp2_lp3, lp4_lp5)
}

#[allow(dead_code, reason = "Standalone calculation for host display tests")]
pub fn compute_lp_watermarks(
    lp0_lp1: u32,
    lp2_lp3: u32,
    lp4_lp5: u32,
    block_time: u32,
    mode: &DpMode,
    layout: PlaneLayout,
    allocation: u32,
) -> Option<PlaneWatermarks> {
    let result = dp::compute_lp_watermarks(dp::MemoryTiming {
        lp01: lp0_lp1,
        lp23: lp2_lp3,
        lp45: lp4_lp5,
        block: block_time,
        width: mode.mode.width,
        htotal: mode.mode.htotal,
        hz: mode.mode.pixel_clock_hz,
        tiled: layout == PlaneLayout::Tile4,
        allocation,
    });
    (result.levels[0] != 0).then_some(result)
}

#[allow(dead_code, reason = "Standalone calculation for host display tests")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Psr2SelectiveUpdate {
    pub su_y_start: u32,
    pub su_y_end: u32,
    pub plane_rect: DamageRect,
    pub full_frame: bool,
}

#[allow(dead_code, reason = "Standalone calculation for host display tests")]
impl Psr2SelectiveUpdate {
    pub fn from_damage(damage: DamageRegion, width: u32, height: u32) -> Option<Self> {
        let mut input = dp::Damage { full: damage.is_full(), ..Default::default() };
        if let DamageRegion::Rects { rects, len } = damage {
            input.count = len.into();
            input.rects = rects.map(|r| dp::Rect { x: r.x, y: r.y, width: r.width, height: r.height });
        }
        let result = dp::psr2(input, width, height);
        let r = result.plane;
        (result.end != 0).then_some(Self {
            su_y_start: result.start,
            su_y_end: result.end,
            plane_rect: DamageRect::new(r.x, r.y, r.width, r.height),
            full_frame: result.full,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    // TC3 and TC4 use separate channels from the routing and panel tests.
    #[derive(Default)]
    struct Sink {
        regs: BTreeMap<u32, u32>,
        time: u64,
        status: u32,
        fail_release: bool,
    }

    impl Bus for Sink {
        type Fault = u32;

        fn read(&mut self, reg: u32) -> Result<u32, u32> {
            Ok(self.regs.get(&reg).copied().unwrap_or_default())
        }

        fn write(&mut self, reg: u32, mut value: u32) -> Result<(), u32> {
            match reg {
                0x16f810 if value & dp::ON != 0 => {
                    let (len, data) = match self.regs[&0x16f814] {
                        0x9000000f => (17, 0x001214c4),
                        0x90020205 => (7, self.status),
                        _ => (1, 0),
                    };
                    self.regs.insert(0x16f814, data);
                    self.regs.insert(0x16f818, 0);
                    value = dp::POWER | 0x40000000 | (len << 20);
                }
                0x16f610 if value & dp::ON != 0 => return Err(reg),
                0x16f610 | 0x16f810 if self.fail_release && value & dp::POWER == 0 => return Err(reg),
                0x16f800 => value = (value & !0x10000000) | ((value & 0x20000000) >> 1),
                0x16f804 => value = (value & !0x33000000) | ((value & 0xc0000000) >> 2),
                0x16f860 => value = (value & !0x55000000) | ((value & 0xaa000000) >> 1),
                0x16f840 | 0x16f844 => {
                    let reply = match (value >> 27) & 15 {
                        3 => 4,
                        2 => 5,
                        _ => 0,
                    };
                    self.regs.insert(reg + 8, dp::ON | (reply << 27));
                    value = 0;
                }
                0x64600 => {
                    let base = self.regs.entry(0x16f800).or_default();
                    if value & dp::ON == 0 {
                        *base |= 128;
                    } else {
                        *base &= !128;
                    }
                }
                0x45404 => value = (value & !4) | ((value & 8) >> 1),
                _ => {}
            }
            self.regs.insert(reg, value);
            Ok(())
        }

        fn now_ns(&mut self) -> u64 {
            self.time += 1000;
            self.time
        }
        fn publish(&mut self) {}
        fn relax(&mut self) {}
    }

    #[test]
    fn failed_acquisition_retains_the_key_when_rollback_fails() {
        let port = Port::from_vbt(17, 0x80, false).unwrap();
        let mut bus = Sink {
            regs: [(0x16fe50, 1 << 18), (0x161508, 4), (0x16f600, 16), (0x16e880, 3)].into(),
            fail_release: true,
            ..Default::default()
        };
        assert!(matches!(port.connect(&mut bus), Err(Error::Io(0x16f610))));
        assert_ne!(bus.regs[&0x16f610] & dp::POWER, 0);
        bus.fail_release = false;
        bus.regs.insert(0x16fe50, 0);
        assert!(matches!(port.connect(&mut bus), Ok(None)));
        assert_eq!(bus.regs[&0x16f610] & dp::POWER, 0);
        assert_eq!(bus.regs[&0x16f600], 16);
    }

    #[test]
    fn failed_training_and_dropped_link_keep_ownership_until_cleanup_succeeds() {
        let port = Port::from_vbt(19, 0x90, false).unwrap();
        let mut bus = Sink {
            regs: [
                (0x16fe50, 1 << 19),
                (0x16150c, 4),
                (0x16f800, 0x01000010),
                (0x16e880, 0x30),
                (0x46070, 0xc0000000),
                (0x42000, 1 << 25),
            ]
            .into(),
            ..Default::default()
        };
        let mut conn = port.connect(&mut bus).unwrap().unwrap();
        let key = conn.lease.key;
        let mode = DpMode::new(super::super::monitor(), conn.link().unwrap()).unwrap();
        conn.sync_cursor(&mut bus, 4096, 2, 3, true).unwrap();
        assert!(!bus.regs.contains_key(&0x70084));
        for status in [0, 0x00111100] {
            bus.status = status;
            let failure = conn.train_stream(&mut bus, Pipe::A, &mode).unwrap_err();
            assert!(matches!(
                (status, failure),
                (0, TrainingError::ClockRecovery) | (0x00111100, TrainingError::Equalization)
            ));
            assert_eq!(conn.release(&mut bus), Err(Error::Busy));
            conn.stop_transport(&mut bus).unwrap();
        }
        bus.status = 0x00777701;
        conn.train_stream(&mut bus, Pipe::A, &mode).unwrap();
        assert!(dp::inspect(key).trained);
        assert!(matches!(port.connect(&mut bus), Err(Error::Busy)));
        assert_eq!(conn.release(&mut bus), Err(Error::Busy));
        drop(conn);

        bus.fail_release = true;
        assert!(matches!(port.connect(&mut bus), Err(Error::Io(0x16f810))));
        let stopped = dp::inspect(key);
        assert_eq!(stopped.key, key);
        assert!(!stopped.trained && !stopped.clock);
        bus.fail_release = false;
        let mut next = port.connect(&mut bus).unwrap().unwrap();
        assert_ne!(next.lease.key, key);
        assert_eq!(dp::inspect(key).key, 0);
        next.release(&mut bus).unwrap();
        next.release(&mut bus).unwrap();
        assert_eq!(bus.regs[&0x16f810] & dp::POWER, 0);
        assert_eq!(bus.regs[&0x16f800] & 0x60, 0);
    }
}
