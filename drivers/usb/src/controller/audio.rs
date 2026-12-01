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
pub(super) struct Audio{volume_at_open:[Option<i16>;9],mute_at_open:Option<bool>,pub(super) profile:Profile,ring:Producer,used:u32,running:bool,stopping:bool,failed:bool,halted:bool,underruns:u64,first_empty_packets:Option<u64>,submitted:bool,empty:bool,restarts:u64,completed_packets:u64,first_restart_packets:u64,signal_packets:u64,peak:u16}
pub(super) struct Wait{token:AudioToken,pub slot:u8,pub endpoint:u8,address:u64,buffer:usize,bytes:u16,peak:u16,pub retiring:bool,pub result:Option<Result<u16>>}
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
        let ring=Producer::new(self.bus.base()+region as u64,ENTRIES)?;
        self.configure_iso(slot,profile.endpoint,&ring)?;
        self.slots[usize::from(slot)].as_mut().unwrap().audio=Some(Audio{volume_at_open:[None;9],mute_at_open:None,profile,ring,used:0,running:false,stopping:false,failed:false,halted:false,underruns:0,first_empty_packets:None,submitted:false,empty:false,restarts:0,completed_packets:0,first_restart_packets:0,signal_packets:0,peak:0});Ok(())
    }
    pub(super) fn configure_iso(&mut self,slot:u8,ep:crate::configuration::Endpoint,ring:&Producer)->Result<()> {
        let high_speed=self.slots[usize::from(slot)].as_ref().ok_or(Error::Disconnected)?.speed==3;
        if ep.transfer!=crate::configuration::Transfer::Isochronous || ep.interval!=1
            || ep.packet==0 || ep.packet>if high_speed {1024}else{1023} || (!high_speed && ep.transactions!=1) || ep.companion.is_some() {
            return Err(Error::Unsupported);
        }
        let endpoint=ep.context_index();let input=self.input_context(slot,1|(1<<endpoint))?;
        let base=slot_base(slot);let mut ctx=[0;64];self.bus.read_bytes(base,&mut ctx[..self.context])?;self.bus.write_bytes(input+self.context,&ctx[..self.context])?;
        let old=self.bus.read_word(input+self.context)?;self.bus.write_word(input+self.context,(old&0x07ff_ffff)|((old>>27).max(u32::from(endpoint))<<27))?;
        let kind=if ep.incoming() {5} else {1};
        let at=input+(usize::from(endpoint)+1)*self.context;
        self.bus.write_word(at,if high_speed {0} else {3<<16})?;
        self.bus.write_word(at+4,(u32::from(ep.packet)<<16)|(u32::from(ep.transactions-1)<<8)|(kind<<3))?; // Isochronous endpoints have CErr=0.
        self.write64(at+8,ring.dequeue())?;
        let payload=u32::from(ep.packet)*u32::from(ep.transactions);
        self.bus.write_word(at+16,payload|(payload<<16))?;
        self.bus.publish();self.command(Trb::new(12,self.bus.base()+input as u64,0,u32::from(slot)<<24))?;
        Ok(())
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
        let token=self.queue_audio(id,pcm)?;self.kick_audio(id)?;Ok(token)
    }
    pub(crate) fn queue_audio(&mut self,id:DeviceId,pcm:&[u8])->Result<AudioToken>{
        let a=self.audio_slot(id)?;
        if !a.running || a.failed{return Err(Error::Controller);}
        if pcm.len()!=usize::from(a.profile.packet_bytes()){return Err(Error::Bounds);}
        let buffer=(!a.used).trailing_zeros() as usize;if buffer>=BUFFERS{return Err(Error::Busy);}
        let endpoint=a.profile.endpoint.context_index();let packet=a.profile.endpoint.packet;
        self.audio_wait.try_reserve(1).map_err(|_|Error::Bounds)?;
        let sequence=self.bulk_sequence.checked_add(1).ok_or(Error::Bounds)?;self.bulk_sequence=sequence;
        let token=AudioToken{controller:self.identity,id,sequence};let region=arena(id.slot);let payload=region+0x1000+buffer*1024;
        self.bus.write_bytes(payload,pcm)?;
        let trb=isochronous::full_speed_out(self.bus.base()+payload as u64,pcm.len(),packet,Schedule::Asap)?;
        let a=self.slots[usize::from(id.slot)].as_mut().unwrap().audio.as_mut().unwrap();
        let restarts=if a.empty && a.submitted{a.restarts.checked_add(1).ok_or(Error::Bounds)?}else{a.restarts};
        let submission=a.ring.submit(trb)?;a.used|=1<<buffer;if restarts>a.restarts && a.first_restart_packets==0{a.first_restart_packets=a.completed_packets;}a.restarts=restarts;a.submitted=true;a.empty=false;
        // Retain ownership before publication; even a failed MMIO write cannot
        // make this buffer reusable without a stop/shutdown fence.
        let address=self.bus.base()+(region+submission.offset) as u64;
        let peak = pcm.chunks_exact(2).map(|s| i16::from_le_bytes([s[0],s[1]]).unsigned_abs()).max().unwrap_or(0);
        self.audio_wait.push(Wait{token,slot:id.slot,endpoint,address,buffer,peak,bytes:a.profile.packet_bytes(),retiring:false,result:None});
        let result=self.publish_submission(region,submission);
        if result.is_err(){self.failed=true;}result?;Ok(token)
    }
    pub(crate) fn kick_audio(&mut self,id:DeviceId)->Result<()>{
        let endpoint=self.audio_slot(id)?.profile.endpoint.context_index();
        let result=self.bus.write_reg(self.doorbell+usize::from(id.slot)*4,u32::from(endpoint));
        if result.is_err(){self.failed=true;}result
    }
    pub fn audio_first_restart_packets(&self,id:DeviceId)->Result<u64>{Ok(self.audio_slot(id)?.first_restart_packets)}
    pub fn audio_restarts(&self,id:DeviceId)->Result<u64>{Ok(self.audio_slot(id)?.restarts)}
    pub fn audio_first_empty_packets(&self,id:DeviceId)->Result<Option<u64>>{Ok(self.audio_slot(id)?.first_empty_packets)}
    pub fn audio_underruns(&self,id:DeviceId)->Result<u64>{Ok(self.audio_slot(id)?.underruns)}
    pub(super) fn audio_event(&mut self,event:Trb)->Result<()>{
        // A stopped event can identify the empty dequeue position after the
        // final packet. It is not a receipt and does not release DMA ownership.
        if matches!(event.completion(), 26..=28) {
            let audio = self.slots[usize::from(event.slot())].as_ref().and_then(|slot| slot.audio.as_ref());
            let base = self.bus.base() + arena(event.slot()) as u64;
            if audio.is_some_and(|a| a.stopping && a.profile.endpoint.context_index() == event.endpoint())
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
            let already_resumed=self.audio_wait.iter().any(|p|p.slot==event.slot() && p.endpoint==event.endpoint() && p.address==event.parameter && !p.retiring && p.result.is_none());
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
        let p=self.audio_wait.iter_mut().find(|p|p.slot==event.slot() && p.endpoint==event.endpoint() && p.address==event.parameter).ok_or(Error::Completion)?;
        if event.control&4!=0 || event.status&0xffffff>u32::from(p.bytes){return Err(Error::Completion);}
        if p.retiring{return Ok(());}if p.result.is_some(){return Err(Error::Completion);}
        let result=Pending::new(p.address,p.bytes,p.slot,p.endpoint)?.receipt(event);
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
        if !self.stopped{if let Err(error)=self.drain(ENTRIES){self.failed=true;return Err(error);}}
        let index=self.audio_wait.iter().position(|p|p.token==token).unwrap();
        // Producer reuse is FIFO even when consumers poll tokens out of order.
        // A completed later packet cannot make an older ring entry reusable.
        if !self.audio_wait[index].retiring && self.audio_wait[..index].iter().any(|p|p.token.id==token.id){return Err(Error::Busy);}
        let Some(result)=self.audio_wait[index].result else{return Ok(None);};
        let p=self.audio_wait.remove(index);
        if !p.retiring{let a=self.slots[usize::from(p.slot)].as_mut().filter(|s|s.generation==token.id.generation).and_then(|s|s.audio.as_mut()).ok_or(Error::Disconnected)?;a.ring.complete(1)?;a.used&=!(1<<p.buffer);}
        result.map(Some)
    }
    pub fn stop_audio(&mut self,id:DeviceId)->Result<()>{
        if self.stopped{return Ok(());}// Whole-controller halt is already a DMA fence.
        let a=self.audio_slot(id)?;let profile=a.profile;let halted=a.halted;
        if !a.running{return Ok(());}
        self.slots[usize::from(id.slot)].as_mut().unwrap().audio.as_mut().unwrap().stopping=true;
        for p in self.audio_wait.iter_mut().filter(|p|p.token.id==id){p.retiring=true;p.result=None;}
        let result=(||{
            let flags=u32::from(id.slot)<<24|u32::from(profile.endpoint.context_index())<<16;
            self.command(Trb::new(if halted{14}else{15},0,0,flags))?;
            let region=arena(id.slot);self.bus.write_bytes(region,&[0;0x1000])?;
            let ring=Producer::new(self.bus.base()+region as u64,ENTRIES)?;self.bus.publish();
            self.command(Trb::new(16,ring.dequeue(),0,flags))?;
            self.control(id.slot,profile.select(false),&mut[])?;
            let a=self.slots[usize::from(id.slot)].as_mut().unwrap().audio.as_mut().unwrap();a.ring=ring;a.used=0;a.running=false;a.stopping=false;a.failed=false;a.halted=false;
            for p in self.audio_wait.iter_mut().filter(|p|p.token.id==id){p.result=Some(Err(Error::Cancelled));}Ok(())
        })();if result.is_err(){self.failed=true;}result
    }
}
