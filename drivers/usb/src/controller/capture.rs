//! Isochronous input for PCM and video. Each in-flight TD has its own DMA buffer. The
//! consumer copies a completed packet before recycling that buffer.
use super::*;
use crate::{audio::CaptureProfile, isochronous::{full_speed_in, Pending, Schedule}};

const DEPTH: usize = 16;
struct Packet { address:u64, buffer:usize }
struct VideoCapture {
    frames: crate::video::FrameAssembler,
    mode: crate::video::Mode,
}

pub(super) struct Stream {
    interface:u8,
    ep:crate::configuration::Endpoint,
    pcm_frame_bytes:Option<u16>,
    video:Option<VideoCapture>,
    region:usize,
    ring:Producer,
    submitted:VecDeque<Packet>,
    gap_pending:bool,
    stopping:bool,
    ready:VecDeque<(usize,Result<u16>,bool)>,
}

impl Stream {
    pub(super) fn has_ready_packets(&self) -> bool { !self.ready.is_empty() }
    pub(super) fn endpoint(&self)->u8 {self.ep.context_index()}
}

impl<B:Bus> Controller<B> {
    pub fn microphones(&self)->impl Iterator<Item=(DeviceId,CaptureProfile)> + '_ {
        self.slots.iter().enumerate().filter_map(|(slot,s)|Some((slot,s.as_ref()?)))
            .filter(|(_,s)|!s.failed && s.speed==1)
            .flat_map(|(slot,s)|s.capture.iter().map(move |p|(DeviceId {
                slot:slot as u8,generation:s.generation,interface:p.stream
            },*p)))
    }

    pub fn start_capture(&mut self,id:DeviceId,profile:CaptureProfile)->Result<()> {
        if self.failed || self.stopped {return Err(Error::Controller);}
        if !self.microphones().any(|entry|entry==(id,profile)){return Err(Error::Disconnected);}
        self.open_input(id,profile.endpoint,Some(2*u16::from(profile.channels)),|owner|
            profile.activate(|setup,data|owner.control(id.slot,setup,data)))
    }

    pub fn start_video(&mut self,id:DeviceId,mode:crate::video::Mode)->Result<()> {
        if self.failed || self.stopped {return Err(Error::Controller);}
        let slot = self.slots.get(usize::from(id.slot)).and_then(Option::as_ref)
            .filter(|s| s.generation == id.generation && !s.failed).ok_or(Error::Disconnected)?;
        if slot.recording.is_some() { return Err(Error::Busy); }
        let (alternate,ep,limit,_)=self.negotiate_video(id,mode)?;
        let assembler=crate::video::FrameAssembler::new(limit)?;
        self.open_input(id,ep,None,|owner|owner.control(id.slot,[1,11,alternate,0,id.interface,0,0,0],&mut []).map(|_|()))?;
        self.slots[usize::from(id.slot)].as_mut().unwrap().recording.as_mut().unwrap().video =
            Some(VideoCapture { frames: assembler, mode });
        Ok(())
    }

    fn open_input(&mut self,id:DeviceId,ep:crate::configuration::Endpoint,pcm_frame_bytes:Option<u16>,
        activate:impl FnOnce(&mut Self)->Result<()>)->Result<()> {
        let slot=usize::from(id.slot);
        if self.slots[slot].as_ref().unwrap().recording.is_some(){return Err(Error::Busy);}
        // The shared arena reservation lives until Disable Slot, including on a
        // partially published endpoint. Reuse it on subsequent recording sessions.
        let region=match self.slots[slot].as_ref().unwrap().capture_region {
            Some(region)=>region,
            None=>{
                let region=storage::arena(self.bulk_regions.reserve(id.slot)?);
                self.slots[slot].as_mut().unwrap().capture_region=Some(region);
                region
            }
        };
        self.bus.write_bytes(region,&[0;4096])?;
        let ring=Producer::new(self.bus.base()+region as u64,ENTRIES)?;
        self.configure_iso(id.slot,ep,&ring)?;
        let depth=if pcm_frame_bytes.is_some(){DEPTH}else{64};
        self.slots[slot].as_mut().unwrap().recording=Some(Stream {
            ep,interface:id.interface,pcm_frame_bytes,video:None,region,ring,submitted:VecDeque::with_capacity(depth),gap_pending:false,stopping:false,ready:VecDeque::with_capacity(depth)
        });
        let result=(|| {
            activate(self)?;
            for buffer in 0..depth {self.queue_capture(id.slot,buffer)?;}
            self.bus.write_reg(self.doorbell+slot*4,u32::from(ep.context_index()))
        })();
        if result.is_err(){self.stop_capture(id)?;}
        result
    }

    fn queue_capture(&mut self,slot:u8,buffer:usize)->Result<()> {
        let stream=self.slots[usize::from(slot)].as_mut().unwrap().recording.as_mut().unwrap();
        let region=stream.region;
        let data=self.bus.base()+(region+4096+buffer*4096) as u64;
        let td=if stream.pcm_frame_bytes.is_some(){full_speed_in(data,stream.ep.packet,Schedule::Asap)?}
            else {crate::isochronous::high_speed_in(data,stream.ep.packet,stream.ep.transactions,Schedule::Asap)?};
        let submission=stream.ring.submit(td)?;
        stream.submitted.push_back(Packet{address:self.bus.base()+(region+submission.offset) as u64,buffer});
        self.publish_submission(region,submission).map(|_|())
    }

    pub(super) fn capture_event(&mut self,event:Trb)->Result<()> {
        let stream=self.slots[usize::from(event.slot())].as_mut().unwrap().recording.as_mut().unwrap();
        // A stopped event can point at the next dequeued TRB, including an
        // empty ring. Stop Endpoint command completion is the DMA fence.
        if stream.stopping && matches!(event.completion(),26..=28) { return Ok(()); }
        if event.completion()==15 {
            // Ring overrun identifies the empty IN dequeue position. It has
            // no payload and cannot return a buffer to the consumer.
            let base=self.bus.base()+stream.region as u64;
            if event.control&4!=0 || event.status&0xff_ffff!=0 || event.parameter%16!=0
                || !(base..base+(ENTRIES*16) as u64).contains(&event.parameter) {
                return Err(Error::Completion);
            }
            stream.gap_pending = true;
            return Ok(());
        }
        let packet=stream.submitted.front().ok_or(Error::Completion)?;
        let pending=Pending::input(packet.address,stream.ep.packet*u16::from(stream.ep.transactions),event.slot(),stream.endpoint())?;
        if packet.address!=event.parameter || event.control&4!=0 {return Err(Error::Completion);}
        let result=pending.receipt(event).and_then(|n|{
            if stream.pcm_frame_bytes.is_none_or(|bytes|n%bytes==0) {Ok(n)} else {Err(Error::Completion)}
        });
        // Delivery of a failed receipt is deferred to the reader; preserve
        // the controller status while the original transfer event is available.
        if matches!(result, Err(Error::Completion | Error::Stall)) {
            self.bus.failed_event(event);
        }
        let packet=stream.submitted.pop_front().unwrap();
        stream.ring.complete(1)?;
        stream.ready.push_back((packet.buffer,result,core::mem::take(&mut stream.gap_pending)));
        Ok(())
    }

    pub fn read_capture(&mut self,id:DeviceId,out:&mut [u8])->Result<Option<usize>> {
        if self.failed || self.stopped {return Err(Error::Controller);}
        self.drain(ENTRIES)?;
        self.with_capture_refill(id, |owner, endpoint| owner.read_ready_capture(id, out, endpoint))
    }

    fn with_capture_refill<T>(&mut self, id: DeviceId,
        read: impl FnOnce(&mut Self, &mut Option<u8>) -> Result<T>) -> Result<T> {
        let mut endpoint = None;
        let result = read(self, &mut endpoint);
        // A subsequent bad packet must not strand buffers already returned to the ring.
        if let Some(endpoint) = endpoint {
            self.bus.write_reg(self.doorbell + usize::from(id.slot)*4, u32::from(endpoint))?;
        }
        result
    }

    fn read_ready_capture(&mut self,id:DeviceId,out:&mut [u8], refill:&mut Option<u8>)->Result<Option<usize>> {
        let stream=self.slots.get_mut(usize::from(id.slot)).and_then(Option::as_mut)
            .filter(|s|s.generation==id.generation).and_then(|s|s.recording.as_mut())
            .filter(|s|s.interface==id.interface).ok_or(Error::Disconnected)?;
        let Some(&(buffer,result,gap_before))=stream.ready.front() else {return Ok(None);};
        match result {
            Ok(bytes) => {
                let size = usize::from(bytes);
                let dst = out.get_mut(..size).ok_or(Error::Bounds)?;
                self.bus.read_bytes(stream.region+4096+buffer*4096,dst)?;
            }
            // The service interval elapsed. Requeue the buffer for a future
            // interval and report the lost packet to the frame assembler.
            Err(Error::Timeout | Error::IsochronousTransaction) => {}
            Err(e) => return Err(e),
        }
        if gap_before {
            if let Some(video) = &mut stream.video { video.frames.discontinuity(); }
        }
        let endpoint=stream.endpoint();
        stream.ready.pop_front();
        self.queue_capture(id.slot,buffer)?;
        *refill = Some(endpoint);
        result.map(|size| Some(usize::from(size)))
    }

    /// Drain a bounded batch so that other USB interfaces can make progress.
    pub fn read_video_frame(&mut self, id: DeviceId) -> Result<Option<Vec<u8>>> {
        let mut frame = Vec::new();
        Ok(self.exchange_video_frame(id, &mut frame)?.then_some(frame))
    }

    /// Transfer the completed frame to a consumer, recycling its previous allocation.
    /// An empty poll or a transport error leaves the consumer's frame intact.
    pub fn exchange_video_frame(&mut self, id: DeviceId, buffer: &mut Vec<u8>) -> Result<bool> {
        self.consume_video_frame(id, |frame| {
            buffer.clear();
            core::mem::swap(frame, buffer);
        }).map(|result| result.is_some())
    }

    pub fn with_video_frame<T>(&mut self, id: DeviceId, consume: impl FnOnce(&[u8]) -> T) -> Result<Option<T>> {
        self.consume_video_frame(id, |frame| consume(frame))
    }

    fn consume_video_frame<T>(&mut self, id: DeviceId, consume: impl FnOnce(&mut Vec<u8>) -> T) -> Result<Option<T>> {
        let stream = self.slots.get(usize::from(id.slot)).and_then(Option::as_ref)
            .filter(|s| s.generation == id.generation).and_then(|s| s.recording.as_ref())
            .filter(|s| s.interface == id.interface).ok_or(Error::Disconnected)?;
        if stream.video.is_none() { return Err(Error::Unsupported); }
        if self.failed || self.stopped { return Err(Error::Controller); }
        self.drain(ENTRIES)?;
        if !self.with_capture_refill(id, |owner, endpoint| owner.assemble_video_frame(id, endpoint))? {
            return Ok(None);
        }
        let capture = self.slots[usize::from(id.slot)].as_mut().and_then(|s| s.recording.as_mut())
            .and_then(|s| s.video.as_mut()).ok_or(Error::Disconnected)?;
        Ok(Some(consume(capture.frames.completed_bytes())))
    }

    fn assemble_video_frame(&mut self, id: DeviceId, endpoint: &mut Option<u8>) -> Result<bool> {
        let mut packet = [0; 3072];
        for _ in 0..64 {
            let read = self.read_ready_capture(id, &mut packet, endpoint);
            let capture = self.slots[usize::from(id.slot)].as_mut().and_then(|s| s.recording.as_mut())
                .and_then(|s| s.video.as_mut()).ok_or(Error::Disconnected)?;
            match read {
                Ok(Some(size)) => match capture.frames.assembled_packet(&packet[..size]) {
                    Ok(Some(frame)) if capture.mode.complete_frame(frame) => return Ok(true),
                    Ok(_) | Err(Error::Bounds | Error::Descriptor) => {}
                    Err(e) => return Err(e),
                },
                Ok(None) => break,
                Err(Error::Timeout | Error::IsochronousTransaction) => capture.frames.discontinuity(),
                Err(e) => return Err(e),
            }
        }
        Ok(false)
    }

    pub fn stop_capture(&mut self,id:DeviceId)->Result<()> {
        let stream=self.slots.get(usize::from(id.slot)).and_then(Option::as_ref)
            .filter(|s|s.generation==id.generation).and_then(|s|s.recording.as_ref())
            .filter(|s|s.interface==id.interface).ok_or(Error::Disconnected)?;
        let endpoint=stream.endpoint();
        self.slots[usize::from(id.slot)].as_mut().unwrap().recording.as_mut().unwrap().stopping=true;
        let flags=u32::from(id.slot)<<24 | u32::from(endpoint)<<16;
        self.command(Trb::new(15,0,0,flags))?;
        self.control(id.slot,[1,11,0,0,id.interface,0,0,0],&mut[])?;
        let input=self.input_context(id.slot,0)?;
        self.bus.write_word(input,1<<endpoint)?;
        self.bus.publish();
        self.command(Trb::new(12,self.bus.base()+input as u64,0,u32::from(id.slot)<<24))?;
        self.slots[usize::from(id.slot)].as_mut().unwrap().recording=None;
        Ok(())
    }
}
