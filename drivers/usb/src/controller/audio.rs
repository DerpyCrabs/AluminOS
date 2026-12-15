//! Bounded audio DMA ownership. One 1 ms packet per buffer; receipts do not
//! release another generation's storage. Stop/Disable Slot are reuse fences.
use super::*;
use crate::{audio::Profile,isochronous::{self,Schedule,Pending}};
const BUFFERS:usize=32;
pub(super) fn arena(slot:u8)->usize {AUDIO_DMA+usize::from(slot)*0x9000}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct AudioDevice{pub id:DeviceId,pub profile:Profile}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct AudioToken{controller:u64,id:DeviceId,sequence:u64}
pub(super) struct Audio{volume_at_open:[Option<i16>;9],mute_at_open:Option<bool>,pub(super) profile:Profile,used:u32,running:bool,failed:bool,halted:bool,underruns:u64,first_empty_packets:Option<u64>,submitted:bool,empty:bool,restarts:u64,completed_packets:u64,first_restart_packets:u64,signal_packets:u64,peak:u16}
pub(super) struct Wait{token:AudioToken,pub slot:u8,pub endpoint:u8,address:u64,buffer:usize,bytes:u16,peak:u16,pub result:Option<Result<u16>>}
impl<B:Bus> Controller<B>{
    pub(super) fn describe_playback(audio: &Audio, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        let profile = audio.profile;
        writeln!(out, "  audio-output interface={} alternate={} channels={} rate={} endpoint={:#x} running={} completed={} underruns={} signal-packets={} peak={} mute-at-open={:?} volume-at-open-1/256dB={:?}",
            profile.stream, profile.alternate, profile.channels, profile.sample_rate, profile.endpoint.address,
            audio.running, audio.completed_packets, audio.underruns, audio.signal_packets, audio.peak, audio.mute_at_open, &audio.volume_at_open[..=usize::from(profile.channels)])
    }
    pub fn audio_devices(&self)->Vec<AudioDevice>{self.slots.iter().enumerate().filter_map(|(slot,s)|{let s=s.as_ref()?;let profile=s.audio.as_ref()?.profile;Some(AudioDevice{id:DeviceId{slot:slot as u8,generation:s.generation,interface:profile.control},profile})}).collect()}
    fn audio_slot(&self,id:DeviceId)->Result<&Audio>{
        if self.failed || self.stopped{return Err(Error::Controller);}
        let s=self.slots.get(usize::from(id.slot)).and_then(Option::as_ref).filter(|s|s.generation==id.generation).ok_or(Error::Disconnected)?;
        s.audio.as_ref().filter(|a|a.profile.control==id.interface).ok_or(Error::Unsupported)
    }
    pub(super) fn configure_audio(&mut self,slot:u8,speed:u8,profile:Profile)->Result<()>{
        if speed!=1{return Err(Error::Unsupported);}
        let region=arena(slot);for offset in (0..0x9000).step_by(0x1000){self.bus.write_bytes(region+offset,&[0;0x1000])?;}
        self.configure_iso(slot,profile.endpoint,region)?;
        self.slots[usize::from(slot)].as_mut().unwrap().audio=Some(Audio{volume_at_open:[None;9],mute_at_open:None,profile,used:0,running:false,failed:false,halted:false,underruns:0,first_empty_packets:None,submitted:false,empty:false,restarts:0,completed_packets:0,first_restart_packets:0,signal_packets:0,peak:0});Ok(())
    }
    pub(super) fn configure_iso(&mut self,slot:u8,ep:crate::configuration::Endpoint,region:usize)->Result<()> {
        let high_speed=self.slots[usize::from(slot)].as_ref().ok_or(Error::Disconnected)?.speed==3;
        if ep.transfer!=crate::configuration::Transfer::Isochronous || ep.interval!=1
            || ep.packet==0 || ep.packet>if high_speed {1024}else{1023} || (!high_speed && ep.transactions!=1) || ep.companion.is_some() {
            return Err(Error::Unsupported);
        }
        self.owner()?.preflight(1)?;
        let endpoint=ep.context_index();let input=self.input_context(slot,1|(1<<endpoint))?;
        let base=slot_base(slot);let mut ctx=[0;64];self.bus.read_bytes(base,&mut ctx[..self.context])?;self.bus.write_bytes(input+self.context,&ctx[..self.context])?;
        let old=self.bus.read_word(input+self.context)?;self.bus.write_word(input+self.context,(old&0x07ff_ffff)|((old>>27).max(u32::from(endpoint))<<27))?;
        let kind=if ep.incoming() {5} else {1};
        let at=input+(usize::from(endpoint)+1)*self.context;
        self.bus.write_word(at,if high_speed {0} else {3<<16})?;
        self.bus.write_word(at+4,(u32::from(ep.packet)<<16)|(u32::from(ep.transactions-1)<<8)|(kind<<3))?; // Isochronous endpoints have CErr=0.
        self.write64(at+8,(self.bus.base()+region as u64)|1)?;
        let payload=u32::from(ep.packet)*u32::from(ep.transactions);
        self.bus.write_word(at+16,payload|(payload<<16))?;
        self.bus.publish();self.command(Trb::new(12,self.bus.base()+input as u64,0,u32::from(slot)<<24))?;
        self.bind(slot,endpoint,0,region)
    }
    pub fn start_audio(&mut self,id:DeviceId)->Result<()>{
        let a=self.audio_slot(id)?;if a.running || a.failed || self.audio_wait.iter().any(|p|p.slot==id.slot){return Err(Error::Busy);}
        let profile=a.profile;self.control(id.slot,profile.select(true),&mut[])?;
        let activate = (|| {
            if let Some(request) = profile.frequency_request() {
                if self.control(id.slot, request, &mut profile.sample_rate.to_le_bytes()[..3])? != 3 {
                    return Err(Error::Completion);
                }
            }
            let mut mute_at_open = None;
            if let Ok(mut mute) = profile.mute() {
                if self.control(id.slot, mute, &mut [0])? != 1 { return Err(Error::Completion); }
                mute[0] = 0xa1;
                mute[1] = 0x81;
                let mut value = [0];
                match self.control(id.slot, mute, &mut value) {
                    Ok(1) => mute_at_open = Some(value[0] != 0),
                    Err(Error::Stall) => (),
                    Ok(_) => return Err(Error::Completion),
                    Err(error) => return Err(error),
                }
            }
            let mut volumes = [None; 9];
            for channel in 0..=profile.channels {
                let Ok(mut request) = profile.volume(channel) else { continue; };
                request[0] = 0xa1;
                request[1] = 0x81;
                let mut raw = [0; 2];
                match self.control(id.slot, request, &mut raw) {
                    Ok(2) => volumes[usize::from(channel)] = Some(i16::from_le_bytes(raw)),
                    Err(Error::Stall) => (),
                    Ok(_) => return Err(Error::Completion),
                    Err(error) => return Err(error),
                }
            }
            Ok((mute_at_open, volumes))
        })();
        let (mute_at_open, volumes) = match activate {
            Ok(value) => value,
            Err(error) => {
                self.control(id.slot, profile.select(false), &mut [])?;
                return Err(error);
            }
        };
        let a=self.slots[usize::from(id.slot)].as_mut().unwrap().audio.as_mut().unwrap();
        a.mute_at_open = mute_at_open;
        a.volume_at_open = volumes;
        a.first_empty_packets=None;a.running=true;a.submitted=false;a.empty=false;a.restarts=0;a.completed_packets=0;a.first_restart_packets=0;a.signal_packets=0;a.peak=0;Ok(())
    }
    pub fn submit_audio(&mut self,id:DeviceId,pcm:&[u8])->Result<AudioToken>{
        self.submit_audio_batch(id,&[pcm])?.next().ok_or(Error::Busy)
    }

    pub(crate) fn submit_audio_batch(&mut self, id: DeviceId, packets: &[&[u8]],
    ) -> Result<impl Iterator<Item=AudioToken> + use<B>> {
        let a = self.audio_slot(id)?;
        if !a.running || a.failed { return Err(Error::Controller); }
        let bytes = a.profile.packet_bytes();
        let packet = a.profile.endpoint.packet;
        let endpoint = a.profile.endpoint.context_index();
        let available = BUFFERS - a.used.count_ones() as usize;
        let count = packets.len().min(available);
        if count == 0 { return Err(Error::Busy); }
        if packets[..count].iter().any(|p| p.len() != usize::from(bytes)) {
            return Err(Error::Bounds);
        }
        let restarts = if a.empty && a.submitted {
            a.restarts.checked_add(1).ok_or(Error::Bounds)?
        } else { a.restarts };
        self.audio_wait.try_reserve(count).map_err(|_|Error::Bounds)?;
        let controller = self.identity;
        let first = self.bulk_sequence.checked_add(1).ok_or(Error::Bounds)?;
        let last = self.bulk_sequence.checked_add(count as u64).ok_or(Error::Bounds)?;
        let token = move |sequence| AudioToken { controller, id, sequence };
        let region = arena(id.slot);
        self.publish_batch(region,id.slot,u32::from(endpoint),count,1,|c,i,address| {
            let pcm = packets[i];
            let a = c.slots[usize::from(id.slot)].as_mut().unwrap().audio.as_mut().unwrap();
            let buffer = (!a.used).trailing_zeros() as usize;
            a.used |= 1 << buffer;
            if restarts > a.restarts && a.first_restart_packets == 0 {
                a.first_restart_packets = a.completed_packets;
            }
            a.restarts = restarts;
            a.submitted = true;
            a.empty = false;
            let peak = pcm.chunks_exact(2).map(|s| i16::from_le_bytes([s[0],s[1]]).unsigned_abs()).max().unwrap_or(0);
            c.audio_wait.push(Wait { token:token(first+i as u64), slot:id.slot, endpoint, address,
                buffer, peak, bytes, result:None });
            let payload = region + 0x1000 + buffer * 1024;
            c.bus.write_bytes(payload,pcm)?;
            isochronous::full_speed_out(c.bus.base()+payload as u64,pcm.len(),packet,Schedule::Asap)
        }).inspect_err(|_|self.freeze())?;
        self.bulk_sequence = last;
        Ok((first..=last).map(token))
    }
    pub fn audio_first_restart_packets(&self,id:DeviceId)->Result<u64>{Ok(self.audio_slot(id)?.first_restart_packets)}
    pub fn audio_restarts(&self,id:DeviceId)->Result<u64>{Ok(self.audio_slot(id)?.restarts)}
    pub fn audio_first_empty_packets(&self,id:DeviceId)->Result<Option<u64>>{Ok(self.audio_slot(id)?.first_empty_packets)}
    pub fn audio_underruns(&self,id:DeviceId)->Result<u64>{Ok(self.audio_slot(id)?.underruns)}
    pub(super) fn audio_event(&mut self,event:Trb,retiring:bool)->Result<()>{
        // A stopped event can identify the empty dequeue position after the
        // final packet. It is not a receipt and does not release DMA ownership.
        if matches!(event.completion(), 26..=28) {
            let audio = self.slots[usize::from(event.slot())].as_ref().and_then(|slot| slot.audio.as_ref());
            let base = self.bus.base() + arena(event.slot()) as u64;
            if audio.is_some_and(|a| retiring && a.profile.endpoint.context_index() == event.endpoint())
                && event.control & 4 == 0 && event.parameter % 16 == 0
                && (base..base + (ENTRIES * 16) as u64).contains(&event.parameter) {
                return Ok(());
            }
            return Err(Error::Completion);
        }
        // xHCI 4.10.3.1: an Isoch OUT ring-empty event names the dequeue
        // position, not a completed TD. It must never retire a packet buffer.
        if event.completion()==14{
            let base=self.bus.base()+arena(event.slot()) as u64;
            let already_resumed=self.audio_wait.iter().any(|p|p.slot==event.slot() && p.endpoint==event.endpoint() && p.address==event.parameter && p.result.is_none());
            let a=self.slots[usize::from(event.slot())].as_mut().and_then(|s|s.audio.as_mut()).ok_or(Error::Completion)?;
            if event.endpoint()!=a.profile.endpoint.context_index() || !a.running || event.control&4!=0 || event.status&0xffffff!=0 || event.parameter<base || event.parameter>=base+(ENTRIES*16) as u64 || event.parameter%16!=0{return Err(Error::Completion);}
            a.first_empty_packets.get_or_insert(a.completed_packets);
            a.underruns=a.underruns.checked_add(1).ok_or(Error::Completion)?;
            // Events retain FIFO order, but host publication may have already
            // filled the formerly empty dequeue position before we drain them.
            a.empty=a.completed_packets>0 && !already_resumed;
            if a.completed_packets>0 && already_resumed{if a.first_restart_packets==0{a.first_restart_packets=a.completed_packets;}a.restarts=a.restarts.checked_add(1).ok_or(Error::Completion)?;}
            return Ok(());
        }
        let index=self.audio_wait.iter().position(|p|p.slot==event.slot() && p.endpoint==event.endpoint() && p.address==event.parameter).ok_or(Error::Completion)?;
        let p=&self.audio_wait[index];
        if event.status&0xffffff>u32::from(p.bytes){return Err(Error::Completion);}
        if retiring {return Ok(());}
        if p.result.is_some(){return Err(Error::Completion);}
        self.audio_slot(p.token.id)?;
        let result=Pending::new(p.address,p.bytes,p.slot,p.endpoint)?.receipt(event);
        if matches!(result,Ok(_) | Err(Error::Timeout)) {
            self.owner()?.complete(event.slot(),event.endpoint(),event.parameter)?;
        }
        let p=&mut self.audio_wait[index];
        if result.is_err(){if let Some(a)=self.slots[usize::from(p.slot)].as_mut().and_then(|s|s.audio.as_mut()){a.failed=true;a.halted|=result==Err(Error::Stall);}}
        p.result=Some(result);
        if result.is_ok(){let a=self.slots[usize::from(p.slot)].as_mut().and_then(|s|s.audio.as_mut()).ok_or(Error::Completion)?;a.completed_packets=a.completed_packets.checked_add(1).ok_or(Error::Completion)?;
            if p.peak != 0 {
                a.signal_packets += 1;
                a.peak = a.peak.max(p.peak);
            }}
        Ok(())
    }
    pub fn poll_audio(&mut self,token:AudioToken)->Result<Option<u16>>{
        if token.controller!=self.identity || !self.audio_wait.iter().any(|p|p.token==token){return Err(Error::Bounds);}
        if !self.stopped {
            if self.failed { return Ok(None); }
            self.drain(ENTRIES)?;
        }
        let index=self.audio_wait.iter().position(|p|p.token==token).unwrap();
        let retired=matches!(self.audio_wait[index].result,Some(Err(Error::Disconnected|Error::Cancelled)));
        // Preserve client receipt ordering independently of ring retirement.
        if !retired && self.audio_wait[..index].iter().any(|p|p.token.id==token.id){return Err(Error::Busy);}
        let Some(result)=self.audio_wait[index].result else{return Ok(None);};
        let p=self.audio_wait.remove(index);
        if !retired && matches!(result,Ok(_) | Err(Error::Timeout)) {
            let a=self.slots[usize::from(p.slot)].as_mut().filter(|s|s.generation==token.id.generation).and_then(|s|s.audio.as_mut()).ok_or(Error::Disconnected)?;
            a.used&=!(1<<p.buffer);
        }
        result.map(Some)
    }
    pub fn stop_audio(&mut self,id:DeviceId)->Result<()>{
        if self.stopped{return Ok(());}// Whole-controller halt is already a DMA fence.
        let a=self.audio_slot(id)?;let profile=a.profile;let halted=a.halted;
        if !a.running{return Ok(());}
        for p in self.audio_wait.iter_mut().filter(|p|p.token.id==id){p.result=None;}
        let result=(||{
            // Keep the segment and its cycle history. The owner advances the
            // dequeue to the planned tail, including on a wrapped restart.
            self.fence_endpoint(id.slot,profile.endpoint.context_index(),Some(if halted {2}else{1}),false)?;
            self.control(id.slot,profile.select(false),&mut[])?;
            let a=self.slots[usize::from(id.slot)].as_mut().unwrap().audio.as_mut().unwrap();a.used=0;a.running=false;a.failed=false;a.halted=false;
            for p in self.audio_wait.iter_mut().filter(|p|p.token.id==id){p.result=Some(Err(Error::Cancelled));}Ok(())
        })();if result.is_err(){self.freeze();}result
    }
}
