//! Bounded HDA control and PCM DMA lifecycle with retained transport ownership.
use crate::{
    Command, Error,
    hda_ffi::{self as ffi, HdaIo, HdaRequest},
    pcm::Position,
};
use core::mem::ManuallyDrop;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    PositionJump {
        bytes: u64,
        elapsed_ns: u64,
        fifo: u32,
    },
    StreamState {
        status: u32,
        control: u32,
    },
    Io,
    Address,
    Unsupported,
    Timeout(u16),
    Protocol(crate::Error),
    Failed,
}
impl From<crate::Error> for Fault {
    fn from(e: crate::Error) -> Self {
        Self::Protocol(e)
    }
}

#[derive(Clone, Copy)]
pub enum Width {
    U8,
    U16,
    U32,
}

/// Exclusive claimed controller and two retained, non-overlapping DMA rings.
/// Rings provide space for 256 entries each. Accessors perform checked volatile
/// device accesses; publication/acquisition supply the platform DMA barriers.
/// No PCM stream may be active when this control-plane owner is initialized.
pub trait Transport {
    fn read(&mut self, register: u16, width: Width) -> Result<u32, Fault>;
    fn write(&mut self, register: u16, width: Width, value: u32) -> Result<(), Fault>;
    /// Hardware property supplied by the authenticated adapter, not detected by timeout.
    fn corb_reset_self_clears(&self) -> bool {
        false
    }
    fn corb_address(&self) -> u64;
    fn rirb_address(&self) -> u64;
    fn write_command(&mut self, index: u16, word: u32) -> Result<(), Fault>;
    fn read_response(&mut self, index: u16) -> Result<(u32, u32), Fault>;
    fn publish(&mut self);
    fn acquire(&mut self);
    fn now_ns(&self) -> u64;
    /// Bounded yield/stall advancing the monotonic clock; never alters registers.
    fn wait(&mut self);
}

// Request codes in controller.derp. A single slot owns both rings and the stream.
const START: u8 = 1;
const EXEC: u8 = 2;
const D0: u8 = 3;
const PRIME: u8 = 4;
const OUTPUT: u8 = 5;
const STREAM: u8 = 6;
const POSITION: u8 = 7;
const CLOCK: u8 = 8;
const COPY: u8 = 9;
const STOP_OUTPUT: u8 = 10;
const STOP: u8 = 11;

impl HdaRequest {
    fn new(op: u8) -> Self {
        Self {
            op,
            ..Default::default()
        }
    }
}

impl Fault {
    pub(crate) fn check(status: u32) -> Result<(), Self> {
        match status {
            0..=7 => crate::protocol(status).map_err(Self::Protocol),
            8 => Err(Self::Io),
            9 => Err(Self::Address),
            10 => Err(Self::Unsupported),
            _ => Err(Self::Failed),
        }
    }

    fn encode(self, reply: &mut HdaIo) {
        reply.status = match self {
            Self::Protocol(error) => error as u32 + 1,
            Self::Io => 8,
            Self::Address => 9,
            Self::Unsupported => 10,
            Self::Timeout(reg) => {
                reply.reg = reg;
                11
            }
            Self::Failed => 12,
            Self::PositionJump {
                bytes,
                elapsed_ns,
                fifo,
            } => {
                reply.address = bytes;
                reply.time = elapsed_ns;
                reply.value = fifo;
                13
            }
            Self::StreamState { status, control } => {
                reply.value = status;
                reply.extra = control;
                14
            }
        };
    }
}

impl HdaIo {
    fn result(self) -> Result<Self, Fault> {
        match self.status {
            11 => Err(Fault::Timeout(self.reg)),
            13 => Err(Fault::PositionJump {
                bytes: self.address,
                elapsed_ns: self.time,
                fifo: self.value,
            }),
            14 => Err(Fault::StreamState {
                status: self.value,
                control: self.extra,
            }),
            status => Fault::check(status).map(|()| self),
        }
    }

    fn width(self) -> Result<Width, Fault> {
        match self.width {
            1 => Ok(Width::U8),
            2 => Ok(Width::U16),
            4 => Ok(Width::U32),
            _ => Err(Fault::Io),
        }
    }

    fn position(self) -> Position {
        Position {
            frames: self.frames,
            observed_ns: self.time,
        }
    }
}

pub struct Controller<T: Transport> {
    // Only explicit, successful shutdown returns the DMA allocations.
    io: ManuallyDrop<Option<T>>,
    id: u64,
}

impl<T: Transport> Drop for Controller<T> {
    fn drop(&mut self) {
        if self.id != 0 {
            // Retire only the software slot. DMA may still be live, so io stays
            // in ManuallyDrop even if initialization failed before the first write.
            let retired = ffi::hda_quarantine(self.id);
            debug_assert!(retired);
        }
    }
}

impl<T: Transport> Controller<T> {
    pub fn start(io: T) -> Result<Self, (Self, Fault)> {
        let id = ffi::hda_claim(
            io.corb_address(),
            io.rirb_address(),
            io.corb_reset_self_clears(),
        );
        let mut owner = Self {
            io: ManuallyDrop::new(Some(io)),
            id,
        };
        if id == 0 {
            return Err((owner, Fault::Protocol(Error::Busy)));
        }
        match owner.control(HdaRequest::new(START)) {
            Ok(_) => Ok(owner),
            Err(error) => Err((owner, error)),
        }
    }

    // Complete each action outside the slot lock. Even failed accesses must
    // resume the request so the engine can reset or quarantine the stream.
    fn run(
        &mut self,
        req: HdaRequest,
        mut playback: impl FnMut(&mut T, HdaIo) -> Result<(), Fault>,
    ) -> Result<HdaIo, Fault> {
        let io = self.io.as_mut().unwrap();
        let mut a = ffi::hda_begin(self.id, req);
        while a.action != 0 {
            let mut reply = HdaIo {
                seq: a.seq,
                ..Default::default()
            };
            let result = (|| {
                match a.action {
                    1 => reply.value = io.read(a.reg, a.width()?)?,
                    2 => io.write(a.reg, a.width()?, a.value)?,
                    3 => io.write_command(a.index, a.value)?,
                    4 => (reply.value, reply.extra) = io.read_response(a.index)?,
                    5 => io.publish(),
                    6 => io.acquire(),
                    7 => reply.time = io.now_ns(),
                    8 => io.wait(),
                    9 | 10 => playback(io, a)?,
                    _ => return Err(Fault::Failed),
                }
                Ok(())
            })();
            if let Err(fault) = result {
                fault.encode(&mut reply);
            }
            a = ffi::hda_step(self.id, reply);
        }
        a.result()
    }

    fn control(&mut self, req: HdaRequest) -> Result<HdaIo, Fault> {
        self.run(req, |_, _| Err(Fault::Failed))
    }

    pub fn codecs(&self) -> u16 {
        ffi::hda_codecs(self.id)
    }
    pub fn power_d0(&mut self, codec: u8, node: u8) -> Result<(), Fault> {
        self.control(HdaRequest {
            codec,
            node,
            ..HdaRequest::new(D0)
        })?;
        Ok(())
    }
    pub fn execute(&mut self, command: Command) -> Result<u32, Fault> {
        Ok(self
            .control(HdaRequest {
                word: command.word(),
                ..HdaRequest::new(EXEC)
            })?
            .value)
    }
    /// Stop the PCM engine before allowing its descriptor/sample memory to return.
    pub fn stop_output(&mut self) -> Result<(), Fault> {
        self.control(HdaRequest::new(STOP_OUTPUT))?;
        Ok(())
    }
    /// Return genuine hardware owners only after PCM and command DMA stop.
    /// On failure this owner stays quarantined and may be retried or retained.
    pub fn stop(mut self) -> Result<T, (Self, Fault)> {
        if self.id != 0 {
            if let Err(e) = self.control(HdaRequest::new(STOP)) {
                return Err((self, e));
            }
            self.id = 0;
        }
        Ok(self.io.take().unwrap())
    }
}

impl<T: crate::pcm::PlaybackTransport> Controller<T> {
    fn playback(&mut self, mut req: HdaRequest, samples: &[i16]) -> Result<HdaIo, Fault> {
        req.layout = self.io.as_ref().unwrap().playback_layout().into();
        req.samples = samples.len();
        self.run(req, |io, a| match a.action {
            9 => {
                let desc = ffi::HdaDescriptor {
                    address: a.address,
                    length: a.value,
                    ioc: a.extra,
                };
                io.write_descriptor(a.index, desc.bytes())
            }
            10 => io.write_period(a.index, samples),
            _ => Err(Fault::Failed),
        })
    }

    /// Start the first dedicated output engine; its index comes from GCAP, not PCI ID.
    /// Codec routing must already select the same nonzero stream tag and PCM format.
    pub fn start_output(&mut self, tag: u8) -> Result<(), Fault> {
        self.playback(
            HdaRequest {
                tag,
                ..HdaRequest::new(OUTPUT)
            },
            &[],
        )?;
        Ok(())
    }
    pub fn prime_output(&mut self, samples: &[i16]) -> Result<(), Fault> {
        self.playback(HdaRequest::new(PRIME), samples)?;
        Ok(())
    }
    pub fn stream_clock(&mut self) -> Result<(Position, u64, bool), Fault> {
        let clock = self.control(HdaRequest::new(CLOCK))?;
        Ok((clock.position(), clock.next, clock.value != 0))
    }
    /// Start continuous output from a fully initialized ring. Unlike the static
    /// probe, every consumed period must be replaced before its next fetch.
    pub fn start_stream(&mut self, tag: u8) -> Result<(), Fault> {
        self.start_buffered_stream(tag, 0)
    }
    pub fn start_buffered_stream(&mut self, tag: u8, codec_buffer: u32) -> Result<(), Fault> {
        self.playback(
            HdaRequest {
                tag,
                buffer: codec_buffer,
                ..HdaRequest::new(STREAM)
            },
            &[],
        )?;
        Ok(())
    }
    pub fn try_write_period(&mut self, samples: &[i16]) -> Result<bool, Fault> {
        Ok(self.playback(HdaRequest::new(COPY), samples)?.value != 0)
    }
    pub fn output_position(&mut self) -> Result<Position, Fault> {
        Ok(self.control(HdaRequest::new(POSITION))?.position())
    }
}

#[test]
fn failed_start_and_drop_recycle_all_slots_without_writes() {
    struct Offline;
    impl Transport for Offline {
        fn corb_address(&self) -> u64 {
            4096
        }
        fn rirb_address(&self) -> u64 {
            8192
        }
        fn read(&mut self, _: u16, _: Width) -> Result<u32, Fault> {
            Err(Fault::Timeout(0x1234))
        }
        fn write(&mut self, _: u16, _: Width, _: u32) -> Result<(), Fault> {
            unreachable!()
        }
        fn write_command(&mut self, _: u16, _: u32) -> Result<(), Fault> {
            unreachable!()
        }
        fn read_response(&mut self, _: u16) -> Result<(u32, u32), Fault> {
            unreachable!()
        }
        fn publish(&mut self) {
            unreachable!()
        }
        fn acquire(&mut self) {
            unreachable!()
        }
        fn now_ns(&self) -> u64 {
            unreachable!()
        }
        fn wait(&mut self) {
            unreachable!()
        }
    }

    for _ in 0..2 {
        let owners: [_; 8] = core::array::from_fn(|_| match Controller::start(Offline) {
            Err((owner, Fault::Timeout(0x1234))) => owner,
            _ => panic!("missing slot or incorrect I/O fault"),
        });
        let Err((denied, Fault::Protocol(Error::Busy))) = Controller::start(Offline) else {
            panic!("claimed a ninth slot");
        };
        assert!(denied.stop().is_ok());
        drop(owners);
    }
}
