//! Native PS/2 (`i8042`) keyboard input backed by ACPI-admitted SystemIO ports `0x60`/`0x64`.
#![forbid(unsafe_code)]

use crate::acpi_host::BootstrapHost;
use aluminos_acpi::host::{Host, IoRange, Width};
use aluminos_input::{
    Capabilities, Error, Event, InputSink, InputSource, Led,
    ps2::Set1Decoder,
};

const PS2_DATA_PORT: u64 = 0x60;
const PS2_STATUS_PORT: u64 = 0x64;
const STATUS_OBF: u8 = 1 << 0;
const STATUS_AUXB: u8 = 1 << 5;

pub struct NativePs2 {
    host: &'static BootstrapHost,
    data: IoRange,
    status: IoRange,
    decoder: Set1Decoder,
}

impl NativePs2 {
    /// Probe an ACPI-advertised `i8042` keyboard controller without issuing
    /// destructive controller resets that could disturb laptop EC firmware.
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
        // Drain any stale pre-boot scancodes from the output buffer.
        for _ in 0..64 {
            let Ok(st) = host.io_read(&status, 0, Width::U8) else { break };
            if (st as u8 & STATUS_OBF) == 0 {
                break;
            }
            let _ = host.io_read(&data, 0, Width::U8);
        }
        Some(Self {
            host,
            data,
            status,
            decoder: Set1Decoder::new(),
        })
    }

    pub(crate) fn prepare_wait(&mut self) -> bool {
        self.host
            .io_read(&self.status, 0, Width::U8)
            .ok()
            .is_some_and(|st| {
                let b = st as u8;
                b != 0xff && (b & (STATUS_OBF | STATUS_AUXB)) == STATUS_OBF
            })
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
            if st == 0xff || (st & STATUS_OBF) == 0 {
                break;
            }
            let byte = self
                .host
                .io_read(&self.data, 0, Width::U8)
                .map_err(|_| Error::Device)? as u8;
            processed += 1;
            // Skip auxiliary (PS/2 mouse/touchpad) bytes so they never desync keyboard decoding.
            if (st & STATUS_AUXB) != 0 {
                continue;
            }
            if let Some(event) = self.decoder.feed(byte) {
                events[emitted] = event;
                emitted += 1;
            }
        }
        if emitted > 0 {
            sink.batch_at(&events[..emitted], observed_ns);
        }
        Ok(processed)
    }

    fn set_led(&mut self, _led: Led, _enabled: bool) -> Result<(), Error> {
        Ok(())
    }
}
