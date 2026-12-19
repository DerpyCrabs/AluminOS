//! DisplayPort receiver capabilities and 8b/10b link status read over AUX.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    /// DPCD LINK_BW_SET code in units of 270 Mbit/s per lane.
    rate: u8,
    lanes: u8,
}

impl Link {
    pub fn from_dpcd(rate: u8, lane_count: u8) -> Option<Self> {
        let lanes = lane_count & 0x1f;
        if !matches!(rate, 0x06 | 0x0a | 0x14 | 0x1e) || !matches!(lanes, 1 | 2 | 4) {
            return None;
        }
        Some(Self { rate, lanes })
    }

    pub const fn dpcd(self) -> (u8, u8) {
        (self.rate, self.lanes)
    }

    /// Transport bandwidth for uncompressed RGB, before optional FEC.
    pub fn carries_rgb(&self, pixel_clock_hz: u32, bits_per_component: u8) -> bool {
        let payload = u64::from(self.rate) * 216_000_000 * u64::from(self.lanes);
        matches!(bits_per_component, 6 | 8 | 10 | 12 | 16) && pixel_clock_hz != 0
            && u64::from(pixel_clock_hz) * 3 * u64::from(bits_per_component) <= payload
    }

    /// Intel SST transcoder DATA_M1/N1 and LINK_M1/N1 for 8b/10b RGB.
    /// A transfer unit is 64 symbols. Use the same fixed denominators for
    /// every mode, so a rate change only changes the numerators.
    pub fn stream_m_n(&self, pixel_clock_hz:u32, bits_per_component:u8) -> Option<[u32;4]> {
        if !self.carries_rgb(pixel_clock_hz,bits_per_component) { return None; }
        let symbol_khz = u64::from(self.rate) * 27_000;
        let pixel_khz = u64::from(pixel_clock_hz).div_ceil(1000);
        let data_kbytes = (pixel_khz * 3 * u64::from(bits_per_component)).div_ceil(8);
        let data_n = 1u64 << 23;
        let link_n = 1u64 << 19;
        let data_m = data_kbytes * data_n / (symbol_khz * u64::from(self.lanes));
        let link_m = pixel_khz * link_n / symbol_khz;
        if data_m == 0 || data_m > 0xff_ffff || link_m == 0 || link_m > 0xff_ffff { return None; }
        Some([(63 << 25) | data_m as u32, data_n as u32, link_m as u32, link_n as u32])
    }

    /// LANE0_1_STATUS through LANE_ALIGN_STATUS_UPDATED at DPCD 0x202.
    pub fn channel_equalized(&self, status: [u8; 3]) -> bool {
        status[2] & 1 != 0 && (0..self.lanes as usize).all(|lane| {
            let shift = 4 * (lane % 2);
            (status[lane / 2] >> shift) & 7 == 7
        })
    }
}

/// One SST link with a common transmitter drive setting across enabled lanes.
/// The port owner implements each pattern change at both transmitter and sink.
pub trait TrainingPort {
    type Error;
    fn configure(&mut self, rate: u8, lanes: u8, enhanced: bool) -> Result<(), Self::Error>;
    fn pattern(&mut self, pattern: u8) -> Result<(), Self::Error>;
    fn levels(&mut self, swing: u8, emphasis: u8, lanes: u8) -> Result<(), Self::Error>;
    fn delay_us(&mut self, us: u32) -> Result<(), Self::Error>;
    /// Six contiguous DPCD bytes from LANE0_1_STATUS through ADJUST_REQUEST_LANE2_3.
    fn status(&mut self) -> Result<[u8; 6], Self::Error>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum TrainingError<E> { Port(E), ClockRecovery, Equalization, Interval }

impl Link {
    pub fn train<P: TrainingPort>(&self, port: &mut P, caps: &[u8; 16])
        -> Result<(), TrainingError<P::Error>> {
        use TrainingError::Port;
        let interval = caps[14] & 0x7f;
        if interval > 4 { return Err(TrainingError::Interval); }
        let delay = u32::from(interval) * 4000;
        let recovery_us = if caps[0] >= 0x14 || interval == 0 { 100 } else { delay };
        let equalization_us = if interval == 0 { 400 } else { delay };
        port.configure(self.rate, self.lanes, caps[2] & 0x80 != 0).map_err(Port)?;
        let result = (|| {
            let mut levels = (0, 0);
            let mut repeated_swing = 0;
            for (pattern, attempts, wait) in [
                (1, 20, recovery_us),
                (if caps[3] & 0x80 != 0 { 7 } else if caps[2] & 0x40 != 0 { 3 } else { 2 },
                 5, equalization_us),
            ] {
                port.pattern(pattern).map_err(Port)?;
                for attempt in 1..=attempts {
                    port.levels(levels.0, levels.1, self.lanes).map_err(Port)?;
                    port.delay_us(wait).map_err(Port)?;
                    let status = port.status().map_err(Port)?;
                    let recovered = (0..usize::from(self.lanes)).all(|i|
                        status[i / 2] & (1 << (4 * (i % 2))) != 0);
                    if pattern == 1 && recovered { break; }
                    if pattern != 1 {
                        if !recovered { return Err(TrainingError::ClockRecovery); }
                        if self.channel_equalized([status[0], status[1], status[2]]) { break; }
                        if attempt == attempts { return Err(TrainingError::Equalization); }
                    }
                    let mut swing = 0;
                    let mut emphasis = 0;
                    for lane in 0..usize::from(self.lanes) {
                        let request = status[4 + lane / 2] >> (4 * (lane % 2));
                        swing = swing.max(request & 3);
                        emphasis = emphasis.max((request >> 2) & 3);
                    }
                    if pattern == 1 {
                        repeated_swing = if levels.0 == swing.min(3 - emphasis) { repeated_swing + 1 } else { 0 };
                        if levels.0 == 3 || repeated_swing >= 5 || attempt == attempts {
                            return Err(TrainingError::ClockRecovery);
                        }
                    }
                    levels = (swing.min(3 - emphasis), emphasis);
                }
            }
            Ok(())
        })();
        let stop = port.pattern(0).map_err(Port);
        result.and(stop)
    }
}

/// A single native DPCD read transaction. The controller owns the MMIO
/// exchange and the retry deadline, including the delay following DEFER.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadError<E> { Bounds, Transport(E), Nack, Defer, InvalidReply }

pub fn read_dpcd<E>(
    address: u32,
    destination: &mut [u8],
    exchange: impl FnOnce(&[u8], &mut [u8]) -> Result<usize, E>,
) -> Result<(), ReadError<E>> {
    let count = destination.len();
    if !(1..=16).contains(&count) || address > 0x100000 - count as u32 {
        return Err(ReadError::Bounds);
    }
    let header = [0x90 | (address >> 16) as u8, (address >> 8) as u8,
                  address as u8, (count - 1) as u8];
    let mut reply = [0u8; 17];
    let received = exchange(&header, &mut reply[..count + 1]).map_err(ReadError::Transport)?;
    if received == 0 || received > count + 1 { return Err(ReadError::InvalidReply); }
    match reply[0] >> 4 {
        0 if received == count + 1 => {
            destination.copy_from_slice(&reply[1..received]);
            Ok(())
        }
        1 => Err(ReadError::Nack),
        2 => Err(ReadError::Defer),
        _ => Err(ReadError::InvalidReply),
    }
}

/// Native AUX write, as used for DPCD link configuration and training.
pub fn write_dpcd<E>(
    address: u32,
    data: &[u8],
    exchange: impl FnOnce(&[u8], &mut [u8]) -> Result<usize, E>,
) -> Result<(), ReadError<E>> {
    if !(1..=16).contains(&data.len()) || address > 0x100000 - data.len() as u32 {
        return Err(ReadError::Bounds);
    }
    let mut request = [0; 20];
    request[..4].copy_from_slice(&[0x80 | (address >> 16) as u8,
        (address >> 8) as u8, address as u8, (data.len() - 1) as u8]);
    request[4..4 + data.len()].copy_from_slice(data);
    let mut reply = [0; 2];
    let received = exchange(&request[..4 + data.len()], &mut reply).map_err(ReadError::Transport)?;
    if received == 0 || received > reply.len() { return Err(ReadError::InvalidReply); }
    match reply[0] >> 4 {
        0 if received == 1 || usize::from(reply[1]) == data.len() => Ok(()),
        1 => Err(ReadError::Nack),
        2 => Err(ReadError::Defer),
        _ => Err(ReadError::InvalidReply),
    }
}

/// VESA eDP 1.4b/1.5 DPCD backlight & OLED luminance control registers.
pub const DPCD_EDP_CAP_BASE: u32 = 0x700;
pub const DPCD_EDP_DISPLAY_CONTROL: u32 = 0x720;
pub const DPCD_EDP_BACKLIGHT_MODE_SET: u32 = 0x721;
pub const DPCD_EDP_BACKLIGHT_BRIGHTNESS_MSB: u32 = 0x722;
pub const DPCD_EDP_PANEL_TARGET_LUMINANCE: u32 = 0x734;

/// Bit 4 of DPCD 0x703 (`EDP_GENERAL_CAP_2`): VESA panel luminance control in millinits.
pub const DP_EDP_PANEL_LUMINANCE_CONTROL_CAPABLE: u8 = 1 << 4;
/// DPCD 0x721 bits `[1:0] = 0b10` (`DPCD` brightness control mode).
pub const DP_EDP_BACKLIGHT_CONTROL_MODE_DPCD: u8 = 0x02;
/// DPCD 0x721 bit 7: enable VESA panel target luminance control (millinits at 0x734..0x736).
pub const DP_EDP_PANEL_LUMINANCE_CONTROL_ENABLE: u8 = 1 << 7;

/// Minimum safe OLED luminance (5 nits = 5000 millinits).
pub const OLED_MIN_NITS: u32 = 5;
/// Maximum OLED luminance (matches ThinkPad X1 Carbon Gen 14 panel max 496 nits).
pub const OLED_MAX_NITS: u32 = 496;
/// Default boot OLED luminance when the panel reports 0/uninitialized brightness (~60% OSD).
pub const DEFAULT_OLED_NITS: u32 = 5;
/// Perceptually spaced brightness steps in nits for interactive +/- adjustment.
pub const OLED_STEPS_NITS: &[u32] = &[5, 15, 30, 50, 80, 120, 160, 220, 300, 400, 496];

/// Parsed eDP DPCD 0x700..0x703 backlight capability block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EdpBacklightCaps {
    pub rev: u8,
    pub general_cap1: u8,
    pub adjust_cap: u8,
    pub general_cap2: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BacklightProtocol {
    /// VESA eDP 1.4b+/1.5 luminance control in millinits at DPCD 0x734..0x736.
    LuminanceMillinits,
    /// VESA 16-bit DPCD AUX brightness at 0x722..0x723 (big-endian).
    AuxPwm16,
    /// VESA 8-bit DPCD AUX brightness at 0x722.
    AuxPwm8,
}

impl EdpBacklightCaps {
    pub fn parse(bytes: [u8; 4]) -> Option<Self> {
        if bytes[0] == 0 || bytes[0] == 0xff {
            return None;
        }
        Some(Self {
            rev: bytes[0],
            general_cap1: bytes[1],
            adjust_cap: bytes[2],
            general_cap2: bytes[3],
        })
    }

    pub fn supports_luminance_control(self) -> bool {
        self.general_cap2 & DP_EDP_PANEL_LUMINANCE_CONTROL_CAPABLE != 0
    }

    pub fn supports_aux_brightness(self) -> bool {
        (self.general_cap1 & 0x01) != 0 && (self.adjust_cap & 0x02) != 0
    }

    pub fn is_16bit(self) -> bool {
        (self.adjust_cap & 0x04) != 0
    }

    pub fn protocol(self) -> Option<BacklightProtocol> {
        if self.supports_luminance_control() {
            Some(BacklightProtocol::LuminanceMillinits)
        } else if self.supports_aux_brightness() {
            if self.is_16bit() {
                Some(BacklightProtocol::AuxPwm16)
            } else {
                Some(BacklightProtocol::AuxPwm8)
            }
        } else {
            None
        }
    }
}

pub fn clamp_oled_millinits(millinits: u32) -> u32 {
    millinits.clamp(OLED_MIN_NITS * 1000, OLED_MAX_NITS * 1000)
}

pub fn step_oled_nits(current_nits: u32, up: bool) -> u32 {
    if up {
        OLED_STEPS_NITS
            .iter()
            .copied()
            .find(|&step| step > current_nits)
            .unwrap_or(OLED_MAX_NITS)
    } else {
        OLED_STEPS_NITS
            .iter()
            .rev()
            .copied()
            .find(|&step| step < current_nits)
            .unwrap_or(OLED_MIN_NITS)
    }
}

pub fn read_edp_backlight_caps<E>(
    exchange: impl FnOnce(&[u8], &mut [u8]) -> Result<usize, E>,
) -> Result<Option<EdpBacklightCaps>, ReadError<E>> {
    let mut buf = [0u8; 4];
    read_dpcd(DPCD_EDP_CAP_BASE, &mut buf, exchange)?;
    Ok(EdpBacklightCaps::parse(buf))
}

pub fn read_edp_luminance_millinits<E>(
    exchange: impl FnOnce(&[u8], &mut [u8]) -> Result<usize, E>,
) -> Result<u32, ReadError<E>> {
    let mut buf = [0u8; 3];
    read_dpcd(DPCD_EDP_PANEL_TARGET_LUMINANCE, &mut buf, exchange)?;
    Ok(u32::from_le_bytes([buf[0], buf[1], buf[2], 0]))
}

/// Enable VESA DPCD panel luminance control (0x721 = DPCD | LUMINANCE_ENABLE),
/// program clamped 24-bit little-endian millinits to 0x734..0x736, and read back
/// the panel's committed luminance value.
pub fn write_edp_luminance_millinits<E>(
    millinits: u32,
    mut exchange: impl FnMut(&[u8], &mut [u8]) -> Result<usize, E>,
) -> Result<u32, ReadError<E>> {
    let target = clamp_oled_millinits(millinits);
    let mut mode = [0u8; 1];
    read_dpcd(DPCD_EDP_BACKLIGHT_MODE_SET, &mut mode, &mut exchange)?;
    let desired_mode =
        (mode[0] & !0x03) | DP_EDP_BACKLIGHT_CONTROL_MODE_DPCD | DP_EDP_PANEL_LUMINANCE_CONTROL_ENABLE;
    if mode[0] != desired_mode {
        write_dpcd(DPCD_EDP_BACKLIGHT_MODE_SET, &[desired_mode], &mut exchange)?;
    }
    let le = target.to_le_bytes();
    write_dpcd(DPCD_EDP_PANEL_TARGET_LUMINANCE, &le[..3], &mut exchange)?;
    read_edp_luminance_millinits(&mut exchange)
}

/// Program VESA DPCD AUX PWM brightness (0x721 DPCD mode + 0x722..0x723) for
/// non-luminance eDP panels.
pub fn write_edp_aux_brightness<E>(
    protocol: BacklightProtocol,
    level_u16: u16,
    mut exchange: impl FnMut(&[u8], &mut [u8]) -> Result<usize, E>,
) -> Result<(), ReadError<E>> {
    let mut mode = [0u8; 1];
    read_dpcd(DPCD_EDP_BACKLIGHT_MODE_SET, &mut mode, &mut exchange)?;
    let desired_mode = (mode[0] & !0x03) | DP_EDP_BACKLIGHT_CONTROL_MODE_DPCD;
    if mode[0] != desired_mode {
        write_dpcd(DPCD_EDP_BACKLIGHT_MODE_SET, &[desired_mode], &mut exchange)?;
    }
    match protocol {
        BacklightProtocol::LuminanceMillinits => {
            let range = (OLED_MAX_NITS - OLED_MIN_NITS) * 1000;
            let millinits = OLED_MIN_NITS * 1000 + ((u64::from(level_u16) * u64::from(range)) / 65535) as u32;
            let _ = write_edp_luminance_millinits(millinits, exchange)?;
            Ok(())
        }
        BacklightProtocol::AuxPwm16 => {
            write_dpcd(DPCD_EDP_BACKLIGHT_BRIGHTNESS_MSB, &level_u16.to_be_bytes(), exchange)
        }
        BacklightProtocol::AuxPwm8 => {
            write_dpcd(DPCD_EDP_BACKLIGHT_BRIGHTNESS_MSB, &[(level_u16 >> 8) as u8], exchange)
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;
    use super::*;

    #[test]
    fn training_uses_active_lane_feedback_and_disables_patterns_on_failure() {
        struct Port { replies: &'static [[u8; 6]], patterns: Vec<u8>, levels: Vec<(u8,u8)> }
        impl TrainingPort for Port {
            type Error = ();
            fn configure(&mut self, rate:u8, lanes:u8, enhanced:bool) -> Result<(),()> {
                assert_eq!((rate,lanes,enhanced),(0x14,2,true)); Ok(())
            }
            fn pattern(&mut self,p:u8)->Result<(),()> { self.patterns.push(p); Ok(()) }
            fn levels(&mut self,s:u8,e:u8,l:u8)->Result<(),()> {
                assert_eq!(l,2); self.levels.push((s,e)); Ok(())
            }
            fn delay_us(&mut self,us:u32)->Result<(),()> { assert!(matches!(us,100|400)); Ok(()) }
            fn status(&mut self)->Result<[u8;6],()> {
                let (next,rest)=self.replies.split_first().ok_or(())?;
                self.replies=rest; Ok(*next)
            }
        }
        let link=Link::from_dpcd(0x14,2).unwrap();
        let mut caps=[0;16]; caps[0]=0x14; caps[2]=0xc2;
        let mut port=Port { replies:&[[0,0,0,0,0x41,0xff],[0x11,0,0,0,0,0],
            [0x77,0,1,0,0,0]],patterns:Vec::new(),levels:Vec::new() };
        link.train(&mut port,&caps).unwrap();
        assert_eq!(port.patterns,[1,3,0]);
        assert_eq!(port.levels,[(0,0),(1,1),(1,1)]);
        port.patterns.clear();
        assert_eq!(link.train(&mut port,&caps),Err(TrainingError::Port(())));
        assert_eq!(port.patterns,[1,0]);
    }

    #[test]
    fn link_configuration_requires_a_full_write() {
        for (count, result) in [(1, Err(ReadError::InvalidReply)), (2, Ok(()))] {
            assert_eq!(write_dpcd(0x100, &[0x14, 0x84], |tx, rx| {
                assert_eq!(tx, [0x80, 1, 0, 1, 0x14, 0x84]);
                rx.copy_from_slice(&[0, count]);
                Ok::<_, ()>(2)
            }), result);
        }
    }

    #[test]
    fn native_read_commits_only_a_complete_ack() {
        let mut data = [0xaa; 2];
        for (reply, count, error) in [(0x20, 1, ReadError::Defer), (0x10, 1, ReadError::Nack),
                                      (0, 2, ReadError::InvalidReply), (0, 4, ReadError::InvalidReply)] {
            let result = read_dpcd(0xabcde, &mut data, |header, out| {
                assert_eq!(header, [0x9a, 0xbc, 0xde, 1]);
                out.copy_from_slice(&[reply, 7, 8]);
                Ok::<_, ()>(count)
            });
            assert_eq!(result, Err(error));
            assert_eq!(data, [0xaa; 2]);
        }
        read_dpcd(0xffffe, &mut data, |_, out| {
            out.copy_from_slice(&[0, 7, 8]);
            Ok::<_, ()>(3)
        }).unwrap();
        assert_eq!(data, [7, 8]);
        assert_eq!(read_dpcd::<()>(0xfffff, &mut data, |_, _| unreachable!()), Err(ReadError::Bounds));
    }

    #[test]
    fn high_refresh_rgb_requires_capacity_and_each_trained_lane() {
        let link = Link::from_dpcd(0x14, 0x84).unwrap();
        // Read from the running Mind transcoder B at 2560x1600, 119.998 Hz.
        assert_eq!(link.stream_m_n(536_920_000,10),Some([0x7e7750c8,0x800000,0x7f451,0x80000]));
        assert_eq!(link.stream_m_n(536_920_000,12),None);
        assert!(link.carries_rgb(536_920_000, 10));
        assert!(!link.carries_rgb(536_920_000, 12));
        assert!(!Link::from_dpcd(0x14, 2).unwrap().carries_rgb(536_920_000, 8));
        assert!(link.channel_equalized([0x77, 0x77, 1]));
        assert!(!link.channel_equalized([0x77, 0x37, 1]));
        assert!(!link.channel_equalized([0x77, 0x77, 0]));
        assert!(Link::from_dpcd(0x14, 3).is_none());
    }

    #[test]
    fn edp_oled_luminance_protocol_matches_thinkpad_dpcd_and_clamps_to_5_nits() {
        // Live ThinkPad X1 Carbon Gen 14 OLED panel DPCD 0x700..0x703.
        let caps = EdpBacklightCaps::parse([0x06, 0x9b, 0x86, 0xf4]).unwrap();
        assert!(caps.supports_luminance_control());
        assert!(caps.supports_aux_brightness());
        assert!(caps.is_16bit());
        assert_eq!(caps.protocol(), Some(BacklightProtocol::LuminanceMillinits));
        // Bit 4 (0x10) is DP_EDP_PANEL_LUMINANCE_CONTROL_CAPABLE per VESA eDP 1.4b+/1.5.
        assert!(EdpBacklightCaps::parse([0x06, 0x9b, 0x86, 0x10]).unwrap().supports_luminance_control());
        assert!(!EdpBacklightCaps::parse([0x06, 0x9b, 0x86, 0x04]).unwrap().supports_luminance_control());

        // Simulate DPCD register file 0x700..0x740 with panel starting at 250 nits
        // and luminance control initially disabled.
        let dpcd = core::cell::RefCell::new({
            let mut buf = [0u8; 0x40];
            buf[0..4].copy_from_slice(&[0x06, 0x9b, 0x86, 0xf4]);
            buf[0x21] = 0x00;
            buf[0x34..0x37].copy_from_slice(&250_000u32.to_le_bytes()[..3]);
            buf
        });

        let mut exchange = |tx: &[u8], rx: &mut [u8]| -> Result<usize, ()> {
            let cmd = tx[0] & 0xf0;
            let addr = ((u32::from(tx[0] & 0x0f)) << 16) | (u32::from(tx[1]) << 8) | u32::from(tx[2]);
            let count = usize::from(tx[3]) + 1;
            let off = (addr - 0x700) as usize;
            let mut reg = dpcd.borrow_mut();
            if cmd == 0x90 {
                rx[0] = 0;
                rx[1..1 + count].copy_from_slice(&reg[off..off + count]);
                Ok(1 + count)
            } else if cmd == 0x80 {
                reg[off..off + count].copy_from_slice(&tx[4..4 + count]);
                rx[0] = 0;
                Ok(1)
            } else {
                Err(())
            }
        };

        assert_eq!(read_edp_luminance_millinits(&mut exchange), Ok(250_000));
        // Request below minimum clamps safely to 5000 millinits (5 nits = 0x001388).
        assert_eq!(write_edp_luminance_millinits(1000, &mut exchange), Ok(5_000));
        assert_eq!(dpcd.borrow()[0x21], 0x82);
        assert_eq!(&dpcd.borrow()[0x34..0x37], &[0x88, 0x13, 0x00]);
        // Request above maximum clamps safely to 496000 millinits (496 nits).
        assert_eq!(write_edp_luminance_millinits(999_000, &mut exchange), Ok(496_000));

        // Interactive brightness stepping stays bounded in 5..=496 nits.
        assert_eq!(step_oled_nits(5, false), 5);
        assert_eq!(step_oled_nits(5, true), 15);
        assert_eq!(step_oled_nits(15, false), 5);
        assert_eq!(step_oled_nits(496, true), 496);
    }
}
