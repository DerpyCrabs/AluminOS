//! Virtio 1.2 §5.14 message-based, interleaved S16 stereo/48kHz playback.
//! All queues and transport are retained on failure; no DMA lifetime escapes.
use crate::{
    Error, Transport, Width,
    pci::{DeviceKind, Modern},
    queue::SplitQueue,
    vq_ffi::{VqJob, check},
};
const PERIOD_BYTES: usize = 1920;
pub struct Driver<T: Transport> {
    transport: Modern<T>,
    queues: [SplitQueue<T::Memory, 2>; 4],
    stream: u32,
    budget: usize,
}
impl<T: Transport> Driver<T> {
    pub fn initialize(backend: T, budget: usize) -> Result<Self, Error> {
        let mut transport = Modern::discover_device(backend, DeviceKind::Sound)?;
        let result = (|| {
            transport.initialize(budget)?;
            let queues = [
                transport.queue(0)?,
                transport.queue(1)?,
                transport.queue(2)?,
                transport.queue(3)?,
            ];
            transport.finish()?;
            Ok(queues)
        })();
        let queues = match result {
            Ok(value) => value,
            Err(e) => {
                transport.fail();
                return Err(e);
            }
        };
        let mut driver = Self {
            transport,
            queues,
            stream: 0,
            budget,
        };
        let result = (|| {
            let generation = driver.transport.generation()?;
            let streams = driver.transport.device_read(4, Width::U32)? as u32;
            if streams == 0 || streams > 64 || generation != driver.transport.generation()? {
                return Err(Error::Config);
            }
            for stream in 0..streams {
                let mut response = [0u8; 36];
                let mut request = [0u8; 16];
                for (at, value) in [(0, 0x100u32), (4, stream), (8, 1), (12, 32)] {
                    request[at..at + 4].copy_from_slice(&value.to_le_bytes());
                }
                driver.request(&request, &mut response, budget, false)?;
                let formats = u64::from_le_bytes(response[12..20].try_into().unwrap());
                let rates = u64::from_le_bytes(response[20..28].try_into().unwrap());
                if response[28] == 0
                    && response[29] <= 2
                    && response[30] >= 2
                    && formats & (1 << 5) != 0
                    && rates & (1 << 7) != 0
                {
                    driver.stream = stream;
                    return Ok(());
                }
            }
            Err(Error::Unsupported)
        })();
        if let Err(e) = result {
            driver.fail();
            return Err(e);
        }
        Ok(driver)
    }
    fn fail(&mut self) {
        self.transport.fail();
    }
    fn request(
        &mut self,
        request: &[u8],
        response: &mut [u8],
        budget: usize,
        discard: bool,
    ) -> Result<(), Error> {
        if budget == 0 {
            return Err(Error::Bounds);
        }
        self.submit(0, request, discard)?;
        for _ in 0..budget {
            if self.poll(0, response)?.is_some() {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        self.fail();
        Err(Error::Busy)
    }
    fn submit(&mut self, index: usize, request: &[u8], discard: bool) -> Result<(), Error> {
        let selection = self.transport.job(VqJob {
            index: index as u32,
            code: u32::from_le_bytes(request[..4].try_into().unwrap()),
            bytes: request.len() as u32,
            discard,
            ..Default::default()
        });
        // Control requests have fixed sizes. A rejected SET_PARAMS indicates
        // a stream that is already configured.
        if index == 0 && selection.status == 2 {
            return Err(Error::Status);
        }
        check(selection.status)?;
        let result = (|| {
            self.transport.health(0)?;
            let queue = &mut self.queues[index];
            let plan = selection.request;
            queue.write_payload(plan.head as u16, 0, request)?;
            queue.fill_payload(plan.tail as u16, 0, plan.response as usize, 0)?;
            queue.post(plan)?;
            self.transport.kick(index as u32, queue)
        })();
        if result.is_err() {
            self.fail();
        }
        result
    }
    fn poll(&mut self, index: usize, response: &mut [u8]) -> Result<Option<()>, Error> {
        let result = (|| {
            self.transport.health(0)?;
            let queue = &mut self.queues[index];
            let Some((used, mut reply)) = self.transport.pop(index as u32, queue)? else {
                return Ok(None);
            };
            if used.len as usize == response.len() {
                queue.read_payload(used.id + 1, 0, response)?;
                reply.status = u32::from_le_bytes(response[..4].try_into().unwrap());
            }
            self.transport.reply(reply)?;
            Ok(Some(()))
        })();
        if result.is_err() {
            self.fail();
        }
        result
    }
    fn control(&mut self, code: u32, budget: usize, discard: bool) -> Result<(), Error> {
        let mut request = [0u8; 8];
        request[..4].copy_from_slice(&code.to_le_bytes());
        request[4..].copy_from_slice(&self.stream.to_le_bytes());
        self.request(&request, &mut [0; 4], budget, discard)
    }
    pub fn prepare(&mut self, budget: usize) -> Result<(), Error> {
        let mut request = [0u8; 24];
        for (at, value) in [
            (0, 0x101u32),
            (4, self.stream),
            (8, PERIOD_BYTES as u32 * 4),
            (12, PERIOD_BYTES as u32),
        ] {
            request[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        request[20..24].copy_from_slice(&[2, 5, 7, 0]);
        self.request(&request, &mut [0; 4], budget, false)?;
        self.control(0x102, budget, false)
    }
    pub fn start(&mut self, budget: usize) -> Result<(), Error> {
        self.control(0x104, budget, false)
    }
    /// Exactly one 10ms period (480 stereo frames). Completion releases the
    /// copied DMA buffer only after the host's PCM status has been acquired.
    pub fn write(&mut self, samples: &[i16], budget: usize) -> Result<(), Error> {
        use aluminos_audio::QueuedPlayback;
        if budget == 0 {
            return Err(Error::Bounds);
        }
        self.try_write_period(samples).map_err(|e| match e {
            aluminos_audio::Error::Busy => Error::Busy,
            aluminos_audio::Error::InvalidPeriod => Error::Bounds,
            _ => Error::Status,
        })?;
        for _ in 0..budget {
            if self.poll_period().map_err(|_| Error::Config)?.is_some() {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        self.fail();
        Err(Error::Busy)
    }
    pub fn stop(&mut self, budget: usize) -> Result<(), Error> {
        self.control(0x105, budget, false)
    }
    /// Stop and discard queued PCM. RELEASE makes the device flush outstanding
    /// I/O; keep its DMA storage owned until both control and TX used status are
    /// acquired. Ordinary release still rejects an unacquired pending period.
    pub fn discard(&mut self, budget: usize) -> Result<Option<aluminos_audio::Completion>, Error> {
        use aluminos_audio::QueuedPlayback;
        // A stopped stream rejects STOP. RELEASE with discard is accepted
        // only in the stopped state, and requires any TX reply to be visible.
        match self.stop(budget) {
            Ok(()) | Err(Error::Status) => {}
            Err(e) => return Err(e),
        }
        self.control(0x103, budget, true)?;
        self.poll_period().map_err(|_| Error::Queue)
    }
    pub fn release(&mut self, budget: usize) -> Result<(), Error> {
        if self.queues[2].outstanding() != 0 {
            return Err(Error::Busy);
        }
        self.control(0x103, budget, false)
    }
}

impl<T: Transport> aluminos_audio::Playback for Driver<T> {
    fn format(&self) -> aluminos_audio::Format {
        aluminos_audio::Format {
            sample_rate: 48000,
            channels: 2,
            period_frames: 480,
        }
    }
    fn begin(&mut self) -> Result<(), aluminos_audio::Error> {
        self.prepare(self.budget)
            .and_then(|()| self.start(self.budget))
            .map_err(|_| aluminos_audio::Error::Device)
    }
    fn write_period(&mut self, samples: &[i16]) -> Result<(), aluminos_audio::Error> {
        if samples.len() != PERIOD_BYTES / 2 {
            return Err(aluminos_audio::Error::InvalidPeriod);
        }
        self.write(samples, self.budget)
            .map_err(|_| aluminos_audio::Error::Device)
    }
    fn end(&mut self) -> Result<(), aluminos_audio::Error> {
        if self.queues[2].outstanding() != 0 {
            return Err(aluminos_audio::Error::Busy);
        }
        self.stop(self.budget)
            .and_then(|()| self.release(self.budget))
            .map_err(|_| aluminos_audio::Error::Device)
    }
}

impl<T: Transport> aluminos_audio::QueuedPlayback for Driver<T> {
    fn try_write_period(&mut self, samples: &[i16]) -> Result<(), aluminos_audio::Error> {
        use aluminos_audio::Error as E;
        if samples.len() != PERIOD_BYTES / 2 {
            return Err(E::InvalidPeriod);
        }
        let mut request = [0u8; PERIOD_BYTES + 4];
        request[..4].copy_from_slice(&self.stream.to_le_bytes());
        for (sample, bytes) in samples.iter().zip(request[4..].chunks_exact_mut(2)) {
            bytes.copy_from_slice(&sample.to_le_bytes());
        }
        self.submit(2, &request, false).map_err(|e| match e {
            Error::Busy => E::Busy,
            _ => E::Device,
        })
    }
    fn poll_period(&mut self) -> Result<Option<aluminos_audio::Completion>, aluminos_audio::Error> {
        let mut response = [0u8; 8];
        if self
            .poll(2, &mut response)
            .map_err(|_| aluminos_audio::Error::Device)?
            .is_none()
        {
            return Ok(None);
        }
        Ok(Some(aluminos_audio::Completion {
            frames: 480,
            latency_frames: u32::from_le_bytes(response[4..8].try_into().unwrap()) / 4,
        }))
    }
}
