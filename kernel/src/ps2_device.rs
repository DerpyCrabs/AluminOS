//! Native PS/2 (`i8042`) keyboard input backed by ACPI-admitted SystemIO ports `0x60`/`0x64`.
#![forbid(unsafe_code)]

use crate::acpi_host::BootstrapHost;
use aluminos_acpi::host::{Host, IoRange, Width};
use aluminos_input::{
    Capabilities, Error, Event, InputSink, InputSource, Led,
    ps2::Set1Decoder,
};
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

static PS2_PROBED: AtomicBool = AtomicBool::new(false);
static PS2_POLLS: AtomicU64 = AtomicU64::new(0);
static PS2_BYTES: AtomicU64 = AtomicU64::new(0);
static PS2_AUX_SKIPPED: AtomicU64 = AtomicU64::new(0);
static PS2_EVENTS: AtomicU64 = AtomicU64::new(0);
static PS2_LAST_STATUS: AtomicU8 = AtomicU8::new(0);
static PS2_LAST_BYTE: AtomicU8 = AtomicU8::new(0);
static EC_PROBED: AtomicBool = AtomicBool::new(false);
static EC_LAST_STATUS: AtomicU8 = AtomicU8::new(0);
static EC_QUERIES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn describe(out: &mut alloc::string::String) {
    use core::fmt::Write;
    let _ = writeln!(
        out,
        "ps2 probed={} polls={} st={:#04x} bytes={} aux={} events={} last={:#04x} ec=(probed={} st={:#04x} q={})",
        PS2_PROBED.load(Ordering::Relaxed),
        PS2_POLLS.load(Ordering::Relaxed),
        PS2_LAST_STATUS.load(Ordering::Relaxed),
        PS2_BYTES.load(Ordering::Relaxed),
        PS2_AUX_SKIPPED.load(Ordering::Relaxed),
        PS2_EVENTS.load(Ordering::Relaxed),
        PS2_LAST_BYTE.load(Ordering::Relaxed),
        EC_PROBED.load(Ordering::Relaxed),
        EC_LAST_STATUS.load(Ordering::Relaxed),
        EC_QUERIES.load(Ordering::Relaxed),
    );
}

const PS2_DATA_PORT: u64 = 0x60;
const PS2_STATUS_PORT: u64 = 0x64;
const EC_STATUS_SCI_EVT: u8 = 1 << 5;
const STATUS_OBF: u8 = 1 << 0;
const STATUS_IBF: u8 = 1 << 1;
const STATUS_AUXB: u8 = 1 << 5;
const CMD_READ_CTR: u8 = 0x20;
const CMD_WRITE_CTR: u8 = 0x60;
const CMD_DISABLE_AUX: u8 = 0xA7;
const CMD_DISABLE_KBD: u8 = 0xAD;
const CMD_ENABLE_KBD: u8 = 0xAE;
const KBD_CMD_ENABLE_SCAN: u8 = 0xF4;
const CTR_KBDINT: u8 = 1 << 0;
const CTR_AUXINT: u8 = 1 << 1;
const CTR_KBDDIS: u8 = 1 << 4;
const CTR_AUXDIS: u8 = 1 << 5;
const CTR_XLATE: u8 = 1 << 6;

pub struct NativePs2 {
    host: &'static BootstrapHost,
    data: IoRange,
    status: IoRange,
    decoder: Set1Decoder,
    initial_status: u8,
    ctr_before: Option<u8>,
    ctr_after: Option<u8>,
    scan_ack: Option<u8>,
}

fn wait_ibf_clear(host: &BootstrapHost, status: &IoRange, timeout_ns: u64) -> bool {
    let start = host.now_ns();
    while host.now_ns().wrapping_sub(start) < timeout_ns {
        let Ok(st) = host.io_read(status, 0, Width::U8) else { return false; };
        if (st as u8 & STATUS_IBF) == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn wait_obf_set(host: &BootstrapHost, status: &IoRange, timeout_ns: u64) -> Option<u8> {
    let start = host.now_ns();
    while host.now_ns().wrapping_sub(start) < timeout_ns {
        let Ok(st) = host.io_read(status, 0, Width::U8) else { return None; };
        let b = st as u8;
        if b != 0xff && (b & STATUS_OBF) != 0 {
            return Some(b);
        }
        core::hint::spin_loop();
    }
    None
}

fn drain_output(host: &BootstrapHost, status: &IoRange, data: &IoRange) {
    for _ in 0..64 {
        let Ok(st) = host.io_read(status, 0, Width::U8) else { break; };
        if st as u8 == 0xff || (st as u8 & STATUS_OBF) == 0 {
            break;
        }
        let _ = host.io_read(data, 0, Width::U8);
    }
}

impl NativePs2 {
    /// Probe and activate an ACPI-advertised `i8042` keyboard controller without
    /// issuing destructive controller resets (`0xAA`/`0xFF`) that could disturb
    /// laptop EC firmware.
    pub fn probe(host: &'static BootstrapHost) -> Option<Self> {
        let data = host.io_map(PS2_DATA_PORT, 1).ok()?;
        let status = match host.io_map(PS2_STATUS_PORT, 1) {
            Ok(range) => range,
            Err(_) => {
                host.io_unmap(data);
                return None;
            }
        };
        let initial = match host.io_read(&status, 0, Width::U8) {
            Ok(value) => value as u8,
            Err(_) => {
                host.io_unmap(status);
                host.io_unmap(data);
                return None;
            }
        };
        if initial == 0xff {
            host.io_unmap(status);
            host.io_unmap(data);
            return None;
        }
        drain_output(host, &status, &data);

        // Temporarily pause both ports while updating the controller command byte
        // so stale scancodes/AUX bytes do not race our CTR readback.
        if wait_ibf_clear(host, &status, 20_000_000) {
            let _ = host.io_write(&status, 0, Width::U8, u32::from(CMD_DISABLE_KBD));
        }
        if wait_ibf_clear(host, &status, 20_000_000) {
            let _ = host.io_write(&status, 0, Width::U8, u32::from(CMD_DISABLE_AUX));
        }
        drain_output(host, &status, &data);

        let mut ctr_before = None;
        let mut ctr_after = None;
        if wait_ibf_clear(host, &status, 20_000_000)
            && host.io_write(&status, 0, Width::U8, u32::from(CMD_READ_CTR)).is_ok()
            && wait_obf_set(host, &status, 20_000_000).is_some()
            && let Ok(raw) = host.io_read(&data, 0, Width::U8)
        {
            let before = raw as u8;
            // Enable KBD clock (clear KBDDIS), disable AUX clock (set AUXDIS),
            // enable Set-2->Set-1 translation (set XLATE), and keep legacy IRQs
            // masked for clean polling.
            let after = (before & !(CTR_KBDINT | CTR_AUXINT | CTR_KBDDIS)) | CTR_AUXDIS | CTR_XLATE;
            ctr_before = Some(before);
            if wait_ibf_clear(host, &status, 20_000_000)
                && host.io_write(&status, 0, Width::U8, u32::from(CMD_WRITE_CTR)).is_ok()
                && wait_ibf_clear(host, &status, 20_000_000)
                && host.io_write(&data, 0, Width::U8, u32::from(after)).is_ok()
            {
                ctr_after = Some(after);
            }
        }

        // Re-enable the primary keyboard port and tell the keyboard to scan.
        if wait_ibf_clear(host, &status, 20_000_000) {
            let _ = host.io_write(&status, 0, Width::U8, u32::from(CMD_ENABLE_KBD));
        }
        drain_output(host, &status, &data);
        let mut scan_ack = None;
        if wait_ibf_clear(host, &status, 20_000_000)
            && host.io_write(&data, 0, Width::U8, u32::from(KBD_CMD_ENABLE_SCAN)).is_ok()
            && wait_obf_set(host, &status, 50_000_000).is_some()
            && let Ok(ack) = host.io_read(&data, 0, Width::U8)
        {
            scan_ack = Some(ack as u8);
        }
        drain_output(host, &status, &data);
        PS2_PROBED.store(true, Ordering::Release);
        PS2_LAST_STATUS.store(initial, Ordering::Relaxed);
        if let Some(st) = aluminos_acpi::pci::ec_status() {
            EC_PROBED.store(true, Ordering::Release);
            EC_LAST_STATUS.store(st, Ordering::Relaxed);
        }

        Some(Self {
            host,
            data,
            status,
            decoder: Set1Decoder::new(),
            initial_status: initial,
            ctr_before,
            ctr_after,
            scan_ack,
        })
    }

    pub(crate) fn probe_summary(&self) -> (u8, Option<u8>, Option<u8>, Option<u8>) {
        (self.initial_status, self.ctr_before, self.ctr_after, self.scan_ack)
    }

    pub(crate) fn prepare_wait(&mut self) -> bool {
        let kbd_ready = self.host
            .io_read(&self.status, 0, Width::U8)
            .ok()
            .is_some_and(|st| {
                let b = st as u8;
                b != 0xff && (b & (STATUS_OBF | STATUS_AUXB)) == STATUS_OBF
            });
        if kbd_ready {
            return true;
        }
        aluminos_acpi::pci::ec_status().is_some_and(|st| {
            EC_PROBED.store(true, Ordering::Release);
            EC_LAST_STATUS.store(st, Ordering::Relaxed);
            st != 0xff && (st & EC_STATUS_SCI_EVT) != 0
        })
    }

    fn poll_ec_query(&self) -> Option<u8> {
        if let Some(st) = aluminos_acpi::pci::ec_status() {
            EC_PROBED.store(true, Ordering::Release);
            EC_LAST_STATUS.store(st, Ordering::Relaxed);
            if st == 0xff || (st & EC_STATUS_SCI_EVT) == 0 {
                return None;
            }
        } else {
            return None;
        }
        let q = aluminos_acpi::pci::poll_ec_query()?;
        EC_QUERIES.fetch_add(1, Ordering::Relaxed);
        Some(q)
    }
}

impl InputSource for NativePs2 {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            keyboard: true,
            absolute_pointer: false,
            relative_pointer: false,
        }
    }

    fn poll(&mut self, budget: usize, sink: &mut dyn InputSink) -> Result<usize, Error> {
        PS2_POLLS.fetch_add(1, Ordering::Relaxed);
        let limit = budget.min(64);
        let mut events = [Event::Resynchronize; 32];
        let mut emitted = 0usize;
        let mut processed = 0usize;
        let observed_ns = self.host.now_ns();

        while processed < limit && emitted < events.len() {
            let st = self
                .host
                .io_read(&self.status, 0, Width::U8)
                .map_err(|_| Error::Device)? as u8;
            PS2_LAST_STATUS.store(st, Ordering::Relaxed);
            if st == 0xff || (st & STATUS_OBF) == 0 {
                break;
            }
            let byte = self
                .host
                .io_read(&self.data, 0, Width::U8)
                .map_err(|_| Error::Device)? as u8;
            PS2_BYTES.fetch_add(1, Ordering::Relaxed);
            PS2_LAST_BYTE.store(byte, Ordering::Relaxed);
            processed += 1;
            // Skip auxiliary (PS/2 mouse/touchpad) bytes so they never desync keyboard decoding.
            if (st & STATUS_AUXB) != 0 {
                PS2_AUX_SKIPPED.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            if let Some(event) = self.decoder.feed(byte) {
                observe_media_key(event);
                events[emitted] = event;
                emitted += 1;
            }
        }
        // Poll ACPI Embedded Controller SCI_EVT hotkeys (ThinkPad `_Q14`/`_Q15`
        // brightness keys, etc.) bounded to 4 queries per poll call.
        for _ in 0..4 {
            if emitted + 2 > events.len() {
                break;
            }
            let Some(query) = self.poll_ec_query() else {
                break;
            };
            processed += 1;
            use aluminos_input::{Key, KeyState, MediaKey};
            let key = match query {
                0x14 => Some(Key::Media(MediaKey::BrightnessUp)),
                0x15 => Some(Key::Media(MediaKey::BrightnessDown)),
                _ => {
                    static EC_LOG: AtomicU64 = AtomicU64::new(0);
                    if EC_LOG.fetch_add(1, Ordering::Relaxed) < 16 {
                        crate::application_runtime::log_line(format_args!(
                            "AluminOS: EC hotkey query={query:#04x}"
                        ));
                    }
                    None
                }
            };
            if let Some(key) = key {
                for state in [KeyState::Pressed, KeyState::Released] {
                    let event = Event::Key { key, state };
                    observe_media_key(event);
                    events[emitted] = event;
                    emitted += 1;
                }
            }
        }
        if emitted > 0 {
            PS2_EVENTS.fetch_add(emitted as u64, Ordering::Relaxed);
            sink.batch_at(&events[..emitted], observed_ns);
        }
        Ok(processed)
    }

    fn set_led(&mut self, _led: Led, _enabled: bool) -> Result<(), Error> {
        Ok(())
    }
}

fn observe_media_key(event: Event) {
    use aluminos_input::{Key, KeyState, MediaKey};
    use crate::audio_session::Adjustment;
    crate::intel_backlight::observe_event(event);
    let Event::Key { key: Key::Media(key), state } = event else {
        return;
    };
    let change = match (key, state) {
        (MediaKey::VolumeUp, KeyState::Pressed | KeyState::Repeat) => Adjustment::Louder,
        (MediaKey::VolumeDown, KeyState::Pressed | KeyState::Repeat) => Adjustment::Quieter,
        (MediaKey::Mute, KeyState::Pressed) => Adjustment::ToggleMute,
        _ => return,
    };
    crate::audio_session::OUTPUT_VOLUME.adjust(change);
}
