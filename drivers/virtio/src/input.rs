//! Virtio 1.2 §5.8: finite initialization, eventq refill, statusq and native batches.
use crate::{
    Error, Transport, Width,
    pci::Modern,
    queue::{Layout, SplitQueue},
};
use aluminos_input::{
    Axis, Button, Capabilities, Event, InputSink, InputSource, Key, KeyState, Led,
};
const BATCH: usize = 64;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AbsoluteBounds {
    pub minimum: i32,
    pub maximum: i32,
}
impl AbsoluteBounds {
    pub fn normalize(self, value: i32) -> u16 {
        let span = i64::from(self.maximum) - i64::from(self.minimum);
        if span <= 0 {
            return 0;
        }
        let value = i64::from(value.clamp(self.minimum, self.maximum)) - i64::from(self.minimum);
        (value * 65535 / span) as u16
    }
}
struct Config {
    keys: [u8; 128],
    leds: [u8; 128],
    relative: [u8; 128],
    axes: [Option<AbsoluteBounds>; 2],
    capabilities: Capabilities,
    generation: u8,
}
fn bit(bytes: &[u8; 128], code: u16) -> bool {
    let i = usize::from(code);
    i < 1024 && bytes[i / 8] & (1 << (i % 8)) != 0
}
impl Config {
    fn read<T: Transport>(t: &mut Modern<T>) -> Result<Self, Error> {
        for _ in 0..8 {
            let generation = t.generation()?;
            let mut keys = [0; 128];
            let mut leds = [0; 128];
            let mut abs = [0; 128];
            let mut relative = [0; 128];
            t.input_config(0x11, 1, &mut keys)?;
            t.input_config(0x11, 0x11, &mut leds)?;
            t.input_config(0x11, 3, &mut abs)?;
            t.input_config(0x11, 2, &mut relative)?;
            let mut axes = [None; 2];
            for axis in 0..2 {
                if bit(&abs, axis as u16) {
                    let mut b = [0; 128];
                    if t.input_config(0x12, axis as u8, &mut b)? != 20 {
                        return Err(Error::Config);
                    }
                    let minimum = i32::from_le_bytes(b[..4].try_into().unwrap());
                    let maximum = i32::from_le_bytes(b[4..8].try_into().unwrap());
                    if maximum <= minimum {
                        return Err(Error::Config);
                    }
                    axes[axis] = Some(AbsoluteBounds { minimum, maximum });
                }
            }
            let keyboard = (0..256).any(|code| bit(&keys, code) && key(code).is_some());
            let absolute_pointer = axes.iter().all(Option::is_some);
            let relative_pointer = bit(&relative, 0) && bit(&relative, 1);
            if generation != t.generation()? {
                continue;
            }
            if !keyboard && !absolute_pointer && !relative_pointer {
                return Err(Error::Unsupported);
            }
            return Ok(Self {
                keys,
                leds,
                relative,
                axes,
                capabilities: Capabilities {
                    keyboard,
                    absolute_pointer,
                    relative_pointer,
                },
                generation,
            });
        }
        Err(Error::Config)
    }
}
/// N caps each queue's descriptor count; actual hardware size may be smaller.
/// Fixed CPU storage, no allocator required. Drop/error quarantine all DMA owners.
pub struct Driver<T: Transport, const N: usize = 64> {
    transport: Modern<T>,
    eventq: SplitQueue<T::Memory, N>,
    statusq: SplitQueue<T::Memory, N>,
    event_notify: u64,
    status_notify: u64,
    config: Config,
    held: [u8; 128],
    batch: [Event; BATCH],
    batch_len: usize,
    discard: bool,
    failed: bool,
    resync_pending: bool,
    interrupts: bool,
}
impl<T: crate::InterruptSetup, const N: usize> Driver<T,N> {
    /// Bootstrap-only route setup under the transport's PCI function mask.
    /// Any partial failure quarantines queues and defers input resynchronization.
    pub fn enable_interrupts(&mut self,route:&T::Route)->Result<(),Error> {
        let result=(|| {
            if self.failed || self.interrupts {return Err(Error::Status);}
            self.healthy()?;
            let vector=self.transport.prepare_interrupts(route)?;
            if self.transport.generation()?!=self.config.generation {return Err(Error::Config);}
            self.transport.route_pair_interrupts(vector)?;
            self.transport.activate_interrupts()?;
            self.interrupts=true;
            Ok(())
        })();
        if result.is_err() {self.fail(None);}
        result
    }
}
impl<T: Transport, const N: usize> Driver<T, N> {
    pub fn initialize(backend: T, reset_attempts: usize) -> Result<Self, Error> {
        let mut transport = Modern::discover(backend)?;
        let result = (|| {
            transport.initialize(reset_attempts)?;
            let config = Config::read(&mut transport)?;
            let limit = u16::try_from(N).map_err(|_| Error::Queue)?;
            let event_size = transport.queue_size(0, limit)?;
            let status_size = transport.queue_size(1, limit)?;
            let layout = Layout::new(event_size, 8)?;
            let mut eventq = SplitQueue::new(transport.allocate(layout)?, layout)?;
            let layout = Layout::new(status_size, 8)?;
            let mut statusq = SplitQueue::new(transport.allocate(layout)?, layout)?;
            for id in 0..event_size {
                eventq.submit(id, 8, true)?;
            }
            eventq.before_doorbell();
            let event_notify = transport.configure_queue(0, event_size, eventq.addresses())?;
            statusq.before_doorbell();
            let status_notify = transport.configure_queue(1, status_size, statusq.addresses())?;
            transport.finish()?;
            eventq.before_doorbell();
            transport.notify(0, event_notify)?;
            Ok((config, eventq, statusq, event_notify, status_notify))
        })();
        match result {
            Ok((config, eventq, statusq, event_notify, status_notify)) => Ok(Self {
                transport,
                eventq,
                statusq,
                event_notify,
                status_notify,
                config,
                held: [0; 128],
                batch: [Event::Resynchronize; BATCH],
                batch_len: 0,
                discard: false,
                failed: false,
                resync_pending: false,
                interrupts: false,
            }),
            Err(e) => {
                transport.fail();
                Err(e)
            }
        }
    }
    pub fn absolute_bounds(&self, axis: Axis) -> Option<AbsoluteBounds> {
        self.config.axes[match axis {
            Axis::X => 0,
            Axis::Y => 1,
        }]
    }
    fn lost(&mut self) {
        self.discard = true;
        self.batch_len = 0;
        self.held.fill(0);
    }
    fn push(&mut self, e: Event) {
        if self.discard {
            return;
        }
        if self.batch_len == BATCH {
            self.lost();
            return;
        }
        self.batch[self.batch_len] = e;
        self.batch_len += 1;
    }
    fn event(&mut self, kind: u16, code: u16, value: u32, sink: &mut dyn InputSink) {
        if kind == 0 {
            if code == 3 {
                self.lost();
            }
            if code == 0 {
                if self.discard {
                    sink.batch(&[Event::Resynchronize]);
                } else if self.batch_len != 0 {
                    sink.batch(&self.batch[..self.batch_len]);
                }
                self.batch_len = 0;
                self.discard = false;
            }
            return;
        }
        if self.discard {
            return;
        }
        if kind == 1 && bit(&self.config.keys, code) {
            let i = usize::from(code);
            let mask = 1 << (i % 8);
            let held = self.held[i / 8] & mask != 0;
            let state = match value {
                0 => KeyState::Released,
                1 => KeyState::Pressed,
                2 => KeyState::Repeat,
                _ => return,
            };
            if (value == 0 || value == 2) && !held || value == 1 && held {
                return;
            }
            if value == 0 {
                self.held[i / 8] &= !mask;
            } else {
                self.held[i / 8] |= mask;
            }
            if let Some(key) = key(code) {
                self.push(Event::Key { key, state });
            } else if let Some(button) = button(code) {
                if value != 2 {
                    self.push(Event::Button {
                        button,
                        pressed: value == 1,
                    });
                }
            }
        } else if kind == 2 && bit(&self.config.relative, code) && value != 0 {
            // Virtio input uses the evdev REL_HWHEEL / REL_WHEEL units.
            // High-resolution companion events are ignored to avoid duplication.
            match code {
                0 | 1 => self.push(Event::Relative { axis: if code == 0 { Axis::X } else { Axis::Y }, delta: value as i32 }),
                6 => self.push(Event::Scroll { axis: Axis::X, steps: value as i32 }),
                8 => self.push(Event::Scroll { axis: Axis::Y, steps: (value as i32).saturating_neg() }),
                _ => {}
            }
        } else if kind == 3 && code < 2 {
            if let Some(bounds) = self.config.axes[usize::from(code)] {
                self.push(Event::Absolute {
                    axis: if code == 0 { Axis::X } else { Axis::Y },
                    position: bounds.normalize(value as i32),
                });
            }
        }
    }
    fn healthy(&mut self)->Result<(),Error> {
        if self.failed || self.transport.status()?!=15 {return Err(Error::Status);}
        let isr=if self.interrupts {0} else {self.transport.read_isr()?};
        if isr&2!=0 || self.transport.generation()?!=self.config.generation {return Err(Error::Config);}
        Ok(())
    }
    /// Arm both queues, then recheck completion indexes without consuming input.
    /// A false result still requires an IRQ observation in the owner's park
    /// predicate. Backpressure suppresses notifications until pending input drains.
    pub fn prepare_wait(&mut self,arm:bool)->Result<bool,Error> {
        let result=(|| {
            if self.failed {return Err(Error::Status);}
            if !self.interrupts {return Ok(false);}
            self.healthy()?;
            if !arm {
                self.eventq.suppress_notifications()?;
                self.statusq.suppress_notifications()?;
                return Ok(false);
            }
            let events=self.eventq.arm_notifications()?;
            let status=self.statusq.arm_notifications()?;
            Ok(events||status)
        })();
        if result.is_err() {self.fail(None);}
        result
    }
    fn service(&mut self, budget: usize, sink: &mut dyn InputSink) -> Result<usize, Error> {
        self.healthy()?;
        for _ in 0..N {
            if self.statusq.pop_used()?.is_none() {
                break;
            }
        }
        let mut count = 0;
        for _ in 0..budget {
            let Some(c) = self.eventq.pop_used()? else {
                break;
            };
            if c.len != 8 {
                return Err(Error::Queue);
            }
            let kind = self.eventq.read_buffer(c.id, 0, Width::U16)? as u16;
            let code = self.eventq.read_buffer(c.id, 2, Width::U16)? as u16;
            let value = self.eventq.read_buffer(c.id, 4, Width::U32)? as u32;
            self.event(kind, code, value, sink);
            self.eventq.submit(c.id, 8, true)?;
            count += 1;
        }
        if count != 0 {
            self.eventq.before_doorbell();
            self.transport.notify(0, self.event_notify)?;
        }
        Ok(count)
    }
    fn fail(&mut self, sink: Option<&mut dyn InputSink>) {
        self.failed = true;
        self.lost();
        self.transport.fail();
        self.resync_pending = sink.is_none();
        if let Some(sink) = sink {
            sink.batch(&[Event::Resynchronize]);
        }
    }
    /// Finite reset attempt. Failure returns the complete quarantined driver for
    /// retry; no allocation is freed. Success creates a non-forgeable reset proof.
    pub fn shutdown(mut self, attempts: usize) -> Result<Quiesced<T, N>, (Error, Self)> {
        match self.transport.reset(attempts) {
            Ok(()) => Ok(Quiesced { driver: self }),
            Err(e) => Err((e, self)),
        }
    }
}
/// Evidence: status zero was observed after writing whole-device reset on this
/// exact retained transport; no public method can restart it while proof exists.
/// Dropping the proof still quarantines. Reclaim is deliberately narrowly unsafe.
pub struct Quiesced<T: Transport, const N: usize> {
    driver: Driver<T, N>,
}
impl<T: Transport, const N: usize> Quiesced<T, N> {
    /// # Safety
    /// Backend must ensure reset completion really quiesces this requester on the
    /// admitted platform and prevent any other actor re-enabling it. Reclaim each
    /// returned DeviceBuffer via reclaim_quiesced before releasing its domain or
    /// device. Never resubmit copied DMA addresses. Rust lifetime owners must remain
    /// valid while reclaiming. Return order is backend, eventq memory, statusq memory.
    pub unsafe fn into_parts(self) -> (T, T::Memory, T::Memory) {
        let d = self.driver;
        unsafe {
            (
                d.transport.into_backend_quiesced(),
                d.eventq.into_memory_quiesced(),
                d.statusq.into_memory_quiesced(),
            )
        }
    }
}
impl<T: Transport, const N: usize> InputSource for Driver<T, N> {
    fn capabilities(&self) -> Capabilities {
        self.config.capabilities
    }
    fn poll(
        &mut self,
        budget: usize,
        sink: &mut dyn InputSink,
    ) -> Result<usize, aluminos_input::Error> {
        if self.resync_pending {
            sink.batch(&[Event::Resynchronize]);
            self.resync_pending = false;
        }
        match self.service(budget, sink) {
            Ok(n) => Ok(n),
            Err(e) => {
                if !self.failed {
                    self.fail(Some(sink));
                }
                Err(native_error(e))
            }
        }
    }
    fn set_led(&mut self, led: Led, enabled: bool) -> Result<(), aluminos_input::Error> {
        let code = match led {
            Led::NumLock => 0,
            Led::CapsLock => 1,
            Led::ScrollLock => 2,
        };
        if self.failed {
            return Err(aluminos_input::Error::Device);
        }
        if !bit(&self.config.leds, code) {
            return Err(aluminos_input::Error::Unsupported);
        }
        let result = (|| {
            if self.transport.status()? != 15 {
                return Err(Error::Status);
            }
            for _ in 0..N {
                if self.statusq.pop_used()?.is_none() {
                    break;
                }
            }
            let id = self.statusq.free_id().ok_or(Error::Busy)?;
            self.statusq.write_buffer(id, 0, Width::U16, 0x11)?;
            self.statusq
                .write_buffer(id, 2, Width::U16, u64::from(code))?;
            self.statusq
                .write_buffer(id, 4, Width::U32, u64::from(enabled))?;
            self.statusq.submit(id, 8, false)?;
            self.statusq.before_doorbell();
            self.transport.notify(1, self.status_notify)
        })();
        if let Err(e) = result {
            if e != Error::Busy {
                self.fail(None);
            }
            return Err(native_error(e));
        }
        Ok(())
    }
}
fn native_error(e: Error) -> aluminos_input::Error {
    match e {
        Error::Busy => aluminos_input::Error::Busy,
        Error::Unsupported => aluminos_input::Error::Unsupported,
        Error::Queue | Error::Config => aluminos_input::Error::Protocol,
        _ => aluminos_input::Error::Device,
    }
}
fn button(code: u16) -> Option<Button> {
    Some(match code {
        272 => Button::Primary,
        273 => Button::Secondary,
        274 => Button::Middle,
        275 => Button::Back,
        276 => Button::Forward,
        330 => Button::Contact,
        _ => return None,
    })
}
fn key(code: u16) -> Option<Key> {
    let label = match code {
        2..=11 => Some(b"1234567890"[usize::from(code - 2)]),
        16..=25 => Some(b"qwertyuiop"[usize::from(code - 16)]),
        30..=38 => Some(b"asdfghjkl"[usize::from(code - 30)]),
        44..=50 => Some(b"zxcvbnm"[usize::from(code - 44)]),
        12 => Some(b'-'),
        13 => Some(b'='),
        26 => Some(b'['),
        27 => Some(b']'),
        39 => Some(b';'),
        40 => Some(b'\''),
        41 => Some(b'`'),
        43 => Some(b'\\'),
        51 => Some(b','),
        52 => Some(b'.'),
        53 => Some(b'/'),
        57 => Some(b' '),
        _ => None,
    };
    if let Some(c) = label {
        return Some(Key::Us(c as char));
    }
    Some(match code {
        1 => Key::Escape,
        14 => Key::Backspace,
        15 => Key::Tab,
        28 => Key::Enter,
        29 => Key::LeftControl,
        42 => Key::LeftShift,
        54 => Key::RightShift,
        56 => Key::LeftAlt,
        58 => Key::CapsLock,
        59..=68 => Key::Function((code - 58) as u8),
        69 => Key::NumLock,
        70 => Key::ScrollLock,
        87 => Key::Function(11),
        88 => Key::Function(12),
        97 => Key::RightControl,
        100 => Key::RightAlt,
        102 => Key::Home,
        103 => Key::Up,
        104 => Key::PageUp,
        105 => Key::Left,
        106 => Key::Right,
        107 => Key::End,
        108 => Key::Down,
        109 => Key::PageDown,
        110 => Key::Insert,
        111 => Key::Delete,
        125 => Key::LeftMeta,
        126 => Key::RightMeta,
        _ => return None,
    })
}
