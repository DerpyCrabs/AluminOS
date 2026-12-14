//! Intel LPSS DesignWare APB I2C master + Microsoft I2C-HID 1.0 touchpad driver.
//!
//! Zero unsafe code. Uses the exclusively claimed PCI BAR0 MMIO window to drive
//! Intel LPSS I2C controllers (such as Panther Lake `8086:e451` hosting the
//! ThinkPad X1 Carbon Gen 14 Sensel Haptic Touchpad `SNSL0035:00`, `2C2F:0035`)
//! and feeds decoded events into [`aluminos_input::i2c_hid::TouchpadDecoder`].
#![forbid(unsafe_code)]

use crate::{acpi_host::BootstrapHost, pci_device::Device};
use aluminos_acpi::host::{Host, HostError};
use aluminos_input::{
    Capabilities, Error, Event, InputSink, InputSource, Led,
    i2c_hid::{HidDescriptor, SENSEL_HID_DESC_REG, SENSEL_I2C_ADDR, TouchpadDecoder},
};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

static I2C_PROBED: AtomicBool = AtomicBool::new(false);
static I2C_POLLS: AtomicU64 = AtomicU64::new(0);
static I2C_READS_OK: AtomicU64 = AtomicU64::new(0);
static I2C_READS_ERR: AtomicU64 = AtomicU64::new(0);
static I2C_NONZERO: AtomicU64 = AtomicU64::new(0);
static I2C_EVENTS: AtomicU64 = AtomicU64::new(0);
static I2C_LAST_HEAD4: AtomicU32 = AtomicU32::new(0);
static I2C_LAST_NZ_HEAD4: AtomicU32 = AtomicU32::new(0);

pub(crate) fn describe(out: &mut alloc::string::String) {
    use core::fmt::Write;
    let _ = writeln!(
        out,
        "i2c-hid probed={} polls={} ok={} err={} nonzero={} events={} last={:#010x} nz={:#010x}",
        I2C_PROBED.load(Ordering::Relaxed),
        I2C_POLLS.load(Ordering::Relaxed),
        I2C_READS_OK.load(Ordering::Relaxed),
        I2C_READS_ERR.load(Ordering::Relaxed),
        I2C_NONZERO.load(Ordering::Relaxed),
        I2C_EVENTS.load(Ordering::Relaxed),
        I2C_LAST_HEAD4.load(Ordering::Relaxed),
        I2C_LAST_NZ_HEAD4.load(Ordering::Relaxed),
    );
}

const IC_CON: usize = 0x00;
const IC_TAR: usize = 0x04;
const IC_DATA_CMD: usize = 0x10;
const IC_SS_SCL_HCNT: usize = 0x14;
const IC_SS_SCL_LCNT: usize = 0x18;
const IC_FS_SCL_HCNT: usize = 0x1c;
const IC_FS_SCL_LCNT: usize = 0x20;
const IC_INTR_MASK: usize = 0x30;
const IC_RAW_INTR_STAT: usize = 0x34;
const IC_CLR_INTR: usize = 0x40;
const IC_CLR_TX_ABRT: usize = 0x54;
const IC_ENABLE: usize = 0x6c;
const IC_STATUS: usize = 0x70;
const IC_SDA_HOLD: usize = 0x7c;
const IC_TX_ABRT_SOURCE: usize = 0x80;
const IC_ENABLE_STATUS: usize = 0x9c;
const IC_COMP_TYPE: usize = 0xfc;
const LPSS_RESETS: usize = 0x204;

pub const DW_IC_COMP_TYPE_VALUE: u32 = 0x4457_0140;

/// Intel LPSS Serial IO I2C PCI controller IDs (Panther Lake, Arrow Lake, Meteor Lake).
/// Excludes unrelated class `0x0c8000` functions such as the BIOS SPI Flash controller (`8086:e423`).
pub(crate) fn is_supported_pci(vendor: u16, device: u16) -> bool {
    vendor == 0x8086
        && matches!(
            device,
            0xe450 | 0xe451 | 0xe478..=0xe47b
                | 0x7750 | 0x7751 | 0x7778..=0x777b
                | 0x7e50 | 0x7e51 | 0x7e78..=0x7e7b
        )
}

const IC_CON_MASTER: u32 = 1 << 0;
const IC_CON_SPEED_FAST: u32 = 2 << 1;
const IC_CON_RESTART_EN: u32 = 1 << 5;
const IC_CON_SLAVE_DISABLE: u32 = 1 << 6;

const IC_ENABLE_ENABLE: u32 = 1 << 0;
const IC_ENABLE_ABORT: u32 = 1 << 1;

const IC_STATUS_ACTIVITY: u32 = 1 << 0;
const IC_STATUS_TFNF: u32 = 1 << 1;
const IC_STATUS_TFE: u32 = 1 << 2;
const IC_STATUS_RFNE: u32 = 1 << 3;
const IC_STATUS_MST_ACTIVITY: u32 = 1 << 5;

const IC_INTR_TX_ABRT: u32 = 1 << 6;

const CMD_READ: u32 = 1 << 8;
const CMD_STOP: u32 = 1 << 9;
const CMD_RESTART: u32 = 1 << 10;

/// Minimum interval between idle I2C-HID input polls (8 ms = 125 Hz, matching
/// the 120 Hz display cadence without starving the touchpad MCU's I2C handler).
const POLL_INTERVAL_NS: u64 = 8_000_000;
const TRANSFER_TIMEOUT_NS: u64 = 50_000_000;
const HARD_RECOVER_INTERVAL_NS: u64 = 2_000_000_000;

#[derive(Debug, PartialEq, Eq)]
pub enum ProbeError {
    Io(HostError),
    Unsupported(u32),
    Timeout,
    Abort(u32),
    InvalidDescriptor,
}

pub struct NativeI2cHid {
    host: &'static BootstrapHost,
    device: Device<'static>,
    addr: u8,
    descriptor: HidDescriptor,
    decoder: TouchpadDecoder,
    last_poll_ns: u64,
    last_event_ns: u64,
    ptp_enabled: bool,
    feat04: Option<u8>,
    feat0b: Option<u8>,
    consecutive_errors: u8,
    last_hard_recover_ns: u64,
    recover_logs: u8,
}

impl NativeI2cHid {
    pub fn descriptor(&self) -> HidDescriptor {
        self.descriptor
    }

    pub fn ptp_enabled(&self) -> bool {
        self.ptp_enabled
    }

    pub fn feature_summary(&self) -> (Option<u8>, Option<u8>) {
        (self.feat04, self.feat0b)
    }

    /// Probe an already-claimed Intel LPSS DesignWare I2C controller for an
    /// I2C-HID touchpad at address `0x2C` (Sensel `SNSL0035:00`). On failure,
    /// powers the controller down into PCI D3hot and returns `(error, d3hot)`.
    pub fn probe(
        host: &'static BootstrapHost,
        device: Device<'static>,
    ) -> Result<Self, (ProbeError, bool)> {
        let probed = (|| -> Result<(HidDescriptor, bool, Option<u8>, Option<u8>), ProbeError> {
            device.enable_memory().map_err(ProbeError::Io)?;
            let mut bar = device.bar(0).map_err(ProbeError::Io)?;
            let resets = bar.read32(LPSS_RESETS).map_err(ProbeError::Io)?;
            if resets == u32::MAX {
                return Err(ProbeError::Unsupported(resets));
            }
            if resets & 0x7 != 0x7 {
                bar.write32(LPSS_RESETS, 0x7).map_err(ProbeError::Io)?;
                let _ = bar.read32(LPSS_RESETS).map_err(ProbeError::Io)?;
            }
            let comp = bar.read32(IC_COMP_TYPE).map_err(ProbeError::Io)?;
            if comp != DW_IC_COMP_TYPE_VALUE {
                return Err(ProbeError::Unsupported(comp));
            }
            configure_master(host, &mut bar, SENSEL_I2C_ADDR)?;

            // Read 30-byte I2C-HID 1.0 descriptor from register 0x0001.
            let reg_bytes = SENSEL_HID_DESC_REG.to_le_bytes();
            let mut raw_desc = [0u8; 30];
            i2c_write_read(host, &mut bar, &reg_bytes, &mut raw_desc)?;
            let descriptor = HidDescriptor::parse(&raw_desc).ok_or(ProbeError::InvalidDescriptor)?;

            // SET_POWER(ON) followed by a 10 ms settle.
            let power_on = descriptor.set_power_on_cmd();
            i2c_write(host, &mut bar, &power_on)?;
            delay_ns(host, 10_000_000);

            // RESET and allow the Sensel MCU full settle time before draining
            // the 2-byte `0x0000` reset sentinel (2 ms was far too short,
            // racing SET_REPORT against MCU reboot).
            let reset = descriptor.reset_cmd();
            i2c_write(host, &mut bar, &reset)?;
            delay_ns(host, 150_000_000);
            let deadline = host.now_ns().saturating_add(250_000_000);
            let mut sentinel = [0xffu8; 2];
            while host.now_ns() < deadline {
                if i2c_read(host, &mut bar, &mut sentinel).is_ok() && sentinel == [0, 0] {
                    break;
                }
                delay_ns(host, 5_000_000);
            }
            // Re-assert SET_POWER(ON) after RESET matching Linux i2c_hid_open().
            let _ = i2c_write(host, &mut bar, &power_on);
            delay_ns(host, 10_000_000);

            // Enable Windows Precision Touchpad mode (Input Mode 0x04 = 0x03,
            // Selective Reporting 0x06 = 0x03). Fall back gracefully to relative
            // mouse mode (Report ID 2) if a panel rejects PTP feature reports.
            let mut ptp_enabled = false;
            if let (Some(mode_cmd), Some(sel_cmd)) = (
                descriptor.set_feature_u8_cmd(0x04, 0x03),
                descriptor.set_feature_u8_cmd(0x06, 0x03),
            ) {
                if i2c_write(host, &mut bar, &mode_cmd).is_ok() {
                    delay_ns(host, 5_000_000);
                    if i2c_write(host, &mut bar, &sel_cmd).is_ok() {
                        ptp_enabled = true;
                    }
                }
            }
            // Read back Input Mode (0x04) and Haptic Intensity (0x0b); if
            // haptic intensity reset to 0, restore ThinkPad's 70% default (0x46).
            let read_feat = |bar: &mut crate::pci_device::Bar<'_>, id: u8| -> Option<u8> {
                let cmd = descriptor.get_feature_cmd(id)?;
                let mut resp = [0u8; 4];
                i2c_write_read(host, bar, &cmd, &mut resp).ok()?;
                let len = u16::from_le_bytes([resp[0], resp[1]]);
                (len >= 4 && resp[2] == id).then_some(resp[3])
            };
            let feat04 = read_feat(&mut bar, 0x04);
            let mut feat0b = read_feat(&mut bar, 0x0b);
            if feat0b == Some(0) {
                if let Some(haptic_cmd) = descriptor.set_feature_u8_cmd(0x0b, 0x46) {
                    if i2c_write(host, &mut bar, &haptic_cmd).is_ok() {
                        feat0b = read_feat(&mut bar, 0x0b);
                    }
                }
            }
            Ok((descriptor, ptp_enabled, feat04, feat0b))
        })();
        let (descriptor, ptp_enabled, feat04, feat0b) = match probed {
            Ok(v) => v,
            Err(err) => {
                let d3 = device.suspend_d3hot().unwrap_or(false);
                return Err((err, d3));
            }
        };
        let now = host.now_ns();
        I2C_PROBED.store(true, Ordering::Release);
        Ok(Self {
            host,
            device,
            addr: SENSEL_I2C_ADDR,
            descriptor,
            decoder: TouchpadDecoder::new(),
            last_poll_ns: now,
            last_event_ns: now,
            ptp_enabled,
            feat04,
            feat0b,
            consecutive_errors: 0,
            last_hard_recover_ns: 0,
            recover_logs: 0,
        })
    }

    pub(crate) fn prepare_wait(&mut self) -> bool {
        // Never report ready solely due to elapsed time: the compositor's own
        // quiescent poll cadence wakes CPU 0 cleanly without preventing idle
        // backoff or pinning CPU 0 in 125 Hz blocking I2C transfers.
        false
    }

    fn effective_poll_interval_ns(&self, now: u64) -> u64 {
        if now.saturating_sub(self.last_event_ns) < 2_000_000_000 {
            return POLL_INTERVAL_NS;
        }
        match crate::system_power::power_profile() {
            crate::system_power::PROFILE_POWER_SAVER => 64_000_000,
            crate::system_power::PROFILE_PERFORMANCE => 16_000_000,
            _ => 32_000_000,
        }
    }
}

impl InputSource for NativeI2cHid {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            keyboard: false,
            absolute_pointer: false,
            relative_pointer: true,
        }
    }

    fn poll(&mut self, budget: usize, sink: &mut dyn InputSink) -> Result<usize, Error> {
        I2C_POLLS.fetch_add(1, Ordering::Relaxed);
        if budget == 0 {
            return Ok(0);
        }
        let now = self.host.now_ns();
        if now.saturating_sub(self.last_poll_ns) < self.effective_poll_interval_ns(now) {
            return Ok(0);
        }
        self.last_poll_ns = now;
        let mut bar = self.device.bar(0).map_err(|_| Error::Device)?;
        let read_len = usize::from(self.descriptor.max_input_length).clamp(4, 64);
        let mut frame = [0u8; 64];
        if let Err(err) = i2c_read(self.host, &mut bar, &mut frame[..read_len]) {
            I2C_READS_ERR.fetch_add(1, Ordering::Relaxed);
            self.consecutive_errors = self.consecutive_errors.saturating_add(1);
            if self.recover_logs < 5 {
                self.recover_logs += 1;
                let st = bar.read32(IC_STATUS).unwrap_or(u32::MAX);
                let raw = bar.read32(IC_RAW_INTR_STAT).unwrap_or(u32::MAX);
                let en = bar.read32(IC_ENABLE).unwrap_or(u32::MAX);
                let rst = bar.read32(LPSS_RESETS).unwrap_or(u32::MAX);
                crate::application_runtime::record(format_args!(
                    "I2C-HID recover err={err:?} streak={} st={st:#x} raw={raw:#x} en={en:#x} rst={rst:#x}",
                    self.consecutive_errors
                ));
            }
            let _ = abort_and_recover(self.host, &mut bar, self.addr);
            self.decoder.reset();
            if self.consecutive_errors >= 3
                && now.saturating_sub(self.last_hard_recover_ns) >= HARD_RECOVER_INTERVAL_NS
            {
                self.last_hard_recover_ns = now;
                let _ = hard_recover_device(self.host, &mut bar, self.addr, self.descriptor);
                self.consecutive_errors = 0;
            }
            return Ok(0);
        }
        I2C_READS_OK.fetch_add(1, Ordering::Relaxed);
        let head4 = u32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]);
        I2C_LAST_HEAD4.store(head4, Ordering::Relaxed);
        if frame[0] != 0 || frame[1] != 0 {
            I2C_NONZERO.fetch_add(1, Ordering::Relaxed);
            I2C_LAST_NZ_HEAD4.store(head4, Ordering::Relaxed);
        }
        self.consecutive_errors = 0;
        let mut events = [Event::Resynchronize; 16];
        let emitted = self
            .decoder
            .decode_i2c_frame(&frame[..read_len], &mut events);
        if emitted > 0 {
            I2C_EVENTS.fetch_add(emitted as u64, Ordering::Relaxed);
            self.last_event_ns = now;
            sink.batch_at(&events[..emitted], now);
        }
        Ok(emitted)
    }

    fn set_led(&mut self, _led: Led, _enabled: bool) -> Result<(), Error> {
        Ok(())
    }
}

fn delay_ns(host: &BootstrapHost, ns: u64) {
    let start = host.now_ns();
    while host.now_ns().wrapping_sub(start) < ns {
        core::hint::spin_loop();
    }
}

fn set_enable(
    host: &BootstrapHost,
    bar: &mut crate::pci_device::Bar<'_>,
    enable: bool,
) -> Result<(), ProbeError> {
    let target = u32::from(enable);
    bar.write32(IC_ENABLE, target).map_err(ProbeError::Io)?;
    let start = host.now_ns();
    while host.now_ns().wrapping_sub(start) < 10_000_000 {
        let status = bar.read32(IC_ENABLE_STATUS).map_err(ProbeError::Io)?;
        if status & 1 == target {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err(ProbeError::Timeout)
}

fn configure_master(
    host: &BootstrapHost,
    bar: &mut crate::pci_device::Bar<'_>,
    addr: u8,
) -> Result<(), ProbeError> {
    set_enable(host, bar, false)?;
    bar.write32(IC_INTR_MASK, 0).map_err(ProbeError::Io)?;
    let _ = bar.read32(IC_CLR_INTR).map_err(ProbeError::Io)?;
    // Fast mode (<= 400 kHz) conservative counts for 100..133 MHz LPSS clocks,
    // with IC_SDA_HOLD >= 300 ns (35 ticks at 100 MHz = 350 ns).
    bar.write32(IC_SS_SCL_HCNT, 500).map_err(ProbeError::Io)?;
    bar.write32(IC_SS_SCL_LCNT, 600).map_err(ProbeError::Io)?;
    bar.write32(IC_FS_SCL_HCNT, 130).map_err(ProbeError::Io)?;
    bar.write32(IC_FS_SCL_LCNT, 240).map_err(ProbeError::Io)?;
    bar.write32(IC_SDA_HOLD, 35).map_err(ProbeError::Io)?;
    bar.write32(
        IC_CON,
        IC_CON_MASTER | IC_CON_SPEED_FAST | IC_CON_RESTART_EN | IC_CON_SLAVE_DISABLE,
    )
    .map_err(ProbeError::Io)?;
    bar.write32(IC_TAR, u32::from(addr & 0x7f))
        .map_err(ProbeError::Io)?;
    set_enable(host, bar, true)
}

/// Issue a DesignWare Master Abort (`IC_ENABLE.ABORT`) to emit a hardware STOP
/// on the I2C bus and flush any stalled transfer, then re-arm the master.
fn abort_and_recover(
    host: &BootstrapHost,
    bar: &mut crate::pci_device::Bar<'_>,
    addr: u8,
) -> Result<(), ProbeError> {
    let _ = bar.write32(IC_ENABLE, IC_ENABLE_ENABLE | IC_ENABLE_ABORT);
    let start = host.now_ns();
    while host.now_ns().wrapping_sub(start) < 10_000_000 {
        let Ok(en) = bar.read32(IC_ENABLE) else { break; };
        if en & IC_ENABLE_ABORT == 0 {
            break;
        }
        core::hint::spin_loop();
    }
    let _ = bar.read32(IC_CLR_TX_ABRT);
    let _ = bar.read32(IC_CLR_INTR);
    let _ = drain_rx(bar);
    configure_master(host, bar, addr)
}

/// Hard-reset the LPSS I2C host controller and re-assert the touchpad's power,
/// PTP mode, and haptic intensity without disturbing the compositor loop.
fn hard_recover_device(
    host: &BootstrapHost,
    bar: &mut crate::pci_device::Bar<'_>,
    addr: u8,
    descriptor: HidDescriptor,
) -> Result<(), ProbeError> {
    bar.write32(LPSS_RESETS, 0).map_err(ProbeError::Io)?;
    let _ = bar.read32(LPSS_RESETS).map_err(ProbeError::Io)?;
    delay_ns(host, 500_000);
    bar.write32(LPSS_RESETS, 0x7).map_err(ProbeError::Io)?;
    let _ = bar.read32(LPSS_RESETS).map_err(ProbeError::Io)?;
    delay_ns(host, 1_000_000);
    configure_master(host, bar, addr)?;
    let _ = i2c_write(host, bar, &descriptor.set_power_on_cmd());
    delay_ns(host, 5_000_000);
    if let Some(cmd) = descriptor.set_feature_u8_cmd(0x04, 0x03) {
        let _ = i2c_write(host, bar, &cmd);
    }
    if let Some(cmd) = descriptor.set_feature_u8_cmd(0x06, 0x03) {
        let _ = i2c_write(host, bar, &cmd);
    }
    if let Some(cmd) = descriptor.set_feature_u8_cmd(0x0b, 0x46) {
        let _ = i2c_write(host, bar, &cmd);
    }
    Ok(())
}

fn check_abort(bar: &mut crate::pci_device::Bar<'_>) -> Result<(), ProbeError> {
    let raw = bar.read32(IC_RAW_INTR_STAT).map_err(ProbeError::Io)?;
    if raw & IC_INTR_TX_ABRT != 0 {
        let src = bar.read32(IC_TX_ABRT_SOURCE).map_err(ProbeError::Io)?;
        let _ = bar.read32(IC_CLR_TX_ABRT).map_err(ProbeError::Io)?;
        return Err(ProbeError::Abort(src));
    }
    Ok(())
}

fn wait_idle(host: &BootstrapHost, bar: &mut crate::pci_device::Bar<'_>) -> Result<(), ProbeError> {
    let start = host.now_ns();
    while host.now_ns().wrapping_sub(start) < TRANSFER_TIMEOUT_NS {
        check_abort(bar)?;
        let st = bar.read32(IC_STATUS).map_err(ProbeError::Io)?;
        if (st & IC_STATUS_TFE != 0) && (st & (IC_STATUS_ACTIVITY | IC_STATUS_MST_ACTIVITY) == 0) {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err(ProbeError::Timeout)
}

fn drain_rx(bar: &mut crate::pci_device::Bar<'_>) -> Result<(), ProbeError> {
    for _ in 0..256 {
        let st = bar.read32(IC_STATUS).map_err(ProbeError::Io)?;
        if st & IC_STATUS_RFNE == 0 {
            break;
        }
        let _ = bar.read32(IC_DATA_CMD).map_err(ProbeError::Io)?;
    }
    Ok(())
}

fn push_cmd(
    host: &BootstrapHost,
    bar: &mut crate::pci_device::Bar<'_>,
    cmd: u32,
) -> Result<(), ProbeError> {
    let start = host.now_ns();
    while host.now_ns().wrapping_sub(start) < TRANSFER_TIMEOUT_NS {
        check_abort(bar)?;
        let st = bar.read32(IC_STATUS).map_err(ProbeError::Io)?;
        if st & IC_STATUS_TFNF != 0 {
            bar.write32(IC_DATA_CMD, cmd).map_err(ProbeError::Io)?;
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err(ProbeError::Timeout)
}

fn i2c_write(
    host: &BootstrapHost,
    bar: &mut crate::pci_device::Bar<'_>,
    bytes: &[u8],
) -> Result<(), ProbeError> {
    if bytes.is_empty() {
        return Ok(());
    }
    let _ = bar.read32(IC_CLR_INTR).map_err(ProbeError::Io)?;
    drain_rx(bar)?;
    for (i, &b) in bytes.iter().enumerate() {
        let stop = if i + 1 == bytes.len() { CMD_STOP } else { 0 };
        push_cmd(host, bar, u32::from(b) | stop)?;
    }
    wait_idle(host, bar)
}

fn i2c_read(
    host: &BootstrapHost,
    bar: &mut crate::pci_device::Bar<'_>,
    out: &mut [u8],
) -> Result<(), ProbeError> {
    if out.is_empty() {
        return Ok(());
    }
    let _ = bar.read32(IC_CLR_INTR).map_err(ProbeError::Io)?;
    drain_rx(bar)?;
    let total = out.len();
    let mut tx = 0usize;
    let mut rx = 0usize;
    let start = host.now_ns();
    while rx < total {
        check_abort(bar)?;
        let st = bar.read32(IC_STATUS).map_err(ProbeError::Io)?;
        if tx < total && (st & IC_STATUS_TFNF != 0) && (tx - rx) < 16 {
            let stop = if tx + 1 == total { CMD_STOP } else { 0 };
            bar.write32(IC_DATA_CMD, CMD_READ | stop)
                .map_err(ProbeError::Io)?;
            tx += 1;
        }
        if st & IC_STATUS_RFNE != 0 {
            out[rx] = (bar.read32(IC_DATA_CMD).map_err(ProbeError::Io)? & 0xff) as u8;
            rx += 1;
        }
        if host.now_ns().wrapping_sub(start) >= TRANSFER_TIMEOUT_NS {
            return Err(ProbeError::Timeout);
        }
        core::hint::spin_loop();
    }
    wait_idle(host, bar)
}

fn i2c_write_read(
    host: &BootstrapHost,
    bar: &mut crate::pci_device::Bar<'_>,
    write: &[u8],
    read: &mut [u8],
) -> Result<(), ProbeError> {
    if write.is_empty() {
        return i2c_read(host, bar, read);
    }
    if read.is_empty() {
        return i2c_write(host, bar, write);
    }
    let _ = bar.read32(IC_CLR_INTR).map_err(ProbeError::Io)?;
    drain_rx(bar)?;
    for &b in write {
        push_cmd(host, bar, u32::from(b))?;
    }
    let total = read.len();
    let mut tx = 0usize;
    let mut rx = 0usize;
    let start = host.now_ns();
    while rx < total {
        check_abort(bar)?;
        let st = bar.read32(IC_STATUS).map_err(ProbeError::Io)?;
        if tx < total && (st & IC_STATUS_TFNF != 0) && (tx - rx) < 16 {
            let restart = if tx == 0 { CMD_RESTART } else { 0 };
            let stop = if tx + 1 == total { CMD_STOP } else { 0 };
            bar.write32(IC_DATA_CMD, CMD_READ | restart | stop)
                .map_err(ProbeError::Io)?;
            tx += 1;
        }
        if st & IC_STATUS_RFNE != 0 {
            read[rx] = (bar.read32(IC_DATA_CMD).map_err(ProbeError::Io)? & 0xff) as u8;
            rx += 1;
        }
        if host.now_ns().wrapping_sub(start) >= TRANSFER_TIMEOUT_NS {
            return Err(ProbeError::Timeout);
        }
        core::hint::spin_loop();
    }
    wait_idle(host, bar)
}
