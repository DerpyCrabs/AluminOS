//! DDI B C10 message bus and HDMI display transactions.
//! The caller holds the exclusive PCI owner and display power lease.
#![forbid(unsafe_code)]
use super::{
    intel_display_power::{self as power, Power},
    intel_display_timing::{HdmiPll, Pipe, SCANOUT_PITCH, Timings},
    intel_guc_upload::Bus,
};
use crate::derpl_bridge::intel_display_ctrl as idc;

const ARMED: u32 = 32;
const SCALED: u32 = 64;
const DDI_B_CTL: u32 = 0x64140;
const LIVE: u32 = 0x701ac;

#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    Io(E),
    Unavailable(u32),
    Clock,
    Timeout {
        register: u32,
        mask: u32,
        expected: u32,
        observed: u32,
    },
    Response(u32),
    Readback {
        address: u16,
        expected: u8,
        observed: u8,
    },
    Address,
    Active,
    CoreClock,
}

fn mmio<B: Bus>(bus: &mut B, mut a: idc::Action) -> Result<u32, Error<B::Fault>> {
    if a.op == idc::ERROR && a.value == idc::ADDRESS {
        return Err(Error::Address);
    }
    if a.op == idc::FRAME {
        let frame = mmio(bus, idc::Action { op: idc::READ, ..a })?;
        a.op = idc::WAIT;
        a.value = !frame & a.mask;
    }
    power::mmio(bus, a).map_err(|error| match error {
        power::Error::Io(e) => Error::Io(e),
        power::Error::Unavailable(reg) => Error::Unavailable(reg),
        power::Error::Clock if a.op == idc::CHECK && a.extra == idc::CORE_CLOCK => Error::CoreClock,
        power::Error::Clock => Error::Clock,
        power::Error::Timeout { register, value } => Error::Timeout {
            register,
            mask: a.mask,
            expected: a.value,
            observed: value,
        },
        power::Error::Active => Error::Active,
        power::Error::Surface | power::Error::Readback { .. } => Error::Address,
    })
}

pub(crate) fn poll_register<B: Bus>(
    bus: &mut B,
    register: u32,
    mask: u32,
    expected: u32,
    timeout: u64,
) -> Result<u32, Error<B::Fault>> {
    mmio(
        bus,
        idc::Action {
            op: idc::WAIT,
            reg: register,
            mask,
            value: expected,
            extra: timeout.try_into().unwrap_or(u32::MAX),
        },
    )
}

fn run<B: Bus>(
    bus: &mut B,
    plan: impl Fn(u32) -> idc::Action,
) -> Result<idc::Action, Error<B::Fault>> {
    let mut i = 0;
    loop {
        let a = plan(i);
        if a.op == idc::END {
            return Ok(a);
        }
        mmio(bus, a)?;
        i += 1;
    }
}

pub fn frame_timestamp_ns<B: Bus>(bus: &mut B, pipe: Pipe) -> Result<u64, Error<B::Fault>> {
    let reg = 0x70048 + pipe.offset();
    let mut attempt = 0;
    loop {
        let first = bus.read(reg).map_err(Error::Io)?;
        let counter = bus.read(0x44070).map_err(Error::Io)?;
        let now = bus.now_ns();
        let last = bus.read(reg).map_err(Error::Io)?;
        let stamp = idc::idc_timestamp(first, counter, now, last, attempt);
        if stamp.error != 0 {
            return Err(Error::Clock);
        }
        if !stamp.retry {
            return Ok(stamp.ns);
        }
        attempt += 1;
    }
}

pub struct Phy<'a, B> {
    bus: &'a mut B,
    power: &'a Power,
    state: PhyState,
}

#[derive(Default)]
pub struct PhyState {
    flags: u32,
    current: idc::Surface,
    width: u32,
    height: u32,
    minimal: bool,
    normal: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaneSurface {
    pub width: u32,
    pub height: u32,
    pub rgbx: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScalerRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScalerPlan {
    Native,
    Scaled(ScalerRect),
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn aspect_fit(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Option<ScalerPlan> {
    let r = idc::idc_fit(src_w, src_h, dst_w, dst_h);
    if !r.valid {
        return None;
    }
    Some(if r.width == 0 {
        ScalerPlan::Native
    } else {
        ScalerPlan::Scaled(ScalerRect {
            x: r.x,
            y: r.y,
            width: r.width,
            height: r.height,
        })
    })
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn configure_pipe_chicken<B: Bus>(bus: &mut B, pipe: Pipe) -> Result<(), Error<B::Fault>> {
    mmio(bus, idc::idc_chicken(pipe.index())).map(drop)
}

#[allow(dead_code)]
pub fn write_pipe_misc2_bubble<B: Bus>(
    bus: &mut B,
    pipe: Pipe,
    scaler_enabled: bool,
) -> Result<(), Error<B::Fault>> {
    let rect = idc::Rect {
        width: scaler_enabled.into(),
        ..Default::default()
    };
    mmio(bus, idc::idc_scaler(pipe.index(), 0, 0, rect, 0)).map(drop)
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn scaler_phase(src: u32, dst: u32) -> u32 {
    idc::idc_phase(src, dst)
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn write_plane_scaler<B: Bus>(
    bus: &mut B,
    pipe: Pipe,
    src: Option<(u32, u32)>,
    rect: Option<ScalerRect>,
) -> Result<(), Error<B::Fault>> {
    let (sw, sh) = src.unwrap_or_default();
    let r = rect.map_or_else(idc::Rect::default, |r| idc::Rect {
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
        valid: true,
    });
    run(bus, |i| idc::idc_scaler(pipe.index(), sw, sh, r, i)).map(drop)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum PlaneLayout {
    #[default]
    Linear,
    Tile4,
}

#[cfg_attr(not(test), allow(dead_code))]
impl PlaneLayout {
    pub fn async_watermark(self, width: u32) -> (u32, u32) {
        let l = idc::idc_layout(0, width, self == Self::Tile4, true, false);
        (l.wm, l.minimum)
    }

    pub fn registers_with_order(
        self,
        pitch: u32,
        asynchronous: bool,
        rgbx: bool,
    ) -> Option<(u32, u32)> {
        let l = idc::idc_layout(pitch, 0, self == Self::Tile4, asynchronous, rgbx);
        (l.stride != 0).then_some((l.control, l.stride))
    }

    pub fn registers(self, pitch: u32, asynchronous: bool) -> Option<(u32, u32)> {
        self.registers_with_order(pitch, asynchronous, false)
    }
}

impl PhyState {
    pub fn resume<'a, B: Bus>(self, bus: &'a mut B, power: &'a Power) -> Phy<'a, B> {
        Phy {
            bus,
            power,
            state: self,
        }
    }
}

type Samples = [[u32; 3]; 2];

impl<'a, B: Bus> Phy<'a, B> {
    pub fn new(bus: &'a mut B, power: &'a Power) -> Result<Self, Error<B::Fault>> {
        run(bus, |i| idc::idc_open_phy(i))?;
        Ok(PhyState::default().resume(bus, power))
    }

    pub(crate) fn idle_bus(&mut self) -> &mut B {
        self.bus
    }
    pub fn suspend(self) -> PhyState {
        self.state
    }
    pub fn native_extent(&self) -> (u32, u32) {
        (self.state.width, self.state.height)
    }

    fn transition(&self, op: u32, mode: idc::Mode) -> Result<(), Error<B::Fault>> {
        self.power
            .transition(op, mode)
            .then_some(())
            .ok_or(Error::Active)
    }

    pub fn ready(&mut self) -> Result<(), Error<B::Fault>> {
        let mut i = 0;
        loop {
            let a = idc::idc_ready(i, false);
            if a.op == idc::END {
                return self.transition(idc::OPEN, Default::default());
            }
            if let Err(e) = mmio(self.bus, a) {
                if i == 9 && matches!(e, Error::Timeout { .. }) {
                    run(self.bus, |step| idc::idc_ready(step, true))?;
                }
                return Err(e);
            }
            i += 1;
        }
    }

    fn step(&mut self, a: idc::Action) -> Result<u32, Error<B::Fault>> {
        match a.op {
            idc::STATE => {
                self.state.flags = (self.state.flags & !a.mask) | a.value;
                Ok(0)
            }
            idc::BYTE_READ | idc::BYTE_WRITE | idc::BYTE_UPDATE | idc::BYTE_VERIFY => {
                MessageBus::new(self.bus, DDI_B_CTL).byte(a).map(u32::from)
            }
            _ => mmio(self.bus, a),
        }
    }

    fn start(&mut self, phase: u32, mode: idc::Mode) -> Result<u32, Error<B::Fault>> {
        let mut i = 0;
        let mut last = 0;
        loop {
            let a = idc::idc_start(phase, self.state.flags, mode, i);
            if a.op == idc::END {
                return Ok(last);
            }
            last = self.step(a)?;
            i += 1;
        }
    }

    pub fn start_hdmi_clock(&mut self, image: &HdmiPll) -> Result<u32, Error<B::Fault>> {
        let hz = image.clock_khz.checked_mul(1000).ok_or(Error::Clock)?;
        self.start(
            0,
            idc::Mode {
                hz,
                ..Default::default()
            },
        )
    }

    pub fn route_transcoder_a_clock(&mut self) -> Result<(), Error<B::Fault>> {
        self.start(1, Default::default()).map(drop)
    }

    pub fn start_transcoder(&mut self, timings: Timings) -> Result<u32, Error<B::Fault>> {
        self.start(2, timings.mode())
    }

    pub fn enable_d2d(&mut self) -> Result<u32, Error<B::Fault>> {
        self.start(3, Default::default())
    }

    pub fn set_hdmi_signal_levels(&mut self) -> Result<(), Error<B::Fault>> {
        self.start(4, Default::default()).map(drop)
    }

    pub fn enable_hdmi_port(&mut self) -> Result<u32, Error<B::Fault>> {
        self.start(5, Default::default())
    }

    fn sample_crc(&mut self) -> Result<Samples, Error<B::Fault>> {
        let mask = mmio(self.bus, idc::idc_crc(0, 0, 0))?;
        let enables = mmio(self.bus, idc::idc_crc(1, mask, 0))?;
        let plan = |i| idc::idc_crc(i, mask, enables);
        mmio(self.bus, plan(2))?;
        let result = (|| {
            let mut samples = Samples::default();
            let mut slots = samples.iter_mut().flatten();
            for i in 3..26 {
                let a = plan(i);
                let v = mmio(self.bus, a)?;
                if matches!(a.op, idc::READ | idc::RAW) {
                    *slots.next().ok_or(Error::Address)? = v;
                }
            }
            Ok(samples)
        })();
        run(self.bus, |i| plan(i + 26))?;
        result
    }

    fn primary_step(&mut self, a: idc::Action, mode: idc::Mode) -> Result<u32, Error<B::Fault>> {
        let value = self.step(a)?;
        if a.op == idc::READ {
            self.transition(idc::PLAN, mode)?;
            self.state.normal = value & a.mask;
            self.state.width = mode.width;
            self.state.height = mode.height;
            self.state.current = idc::Surface {
                width: mode.width,
                height: mode.height,
                pitch: SCANOUT_PITCH as u32,
                ..Default::default()
            };
            self.state.minimal = false;
        }
        if a.op == idc::FRAME {
            self.transition(idc::COMMIT, mode)?;
        }
        Ok(value)
    }

    pub fn arm_primary(&mut self, timings: Timings) -> Result<u32, Error<B::Fault>> {
        let mut i = 0;
        let mut last = 0;
        loop {
            let a = idc::idc_start(6, self.state.flags, timings.mode(), i);
            if a.op == idc::END {
                return Ok(last);
            }
            last = self.primary_step(a, timings.mode())?;
            i += 1;
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn present_primary(
        &mut self,
        timings: Timings,
    ) -> Result<(u32, u32, [Samples; 3]), Error<B::Fault>> {
        self.present_primary_with_pins(timings, |_| Some(()), |_, _| true)
    }

    pub(crate) fn present_primary_with_pins<T>(
        &mut self,
        timings: Timings,
        pin: impl Fn(u32) -> Option<T>,
        ack: impl Fn(T, u32) -> bool,
    ) -> Result<(u32, u32, [Samples; 3]), Error<B::Fault>> {
        let mut crc = [Samples::default(); 3];
        let mut first = 0;
        let mut last = 0;
        for round in 0..=3 {
            let mut i = 0;
            let mut token = None;
            loop {
                let a = idc::idc_present(round, self.state.flags, timings.mode(), i);
                match a.op {
                    idc::END => break,
                    idc::PIN => token = Some(pin(a.value).ok_or(Error::Active)?),
                    idc::ACK => {
                        if !ack(token.take().ok_or(Error::Active)?, a.value) {
                            return Err(Error::Active);
                        }
                        crc[round as usize] = self.sample_crc()?;
                    }
                    _ if round == 0 => first = self.primary_step(a, timings.mode())?,
                    _ => last = self.step(a)?,
                }
                i += 1;
            }
        }
        Ok((first, last, crc))
    }

    pub fn flip_primary(&mut self, address: u32, immediate: bool) -> Result<(), Error<B::Fault>> {
        self.flip_surface(
            address,
            PlaneLayout::Linear,
            SCANOUT_PITCH as u32,
            immediate,
        )
    }

    pub fn flip_surface(
        &mut self,
        address: u32,
        layout: PlaneLayout,
        pitch: u32,
        immediate: bool,
    ) -> Result<(), Error<B::Fault>> {
        self.arm_surface(address, layout, pitch, immediate)?;
        poll_register(self.bus, LIVE, 0xfffff000, address, 75_000_000)?;
        self.latched(layout, pitch);
        Ok(())
    }

    pub fn arm_surface(
        &mut self,
        address: u32,
        layout: PlaneLayout,
        pitch: u32,
        immediate: bool,
    ) -> Result<(), Error<B::Fault>> {
        self.arm_surface_damage(
            address,
            layout,
            pitch,
            immediate,
            &aluminos_scene::DamageRegion::Full,
        )
    }

    pub fn arm_surface_damage(
        &mut self,
        address: u32,
        layout: PlaneLayout,
        pitch: u32,
        immediate: bool,
        _damage: &aluminos_scene::DamageRegion,
    ) -> Result<(), Error<B::Fault>> {
        let (width, height) = self.native_extent();
        self.arm_surface_scaled(
            address,
            layout,
            pitch,
            PlaneSurface {
                width,
                height,
                rgbx: false,
            },
            immediate,
        )
    }

    pub fn arm_surface_scaled(
        &mut self,
        address: u32,
        layout: PlaneLayout,
        pitch: u32,
        surface: PlaneSurface,
        immediate: bool,
    ) -> Result<(), Error<B::Fault>> {
        let next = idc::Surface {
            width: surface.width,
            height: surface.height,
            pitch,
            tiled: layout == PlaneLayout::Tile4,
            rgbx: surface.rgbx,
        };
        let state = &mut self.state;
        let flip = idc::Flip {
            current: state.current,
            next,
            width: state.width,
            height: state.height,
            address,
            normal: state.normal,
            armed: state.flags & ARMED != 0,
            scaled: state.flags & SCALED != 0,
            minimal: state.minimal,
            immediate,
        };
        let done = run(self.bus, |i| idc::idc_flip(flip, i))?;
        state.minimal = done.value != 0;
        state.flags = (state.flags & !SCALED) | (done.extra * SCALED);
        state.current.width = next.width;
        state.current.height = next.height;
        state.current.rgbx = next.rgbx;
        Ok(())
    }

    fn latched(&mut self, layout: PlaneLayout, pitch: u32) {
        self.state.current.pitch = pitch;
        self.state.current.tiled = layout == PlaneLayout::Tile4;
    }

    pub fn poll_surface(
        &mut self,
        address: u32,
        layout: PlaneLayout,
        pitch: u32,
    ) -> Result<bool, Error<B::Fault>> {
        let live = mmio(
            self.bus,
            idc::Action {
                op: idc::READ,
                reg: LIVE,
                ..Default::default()
            },
        )?;
        let latched = idc::idc_latched(address, live);
        if latched {
            self.latched(layout, pitch);
        }
        Ok(latched)
    }

    pub fn disable(&mut self) -> Result<(), Error<B::Fault>> {
        let mut i = 0;
        loop {
            let a = idc::idc_disable(self.state.flags, i);
            if a.op == idc::END {
                break;
            }
            self.step(a)?;
            i += 1;
        }
        match self.power.phase() {
            1 => return Ok(()),
            3 => self.transition(idc::CANCEL, Default::default())?,
            4 => self.transition(idc::RETIRE, Default::default())?,
            _ => (),
        }
        self.transition(idc::CLOSE, Default::default())
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn read(&mut self, lane: u8, address: u16) -> Result<u8, Error<B::Fault>> {
        MessageBus::new(self.bus, DDI_B_CTL).read(lane, address)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn write(
        &mut self,
        lane: u8,
        address: u16,
        data: u8,
        committed: bool,
    ) -> Result<(), Error<B::Fault>> {
        MessageBus::new(self.bus, DDI_B_CTL).write(lane, address, data, committed)
    }

    pub fn program_hdmi(&mut self, image: &HdmiPll) -> Result<(), Error<B::Fault>> {
        let image = image.image();
        MessageBus::new(self.bus, DDI_B_CTL).program(|i| idc::idc_program(image, i, false))
    }

    pub fn snapshot(&mut self) -> Result<[u8; 22], Error<B::Fault>> {
        let mut bus = MessageBus::new(self.bus, DDI_B_CTL);
        let control = bus.byte(idc::idc_snapshot(0, 0))?;
        let result = (|| {
            bus.byte(idc::idc_snapshot(1, control))?;
            let mut bytes = [0; 22];
            for (i, b) in bytes.iter_mut().enumerate() {
                *b = bus.byte(idc::idc_snapshot(i as u32 + 2, control))?;
            }
            Ok(bytes)
        })();
        bus.byte(idc::idc_snapshot(24, control))?;
        result
    }
}

/// CX0 sideband registers share a transaction protocol on C10 and C20.
pub(crate) struct MessageBus<'a, B> {
    bus: &'a mut B,
    control: u32,
    modern: bool,
}

impl<'a, B: Bus> MessageBus<'a, B> {
    pub(crate) fn new(bus: &'a mut B, control: u32) -> Self {
        Self::new_for(bus, control, false)
    }
    pub(crate) fn new_for(bus: &'a mut B, control: u32, display30: bool) -> Self {
        Self {
            bus,
            control,
            modern: display30,
        }
    }

    fn transaction(
        &mut self,
        lane: u8,
        address: u16,
        data: u8,
        cmd: u32,
    ) -> Result<u8, Error<B::Fault>> {
        let m = idc::Message {
            control: self.control,
            lane: lane.into(),
            address: address.into(),
            data,
            cmd,
            modern: self.modern,
        };
        let first = idc::idc_message(m, 0, false);
        if first.op == idc::ERROR {
            return Err(Error::Address);
        }
        let result = (|| {
            mmio(self.bus, first)?;
            for i in 1..4 {
                mmio(self.bus, idc::idc_message(m, i, false))?;
            }
            let status = mmio(self.bus, idc::idc_message(m, 4, false))?;
            let reply = idc::idc_response(cmd, status);
            if reply.op == idc::ERROR {
                return Err(Error::Response(reply.extra));
            }
            Ok(reply.value as u8)
        })();
        run(self.bus, |i| idc::idc_message(m, i + 5, result.is_err()))?;
        result
    }

    pub fn read(&mut self, lane: u8, address: u16) -> Result<u8, Error<B::Fault>> {
        self.transaction(lane, address, 0, 3)
    }

    pub fn write(
        &mut self,
        lane: u8,
        address: u16,
        value: u8,
        committed: bool,
    ) -> Result<(), Error<B::Fault>> {
        self.transaction(lane, address, value, if committed { 2 } else { 1 })
            .map(drop)
    }

    pub fn update_byte(
        &mut self,
        lane: u8,
        address: u16,
        mask: u8,
        bits: u8,
        committed: bool,
    ) -> Result<(), Error<B::Fault>> {
        let old = self.read(lane, address)?;
        self.write(lane, address, (old & !mask) | bits, committed)
    }

    fn byte(&mut self, a: idc::Action) -> Result<u8, Error<B::Fault>> {
        let lane = (a.extra & 1) as u8;
        let commit = a.extra & 2 != 0;
        let address = a.reg as u16;
        let expected = a.value as u8;
        let mask = a.mask as u8;
        match a.op {
            idc::BYTE_READ => return self.read(lane, address),
            idc::BYTE_WRITE => self.write(lane, address, expected, commit)?,
            idc::BYTE_UPDATE => self.update_byte(lane, address, mask, expected, commit)?,
            idc::BYTE_VERIFY => {
                let observed = self.read(lane, address)? & mask;
                if observed != expected {
                    return Err(Error::Readback {
                        address,
                        expected,
                        observed,
                    });
                }
            }
            _ => return Err(Error::Address),
        }
        Ok(0)
    }

    fn program(&mut self, plan: impl Fn(u32) -> idc::Action) -> Result<(), Error<B::Fault>> {
        let mut i = 0;
        loop {
            let a = plan(i);
            if a.op == idc::END {
                return Ok(());
            }
            self.byte(a)?;
            i += 1;
        }
    }
}

#[allow(dead_code)]
pub(crate) fn program_four_lane_c10_dp<B: Bus>(
    bus: &mut MessageBus<'_, B>,
    rate: u8,
) -> Result<(), Error<B::Fault>> {
    bus.program(|i| idc::idc_dp_pll(rate.into(), false, 0, i))
}

#[allow(dead_code)]
pub(crate) fn set_four_lane_c10_edp_levels<B: Bus>(
    bus: &mut MessageBus<'_, B>,
    swing: u8,
    emphasis: u8,
) -> Result<(), Error<B::Fault>> {
    bus.program(|i| idc::idc_levels(0, swing.into(), emphasis.into(), i))
}

#[allow(dead_code)]
pub(crate) fn enable_c10_mac_transmit_lfps<B: Bus>(
    bus: &mut MessageBus<'_, B>,
) -> Result<(), Error<B::Fault>> {
    bus.program(|i| idc::idc_lfps(i))
}

#[cfg(test)]
mod tests {
    use super::super::{
        Messages,
        intel_display_timing::{SCANOUT_GGTT, SECOND_SCANOUT_GGTT},
        messages, monitor,
    };
    use super::*;

    struct Scanout(Messages);

    impl Bus for Scanout {
        type Fault = u8;
        fn read(&mut self, reg: u32) -> Result<u32, u8> {
            let value = self.0.read(reg)?;
            match reg {
                0x64104 if self.0.read(0x64100)? >> 31 == 0 => Ok(value | 128),
                0x64104 => Ok(value & !128),
                0x70040 => {
                    self.0.wells.regs.insert(reg, value + 1);
                    Ok(value)
                }
                LIVE => self.0.read(0x7019c),
                _ => Ok(value),
            }
        }
        fn write(&mut self, reg: u32, value: u32) -> Result<(), u8> {
            self.0.reply = if matches!(reg, 0x64140 | 0x64144) && value >> 27 == 19 {
                Some(if matches!(value & 4095, 0xd81 | 0xd91) {
                    0xa03e0000
                } else {
                    0xa0000000
                })
            } else {
                None
            };
            self.0.write(reg, value)
        }
        fn publish(&mut self) {}
        fn relax(&mut self) {}
        fn now_ns(&mut self) -> u64 {
            0
        }
    }

    #[test]
    fn primary_lease_spans_latch_crc_and_scaled_flips() {
        let timings = Timings::new(monitor()).unwrap();
        assert!(timings.fits_scanout());
        let image = HdmiPll::for_timing(monitor()).unwrap();
        for diagnostic in [false, true] {
            let mut bus = Scanout(messages());
            let owner = Power::acquire(&mut bus.0.wells).unwrap();
            owner.stage_primary_surface(&mut bus, timings).unwrap();
            let mut phy = Phy::new(&mut bus, &owner).unwrap();
            phy.ready().unwrap();
            phy.program_hdmi(&image).unwrap();
            phy.start_hdmi_clock(&image).unwrap();
            phy.route_transcoder_a_clock().unwrap();
            phy.start_transcoder(timings).unwrap();
            phy.enable_d2d().unwrap();
            phy.set_hdmi_signal_levels().unwrap();
            phy.enable_hdmi_port().unwrap();
            if diagnostic {
                let seen = std::cell::RefCell::new(Vec::new());
                let (first, last, crc) = phy
                    .present_primary_with_pins(timings, Some, |cookie, addr| {
                        seen.borrow_mut().push(addr);
                        cookie == addr
                    })
                    .unwrap();
                assert_eq!(
                    *seen.borrow(),
                    [SCANOUT_GGTT, SECOND_SCANOUT_GGTT, SCANOUT_GGTT]
                );
                assert!(last > first);
                assert_eq!(crc[2][1][0], 0xc0000000);
            } else {
                phy.arm_primary(timings).unwrap();
            }
            assert_eq!(owner.phase(), 4);
            let state = phy.suspend();
            let mut phy = state.resume(&mut bus, &owner);
            phy.arm_surface_scaled(
                SECOND_SCANOUT_GGTT,
                PlaneLayout::Tile4,
                3840,
                PlaneSurface {
                    width: 960,
                    height: 640,
                    rgbx: true,
                },
                true,
            )
            .unwrap();
            assert!(
                phy.poll_surface(SECOND_SCANOUT_GGTT, PlaneLayout::Tile4, 3840)
                    .unwrap()
            );
            assert_eq!(phy.idle_bus().read(0x70180).unwrap(), 0x84101400);
            phy.disable().unwrap();
            assert_eq!(owner.phase(), 1);
            assert_eq!(bus.read(0x68180).unwrap(), 0);
            owner.release(&mut bus.0.wells).unwrap();
        }
    }
}
