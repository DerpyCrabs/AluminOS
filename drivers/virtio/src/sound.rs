//! Virtio 1.2 §5.14 message-based, interleaved S16 stereo/48kHz playback.
//! All queues and transport are retained on failure; no DMA lifetime escapes.
use crate::{
    Error, Transport, Width,
    pci::{DeviceKind, Modern},
    queue::{Layout, SplitQueue},
};
const PERIOD_BYTES: usize = 1920;
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    Prepared,
    Running,
    Stopped,
    Failed,
}
pub struct Driver<T: Transport> {
    transport: Modern<T>,
    queues: [SplitQueue<T::Memory, 2>; 4],
    notify: [u64; 4],
    stream: u32,
    budget: usize,
    tx_pending: bool,
    state: State,
}
impl<T: Transport> Driver<T> {
    pub fn initialize(backend: T, budget: usize) -> Result<Self, Error> {
        let mut transport = Modern::discover_device(backend, DeviceKind::Sound)?;
        let result = (|| {
            transport.initialize(budget)?;
            let mut queues = alloc::vec::Vec::new();
            let mut notify = [0; 4];
            for index in 0..4 {
                if transport.queue_size(index as u16, 2)? != 2 {
                    return Err(Error::Queue);
                }
                let layout = Layout::new(2, PERIOD_BYTES + 4)?;
                let mut queue = SplitQueue::new(transport.allocate(layout)?, layout)?;
                queue.before_doorbell();
                notify[index] = transport.configure_queue(index as u16, 2, queue.addresses())?;
                queues.push(queue);
            }
            transport.finish()?;
            Ok((queues.try_into().map_err(|_| Error::Queue)?, notify))
        })();
        let (queues, notify) = match result {
            Ok(value) => value,
            Err(e) => {
                transport.fail();
                return Err(e);
            }
        };
        let mut driver = Self {
            transport,
            queues,
            notify,
            stream: 0,
            budget,
            tx_pending: false,
            state: State::Idle,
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
                driver.request(0, &request, &mut response, budget)?;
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
        self.state = State::Failed;
        self.transport.fail();
    }
    fn request(
        &mut self,
        index: usize,
        request: &[u8],
        response: &mut [u8],
        budget: usize,
    ) -> Result<(), Error> {
        if self.state == State::Failed {
            return Err(Error::Status);
        }
        if budget == 0 {
            return Err(Error::Bounds);
        }
        self.submit(index,request,response.len())?;
        for _ in 0..budget {
            if self.poll(index,response)?.is_some() { return Ok(()); }
            core::hint::spin_loop();
        }
        self.fail(); Err(Error::Busy)
    }
    fn submit(&mut self,index:usize,request:&[u8],response_len:usize)->Result<(),Error> {
        let result=(|| {
            if self.state==State::Failed || self.transport.status()?!=15 {return Err(Error::Status);}
            let queue=&mut self.queues[index];
            for (at,word) in request.chunks_exact(4).enumerate() {
                queue.write_buffer(0,at*4,Width::U32,u32::from_le_bytes(word.try_into().unwrap()) as u64)?;
            }
            for at in (0..response_len).step_by(4) {queue.write_buffer(1,at,Width::U32,0)?;}
            queue.submit_request(0,request.len() as u32,1,response_len as u32)?;
            queue.before_doorbell();self.transport.notify(index as u16,self.notify[index])
        })();
        if result.is_err(){self.fail();} result
    }
    fn poll(&mut self,index:usize,response:&mut [u8])->Result<Option<()>,Error> {
        let result=(|| {
            if self.state==State::Failed || self.transport.status()?!=15 {return Err(Error::Status);}
            let queue=&mut self.queues[index];
            let Some(done)=queue.pop_used()? else {return Ok(None);};
            if done.id!=0 || done.len!=response.len() as u32 {return Err(Error::Queue);}
            for (at,word) in response.chunks_exact_mut(4).enumerate() {
                word.copy_from_slice(&(queue.read_buffer(1,at*4,Width::U32)? as u32).to_le_bytes());
            }
            if response[..4]!=0x8000u32.to_le_bytes(){return Err(Error::Config);}
            Ok(Some(()))
        })();
        if result.is_err(){self.fail();} result
    }

    fn control(&mut self, code: u32, budget: usize) -> Result<(), Error> {
        let mut request = [0u8; 8];
        request[..4].copy_from_slice(&code.to_le_bytes());
        request[4..].copy_from_slice(&self.stream.to_le_bytes());
        self.request(0, &request, &mut [0; 4], budget)
    }
    pub fn prepare(&mut self, budget: usize) -> Result<(), Error> {
        if self.state != State::Idle {
            return Err(Error::Status);
        }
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
        self.request(0, &request, &mut [0; 4], budget)?;
        self.control(0x102, budget)?;
        self.state = State::Prepared;
        Ok(())
    }
    pub fn start(&mut self, budget: usize) -> Result<(), Error> {
        if !matches!(self.state, State::Prepared | State::Stopped) {
            return Err(Error::Status);
        }
        self.control(0x104, budget)?;
        self.state = State::Running;
        Ok(())
    }
    /// Exactly one 10ms period (480 stereo frames). Completion releases the
    /// copied DMA buffer only after the host's PCM status has been acquired.
    pub fn write(&mut self,samples:&[i16],budget:usize)->Result<(),Error> {
        use aluminos_audio::QueuedPlayback;
        if budget==0 {return Err(Error::Bounds);}
        self.try_write_period(samples).map_err(|e|match e {aluminos_audio::Error::Busy=>Error::Busy,aluminos_audio::Error::InvalidPeriod=>Error::Bounds,_=>Error::Status})?;
        for _ in 0..budget {
            if self.poll_period().map_err(|_|Error::Config)?.is_some(){return Ok(());}
            core::hint::spin_loop();
        }
        self.fail();Err(Error::Busy)
    }
    pub fn stop(&mut self, budget: usize) -> Result<(), Error> {
        if self.state != State::Running {
            return Err(Error::Status);
        }
        self.control(0x105, budget)?;
        self.state = State::Stopped;
        Ok(())
    }
    /// Stop and discard queued PCM. RELEASE makes the device flush outstanding
    /// I/O; keep its DMA storage owned until both control and TX used status are
    /// acquired. Ordinary release still rejects an unacquired pending period.
    pub fn discard(&mut self,budget:usize)->Result<Option<aluminos_audio::Completion>,Error> {
        use aluminos_audio::QueuedPlayback;
        if self.state==State::Running {self.stop(budget)?;}
        if self.state!=State::Stopped {return Err(Error::Status);}
        let pending=self.tx_pending;
        self.control(0x103,budget)?;
        let completion=if pending {
            match self.poll_period() {
                Ok(Some(done))=>Some(done),
                // Virtio1.2 section5.14.6.6.5: RELEASE must not complete before
                // every pending I/O message. Missing status is a device fault.
                _=>{self.fail();return Err(Error::Queue);}
            }
        } else {None};
        self.state=State::Idle;
        Ok(completion)
    }
    pub fn release(&mut self, budget: usize) -> Result<(), Error> {
        if self.tx_pending {return Err(Error::Busy);}
        if !matches!(self.state, State::Prepared | State::Stopped) {
            return Err(Error::Status);
        }
        self.control(0x103, budget)?;
        self.state = State::Idle;
        Ok(())
    }
}
extern crate alloc;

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
        if self.tx_pending {
            return Err(aluminos_audio::Error::Busy);
        }
        self.stop(self.budget)
            .and_then(|()| self.release(self.budget))
            .map_err(|_| aluminos_audio::Error::Device)
    }
}

impl<T:Transport> aluminos_audio::QueuedPlayback for Driver<T> {
    fn try_write_period(&mut self,samples:&[i16])->Result<(),aluminos_audio::Error> {
        use aluminos_audio::Error as E;
        if self.state!=State::Running {return Err(E::Device);}
        if samples.len()!=PERIOD_BYTES/2 {return Err(E::InvalidPeriod);}
        if self.tx_pending {return Err(E::Busy);}
        let mut request=[0u8;PERIOD_BYTES+4];request[..4].copy_from_slice(&self.stream.to_le_bytes());
        for (sample,bytes) in samples.iter().zip(request[4..].chunks_exact_mut(2)){bytes.copy_from_slice(&sample.to_le_bytes());}
        self.tx_pending=true;
        self.submit(2,&request,8).map_err(|_|E::Device)
    }
    fn poll_period(&mut self)->Result<Option<aluminos_audio::Completion>,aluminos_audio::Error> {
        if self.state==State::Failed {return Err(aluminos_audio::Error::Device);}
        if !self.tx_pending {return Ok(None);}
        let mut response=[0u8;8];
        if self.poll(2,&mut response).map_err(|_|aluminos_audio::Error::Device)?.is_none(){return Ok(None);}
        self.tx_pending=false;
        Ok(Some(aluminos_audio::Completion{frames:480,latency_frames:u32::from_le_bytes(response[4..8].try_into().unwrap())/4}))
    }
}
