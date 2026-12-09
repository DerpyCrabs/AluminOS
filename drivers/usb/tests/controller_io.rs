//! A deterministic device model consumes actual published command/control TRBs.
//! No direct access to Controller internals: enumeration and LEDs use the same
//! public entry points as the native adapter.
extern crate alloc;
#[path="support/audio_config.rs"] mod audio_config;

extern crate self as aluminos_acpi;
#[path="support/native_consumer.rs"]
mod native_consumer;
pub use native_consumer::{arch,host,application_runtime,usb_storage};
#[path="../../../kernel/src/usb_storage_probe.rs"]
mod native_storage_probe;
use std::cell::Cell;
use aluminos_usb::{Error,Result,controller::{Bus,Controller,MEMORY_BYTES},ring::Trb};
use aluminos_input::{Led,InputSink,Event};
#[path="support/ethernet_config.rs"]
mod ethernet_config;
const BASE:u64=0x100000;
const DEVICE:[u8;18]=[18,1,0,2,0,0,0,8,0x36,0x1b,1,0,0,1,0,0,0,1];
const CONFIG:[u8;34]=[9,2,34,0,1,1,0,0x80,50,9,4,0,0,1,3,1,1,0,9,0x21,0x11,1,0,1,0x22,63,0,7,5,0x81,3,8,0,10];
#[derive(Clone,Copy)]enum Fault {None,StallIdle,StallLed,StallSetup,StallData,StatusError,Foreign,NoCompletion,Doorbell,ShortIn}
#[derive(Default)]
struct Camera {
    fail_refill: bool,
    exposure_priority: u8,
    status_reads: usize,
    rejected: Vec<Trb>,
    probe: [u8;26],
    streaming: bool,
    stopped: bool,
}

struct Model {
    camera: Option<Camera>,
    regs:Vec<u32>,memory:Vec<u8>,commands:u64,control:u64,event:usize,cycle:bool,
    mixed:bool,composite:bool,composite_reverse:bool,hid_rings:[u64;32],fault:Fault,leds:Vec<u8>,requests:Vec<([u8;8],Vec<Trb>)>,now:Cell<u64>,doorbells:usize,tablet:bool,wacom:bool,storage:bool,network:Option<bool>,network_second:Option<Vec<u8>>,custom_config:Option<Vec<u8>>,audio:bool,audio_ring:u64,audio_cycle:bool,audio_batches:Vec<usize>,audio_packets:Vec<Vec<u8>>,uas:bool,uas_rings:[u64;32],uas_streams:[[u64;17];32],stream_resets:Vec<(u8,u16)>,super_speed:bool,bulk_rings:[u64;2],bulk_code:u8,bulk_residual:u32,bulk_tag:u32,block_bytes:u32,bulk_writes:Vec<Vec<u8>>,resets:Vec<(u8,u8)>,cdb:Vec<u8>,lun:usize,disk_data:Vec<u8>,unplug_bulk:bool,unplug_at:Option<(u8,usize)>,fail_bulk_at:Option<(u8,usize,u8)>,fail_command:Option<u8>,disabled:usize,last_bulk:u64,stop_at_next:bool,late_bulk:bool,
}
impl Model {
    fn new()->Self {
        let mut regs=vec![0;0x4000/4];
        for (o,v) in [(0,0x0100_0040),(4,0x0100_0008),(0x10,1),(0x14,0x2000),(0x18,0x1000),(0x44,1),(0x48,1),(0x440,(1<<10)|3)] {regs[o/4]=v;}
        Self {camera:None,regs,memory:vec![0;MEMORY_BYTES],commands:BASE+0x1000,control:BASE+0xf000,event:0,cycle:true,mixed:false,composite:false,composite_reverse:false,hid_rings:[0;32],fault:Fault::None,leds:Vec::new(),requests:Vec::new(),now:Cell::new(0),doorbells:0,tablet:false,wacom:false,storage:false,network:None,network_second:None,custom_config:None,audio:false,audio_ring:0,audio_cycle:true,audio_batches:vec![],audio_packets:vec![],uas:false,uas_rings:[0;32],uas_streams:[[0;17];32],stream_resets:Vec::new(),super_speed:false,bulk_rings:[0;2],bulk_code:1,bulk_residual:0,bulk_tag:0,block_bytes:512,bulk_writes:Vec::new(),resets:Vec::new(),cdb:Vec::new(),lun:0,disk_data:vec![0;3*128*512],unplug_bulk:false,unplug_at:None,fail_bulk_at:None,fail_command:None,disabled:0,last_bulk:0,stop_at_next:false,late_bulk:false}
    }
    fn trb(&self,address:u64)->Trb {
        let o=(address-BASE) as usize;
        Trb {parameter:u64::from_le_bytes(self.memory[o..o+8].try_into().unwrap()),status:u32::from_le_bytes(self.memory[o+8..o+12].try_into().unwrap()),control:u32::from_le_bytes(self.memory[o+12..o+16].try_into().unwrap())}
    }
    fn next(&self,mut address:u64)->(u64,Trb,u64) {
        let mut t=self.trb(address);
        if t.kind()==6 {address=t.parameter;t=self.trb(address);}
        (address,t,address+16)
    }
    fn emit(&mut self,mut t:Trb) {
        t.control|=u32::from(self.cycle);let o=self.event*16;
        self.memory[o..o+8].copy_from_slice(&t.parameter.to_le_bytes());
        self.memory[o+8..o+12].copy_from_slice(&t.status.to_le_bytes());
        self.memory[o+12..o+16].copy_from_slice(&t.control.to_le_bytes());
        self.event+=1;if self.event==256 {self.event=0;self.cycle=!self.cycle;}
        self.regs[0x1020/4]|=1;
    }
    fn command(&mut self) {
        let (address,t,next)=self.next(self.commands);self.commands=next;
        if self.fail_command==Some(t.kind()){self.emit(Trb::new(33,address,5<<24,1<<24));return;}
        match t.kind() {
            9=>{self.control=BASE+0xf000;},
            10=>{self.disabled+=1;if self.late_bulk{self.emit(Trb::new(32,self.last_bulk,26<<24,(1<<24)|(3<<16)));}},
            14|15=>{
                let ep=((t.control>>16)&31) as u8;self.resets.push((t.kind(),ep));
                self.memory[0xd000+usize::from(ep)*32]=3;
                if t.kind()==15 && ep==3 && let Some(camera)=&mut self.camera {
                    assert!(camera.streaming);
                    camera.stopped=true;
                    self.emit(Trb::new(32,0,27<<24,1<<24|3<<16));
                }
                if t.kind()==15 && self.late_bulk {self.emit(Trb::new(32,self.last_bulk + if self.stop_at_next {16} else {0},26<<24,(1<<24)|(u32::from(ep)<<16)));}
            },
            16=>{
                let ep=((t.control>>16)&31) as u8;self.resets.push((16,ep));
                match ep {2 if self.audio=>{self.audio_ring=t.parameter&!15;self.audio_cycle=t.parameter&1!=0;},1=>self.control=t.parameter&!15,_ if self.uas || self.network.is_some()=>{
                    let stream=(t.status>>16) as u16;self.stream_resets.push((ep,stream));
                    if stream==0{self.uas_rings[usize::from(ep)]=t.parameter&!15;}else{self.uas_streams[usize::from(ep)][usize::from(stream)]=t.parameter&!15;}
                },3=>self.bulk_rings[0]=t.parameter&!15,4=>self.bulk_rings[1]=t.parameter&!15,_=>panic!("endpoint")}
            },
            11|12|13=>{
                if t.kind()==12 && (self.composite || self.mixed) {
                    let input=(t.parameter-BASE) as usize;let flags=self.read_word(input+4).unwrap();
                    for ep in 2..32 {if flags&(1<<ep)!=0 {let at=input+(ep+1)*32+8;self.hid_rings[ep]=u64::from_le_bytes(self.memory[at..at+8].try_into().unwrap())&!15;}}
                }
                let source=(t.parameter-BASE) as usize+32;
                // One root keyboard is assigned slot one. Reflect the context
                // written by Address/Evaluate/Configure Endpoint commands.
                let flags=self.read_word(source-28).unwrap();
                for context in 0..32 {if flags&(1<<context)!=0 {self.memory.copy_within(source+context*32..source+(context+1)*32,0xd000+context*32);}}
                if t.kind()==12 && self.audio && self.read_word((t.parameter-BASE) as usize+4).unwrap()&(1<<2)!=0 {
                    let at=(t.parameter-BASE) as usize+3*32+8;self.audio_ring=u64::from_le_bytes(self.memory[at..at+8].try_into().unwrap())&!15;
                }
                if t.kind()==12 && (self.uas || self.network.is_some()) {
                    for ep in if self.network.is_some(){if self.storage{vec![3,4,11,12,13]}else{vec![11,12,13]}}else{vec![10,13,15,16]} {
                        if self.read_word((t.parameter-BASE) as usize+4).unwrap()&(1<<ep)==0 {continue;}
                        let at=(t.parameter-BASE) as usize+(ep+1)*32+8;
                        let address=u64::from_le_bytes(self.memory[at..at+8].try_into().unwrap())&!15;
                        let context=self.read_word(at-8).unwrap();
                        if context&(1<<15)!=0 {
                            assert_ne!((context>>10)&31,0);
                            let count=(2usize<<((context>>10)&31)).min(17);
                            assert_eq!(self.trb(address).parameter,0,"stream zero must be invalid");
                            for stream in 1..count {
                                let entry=self.trb(address+stream as u64*16);
                                assert_eq!(entry.parameter&15,3,"primary stream SCT/DCS");
                                self.uas_streams[ep][stream]=entry.parameter&!15;
                            }
                        }else{self.uas_rings[ep]=address;}
                    }
                }else if t.kind()==12 && self.storage {for (index,ep) in [3,4].iter().enumerate() {
                    if self.read_word((t.parameter-BASE) as usize+4).unwrap()&(1<<ep)==0 {continue;}
                    let at=(t.parameter-BASE) as usize+(ep+1)*32+8;
                    self.bulk_rings[index]=u64::from_le_bytes(self.memory[at..at+8].try_into().unwrap())&!15;
                }}
            },
            other=>panic!("unexpected command {other}"),
        }
        self.emit(Trb::new(33,address,1<<24,1<<24));
    }
    fn uas_bulk(&mut self,endpoint:u8,stream:u16) {
        let pointer=if stream==0{self.uas_rings[usize::from(endpoint)]}else{self.uas_streams[usize::from(endpoint)][usize::from(stream)]};
        let (address,trb,next)=self.next(pointer);
        if stream==0{self.uas_rings[usize::from(endpoint)]=next;}else{self.uas_streams[usize::from(endpoint)][usize::from(stream)]=next;}
        self.last_bulk=address;assert_eq!(trb.kind(),1);
        let at=(trb.parameter-BASE) as usize;let length=(trb.status&0x1ffff) as usize;
        self.memory[0xd000+usize::from(endpoint)*32]=1;
        if endpoint&1!=0{self.memory[at..at+length].fill(endpoint.wrapping_add(stream as u8));}else{self.bulk_writes.push(self.memory[at..at+length].to_vec());}
        if self.network==Some(true) && endpoint==11 && self.bulk_code!=0 {
            self.memory[at..at+8].copy_from_slice(&[0xa1,0,1,0,7,0,0,0]);
            self.emit(Trb::new(32,address,(13<<24)|(length-8) as u32,(1<<24)|(u32::from(endpoint)<<16)));
        }else if self.bulk_code!=0{self.emit(Trb::new(32,address,(u32::from(self.bulk_code)<<24)|self.bulk_residual,(1<<24)|(u32::from(endpoint)<<16)));}
    }
    fn bulk(&mut self,endpoint:u8) {
        let index=match endpoint {3=>0,4=>1,_=>panic!("bulk endpoint")};
        let (address,trb,next)=self.next(self.bulk_rings[index]);self.bulk_rings[index]=next;
        self.last_bulk=address;assert_eq!(trb.kind(),1);assert_ne!(trb.control&32,0);
        let length=(trb.status&0x1ffff) as usize;let offset=(trb.parameter-BASE) as usize;
        let code=if self.fail_bulk_at.is_some_and(|(e,n,_)|e==endpoint && n==length){self.fail_bulk_at.take().unwrap().2}else{self.bulk_code};
        self.memory[0xd000+usize::from(endpoint)*32]=if matches!(code,4|6){2}else{1};
        if endpoint==3 {
            assert_ne!(trb.control&4,0);
            if length==13 {let mut reply=b"USBS".to_vec();reply.extend(self.bulk_tag.to_le_bytes());reply.extend([0;5]);self.memory[offset..offset+13].copy_from_slice(&reply);}
            else {
                self.memory[offset..offset+length].fill(0);
                match self.cdb.first().copied().unwrap_or(0xff) {
                    0x12=>{self.memory[offset+3]=2;self.memory[offset+4]=31;},
                    0x25=>{self.memory[offset..offset+4].copy_from_slice(&(65536/self.block_bytes-1).to_be_bytes());self.memory[offset+4..offset+8].copy_from_slice(&self.block_bytes.to_be_bytes());},
                    0x1a=>self.memory[offset]=3,
                    0x88=>{let lba=u64::from_be_bytes(self.cdb[2..10].try_into().unwrap()) as usize;let start=self.lun*128*512+lba*self.block_bytes as usize;self.memory[offset..offset+length].copy_from_slice(&self.disk_data[start..start+length]);},
                    _=>{for i in 0..length {self.memory[offset+i]=(i%251) as u8;}},
                }
            }
        }else {
            let bytes=self.memory[offset..offset+length].to_vec();
            if length==31 && &bytes[..4]==b"USBC" {self.bulk_tag=u32::from_le_bytes(bytes[4..8].try_into().unwrap());self.cdb=bytes[15..15+usize::from(bytes[14])].to_vec();self.lun=usize::from(bytes[13]);}
            else if self.cdb.first()==Some(&0x8a) {let lba=u64::from_be_bytes(self.cdb[2..10].try_into().unwrap()) as usize;let start=self.lun*128*512+lba*self.block_bytes as usize;self.disk_data[start..start+length].copy_from_slice(&bytes);}
            self.bulk_writes.push(bytes);
        }
        if self.unplug_bulk || self.unplug_at==Some((endpoint,length)) {self.regs[0x440/4]=1<<17;self.emit(Trb::new(34,1<<24,0,0));}
        if code!=0 {self.emit(Trb::new(32,address,(u32::from(code)<<24)|self.bulk_residual,(1<<24)|(u32::from(endpoint)<<16)));}
    }
    fn transfer(&mut self)->Result<()> {
        let (setup_address,setup,next)=self.next(self.control);assert_eq!(setup.kind(),2);
        let packet=setup.parameter.to_le_bytes();let n=usize::from(u16::from_le_bytes([packet[6],packet[7]]));
        let mut stages=vec![setup];let mut data_address=None;
        let status_address;
        if n!=0 {
            let (address,t,next)=self.next(next);assert_eq!(t.kind(),3);assert_eq!(t.status&0x1ffff,n as u32);
            data_address=Some(address);stages.push(t);
            let offset=(t.parameter-BASE) as usize;
            if packet[0]&0x80!=0 {
                let mut config=CONFIG.to_vec();let mut device=DEVICE;
                if self.camera.is_some() {
                    config=include_bytes!("fixtures/xplay-camera-config.bin").to_vec();
                    device[7]=64;
                }
                if self.composite {
                    config=CONFIG.to_vec();config[4]=3;
                    let mut second=CONFIG[9..].to_vec();second[2]=7;second[20]=0x82;config.extend(second);
                    let mut third=CONFIG[9..].to_vec();third[2]=8;third[6]=0;third[7]=0;third[16]=74;third[20]=0x83;config.extend(third);
                    if self.composite_reverse {let parts:Vec<_>=config[9..].chunks_exact(25).map(|b|b.to_vec()).collect();config.truncate(9);for part in parts.into_iter().rev(){config.extend(part);}}
                    let length=(config.len() as u16).to_le_bytes();config[2..4].copy_from_slice(&length);
                }
                if self.storage {config=vec![9,2,32,0,1,1,0,0x80,50,9,4,0,0,2,8,6,0x50,0,7,5,0x81,2,64,0,0,7,5,2,2,64,0,0];}
                if self.super_speed {device[7]=9;config=vec![9,2,44,0,1,1,0,0x80,50,9,4,0,0,2,8,6,0x50,0,7,5,0x81,2,0,4,0,6,48,15,0,0,0,7,5,2,2,0,4,0,6,48,15,0,0,0];}
                if self.uas {
                    config=vec![9,2,62,0,1,1,0,0x80,0,9,4,0,0,4,8,6,0x62,0];
                    for (address,pipe) in [(0x86,2),(5,1),(8,4),(0x87,3)] {
                        config.extend([7,5,address,2,0,if self.super_speed{4}else{2},0]);
                        if self.super_speed{config.extend([6,48,15,if pipe==1{0}else{4},0,0]);}
                        config.extend([4,0x24,pipe,0]);
                    }
                    let length=(config.len() as u16).to_le_bytes();config[2..4].copy_from_slice(&length);
                }
                if let Some(cdc)=self.network {config=ethernet_config::config(cdc);}
                if let Some(custom)=&self.custom_config {config=custom.clone();}
                if self.network.is_some() && self.storage {
                    config.extend([9,4,0,0,2,8,6,0x50,0,7,5,0x81,2,64,0,0,7,5,2,2,64,0,0]);
                    config[4]+=1;let n=(config.len() as u16).to_le_bytes();config[2..4].copy_from_slice(&n);
                }
                if let Some(second)=&self.network_second {
                    device[17]=2;
                    if packet[3]==2 {assert_eq!(&packet[4..6],&[0,0]);assert!(packet[2]<2);if packet[2]==1{config=second.clone();}}
                }
                if self.audio {
                    let mut audio=audio_config::config(2);
                    if self.network.is_some() {
                        let mut at=9;while at<audio.len(){let size=audio[at] as usize;
                            if audio[at+1]==4 {if audio[at+2]==7 {audio[at+2]=5;}else if audio[at+2]==3 {audio[at+2]=4;}}
                            if audio[at+1]==0x24 && audio[at+2]==1 && size==9 {audio[at+8]=5;}
                            at+=size;
                        }
                    }
                    if self.storage || self.network.is_some() {
                        config.extend_from_slice(&audio[9..]);config[4]+=audio[4];
                        let length=(config.len() as u16).to_le_bytes();config[2..4].copy_from_slice(&length);
                    }else{config=audio;}
                }
                if self.mixed {
                    let mut hid=CONFIG[9..].to_vec();hid[2]=17;hid[20]=0x89;
                    config.extend(hid);config[4]+=1;
                    let length=(config.len() as u16).to_le_bytes();config[2..4].copy_from_slice(&length);
                }
                if self.wacom {device[8..14].copy_from_slice(&[0x6a,5,0,0,0x10,0x42]);config[16]=2;}
                if self.tablet {config[15]=0;config[16]=0;config[25]=74;}
                let network_string=if self.network==Some(true) && packet[3]==3 {
                    if packet[2]==0 {vec![4,3,9,4]}else{let mut b=vec![26,3];for c in b"525400123456"{b.extend([*c,0]);}b}
                }else{vec![]};
                let source=if let Some(camera) = &self.camera && packet == [0xa1,0x81,0,3,0,1,1,0] {
                    core::slice::from_ref(&camera.exposure_priority)
                } else if self.camera.is_some() && packet[..4]==[0xa1,0x81,0,1] {&self.camera.as_ref().unwrap().probe[..]}else if self.audio && packet[..2]==[0xa1,0x81] && packet[3]==2 {&[0,0xf8][..]}else if self.audio && packet[..4]==[0xa1,0x81,0,1] {&[0][..]}else if !network_string.is_empty(){&network_string[..]}else if self.storage && packet[1]==0xfe {&[2][..]}else if self.wacom && packet[1]==1 {&[2,0,0,0,0,0,129][..]}else{match packet[3] {1=>&device[..],2=>&config[..],0x22 if self.tablet || self.composite=>include_bytes!("fixtures/qemu-tablet-report.bin"),_=>panic!("descriptor")}};
                let actual=n.min(source.len());self.memory[offset..offset+actual].copy_from_slice(&source[..actual]);
                if actual<n {self.emit(Trb::new(32,address,(13<<24)|(n-actual) as u32,(1<<24)|(1<<16)));}
            } else if let Some(camera) = &mut self.camera && packet == [0x21,1,0,3,0,1,1,0] {
                assert_eq!(n, 1);
                camera.exposure_priority = self.memory[offset];
            } else if let Some(camera)=&mut self.camera {
                assert_eq!(n,26);
                assert_eq!(packet[..2],[0x21,1]);
                if packet[3]==1 {
                    camera.probe.copy_from_slice(&self.memory[offset..offset+n]);
                    camera.probe[18..22].copy_from_slice(&400000u32.to_le_bytes());
                    camera.probe[22..26].copy_from_slice(&384u32.to_le_bytes());
                } else {
                    assert_eq!(packet[3],2);
                    assert_eq!(self.memory[offset..offset+n],camera.probe);
                }
            }else {
                assert_eq!(n,1);
                if self.audio && packet[1]==1{assert_eq!(packet,[0x21,1,0,1,if self.network.is_some(){4}else{3},2,1,0]);assert_eq!(self.memory[offset],0);}
                else if self.wacom {assert_eq!(&packet[..6],&[0x21,9,2,3,0,0]);assert_eq!(self.memory[offset],2);}
                else {assert_eq!(&packet[..4],&[0x21,9,0,2]);assert!(packet[4]==0 || (self.composite && packet[4]==7) || (self.mixed && packet[4]==17));assert_eq!(packet[5],0);self.leds.push(self.memory[offset]);}
            }
            let (address,status,next)=self.next(next);status_address=address;stages.push(status);self.control=next;
        }else {
            let (address,status,next)=self.next(next);status_address=address;stages.push(status);self.control=next;
        }
        if packet[..2]==[1,11] && let Some(camera)=&mut self.camera {
            if packet[2]==0 && camera.streaming {
                assert!(camera.stopped,"device alternate released before the host stopped its endpoint");
            }
            camera.streaming=packet[2]!=0;
            camera.stopped=false;
        }
        assert_eq!(stages.last().unwrap().kind(),4);self.requests.push((packet,stages));
        let (address,code,slot)=match self.fault {
            Fault::StallIdle if packet[..2]==[0x21,10]=>(setup_address,6,1),
            Fault::StallLed if packet[..4]==[0x21,9,0,2]=>(data_address.unwrap(),6,1),
            Fault::None|Fault::StallIdle|Fault::StallLed=>(status_address,1,1),Fault::StallSetup=>(setup_address,6,1),
            Fault::StallData=>(data_address.unwrap(),6,1),Fault::StatusError=>(status_address,4,1),
            Fault::Foreign=>(status_address,1,2),Fault::NoCompletion=>return Ok(()),Fault::Doorbell=>return Err(Error::Backend),
            Fault::ShortIn=>{
                self.emit(Trb::new(32,data_address.unwrap(),(13<<24)|1,(1<<24)|(1<<16)));
                (status_address,1,1)
            },
        };
        self.emit(Trb::new(32,address,code<<24,(slot<<24)|(1<<16)));Ok(())
    }
}
impl Bus for Model {
    fn failed_event(&mut self, event:Trb) {
        if let Some(camera)=&mut self.camera {camera.rejected.push(event);}
    }
    fn base(&self)->u64 {BASE}
    fn read_reg(&mut self,o:usize)->Result<u32>{
        if o == 0x44 {
            if let Some(camera) = &mut self.camera { camera.status_reads += 1; }
        }
        Ok(self.regs[o/4])
    }
    fn write_reg(&mut self,o:usize,v:u32)->Result<()> {
        if o == 0x2004 && v == 3 && self.camera.as_ref().is_some_and(|c| c.fail_refill) { return Err(Error::Backend); }
        if o==0x1020 {self.regs[o/4]=(v&2)|(self.regs[o/4]&1&!(v&1));return Ok(());}
        if o==0x440 {
            if self.regs[0x10/4] & 8 != 0 && self.regs[o/4] & (1<<9) == 0 && v & (1<<9) != 0 {
                self.regs[o/4] |= (1<<9) | (1<<10) | 1;
            }
            self.regs[o/4]&=!(v&0x00fe_0000);
            if v&(1<<4)!=0 && self.regs[o/4]&1!=0 {self.regs[o/4]|=2;}
            return Ok(());
        }
        if o==0x44 {self.regs[o/4]&=!v;return Ok(());}
        self.regs[o/4]=v;
        if o==0x40 {if v&2!=0 {self.regs[o/4]=0;}self.regs[0x44/4]=u32::from(v&1==0);}
        if o==0x2000 {self.doorbells+=1;self.command();}
        if o==0x2004 {self.doorbells+=1;if v==1 {self.transfer()?;}else if self.mixed && v==19 {}else if self.audio && v==2{
            assert_eq!(v,2);let before=self.audio_packets.len();loop{
            let address=self.audio_ring;let t=self.trb(address);if t.control&1!=u32::from(self.audio_cycle){break;}
            if t.kind()==6{self.audio_ring=t.parameter;if t.control&2!=0{self.audio_cycle=!self.audio_cycle;}continue;}
            self.audio_ring=address+16;self.last_bulk=address;
            assert_eq!(t.kind(),5);let at=(t.parameter-BASE) as usize;let n=(t.status&0x1ffff) as usize;self.audio_packets.push(self.memory[at..at+n].to_vec());
            if self.bulk_code!=0{self.emit(Trb::new(32,address,u32::from(self.bulk_code)<<24|self.bulk_residual,1<<24|2<<16));}
            }self.audio_batches.push(self.audio_packets.len()-before);
        }else if self.uas || self.network.is_some(){self.uas_bulk(v as u8,(v>>16) as u16);}else if self.storage{self.bulk(v as u8);}}
        Ok(())
    }
    fn read_word(&mut self,o:usize)->Result<u32>{Ok(u32::from_le_bytes(self.memory[o..o+4].try_into().unwrap()))}
    fn write_word(&mut self,o:usize,v:u32)->Result<()>{self.memory[o..o+4].copy_from_slice(&v.to_le_bytes());Ok(())}
    fn read_bytes(&mut self,o:usize,b:&mut[u8])->Result<()>{b.copy_from_slice(&self.memory[o..o+b.len()]);Ok(())}
    fn write_bytes(&mut self,o:usize,b:&[u8])->Result<()>{self.memory[o..o+b.len()].copy_from_slice(b);Ok(())}
    fn acquire(&mut self){} fn publish(&mut self){}
    fn now_ns(&self)->u64 {let n=self.now.get();self.now.set(n+10_000_000);n}
}
#[test]
fn claimed_controller_must_still_be_halted_and_ready() {
    for (command,status) in [(1,0),(2,1),(0,1<<11)] {
        let mut model=Model::new();
        model.regs[0x40/4]=command;
        model.regs[0x44/4]=status;
        assert!(matches!(Controller::from_reset_handoff(model,aluminos_usb::ethernet::Selection::Auto),
            Err(Error::Controller)));
    }
}
#[test]
fn root_keyboard_enumerates_when_controller_requires_port_power() {
    let mut model = Model::new();
    model.regs[0x10/4] |= 8;
    model.regs[0x440/4] = 0;
    let mut controller = Controller::initialize(model).unwrap();
    assert!(controller.capabilities().keyboard);
    controller.shutdown().unwrap();
}
struct Sink;impl InputSink for Sink {fn batch(&mut self,_:&[Event]){}}
#[test]fn wacom_switches_vendor_mode_then_activates_input_before_interrupt_wait() {
    let mut model=Model::new();model.wacom=true;
    let mut c=Controller::initialize(model).unwrap();assert!(c.capabilities().absolute_pointer);
    let requests=&c.bus_mut().requests;
    let feature=requests.iter().position(|(p,_)|p[..4]==[0x21,9,2,3]).unwrap();
    let activate=requests.iter().position(|(p,_)|p[..4]==[0xa1,1,2,1]).unwrap();
    assert!(feature<activate);
    assert!(!requests.iter().any(|(p,_)|p[0]==0x21 && p[1]==11));
    c.shutdown().unwrap();
}
#[test]fn report_only_tablet_enumerates_without_boot_protocol_request_and_delivers_position() {
    use aluminos_input::{Axis,Button};
    let mut model=Model::new();model.tablet=true;model.fault=Fault::StallIdle;
    let mut c=Controller::initialize(model).unwrap();
    assert!(c.capabilities().absolute_pointer);assert!(!c.capabilities().relative_pointer);
    assert!(!c.bus_mut().requests.iter().any(|(p,_)|p[0]==0x21 && p[1]==11));
    let report=[1,0xff,0x7f,0,0,0];
    c.bus_mut().write_bytes(0xd000+0x4800,&report).unwrap();
    c.bus_mut().emit(Trb::new(32,BASE+0x10000,(13<<24)|2,(1<<24)|(3<<16)));
    struct Collect(Vec<Event>);impl InputSink for Collect {fn batch(&mut self,e:&[Event]){self.0.extend_from_slice(e);}}
    let mut sink=Collect(Vec::new());c.poll(256,&mut sink).unwrap();
    assert_eq!(sink.0,vec![Event::Absolute{axis:Axis::X,position:65535},Event::Absolute{axis:Axis::Y,position:0},Event::Button{button:Button::Primary,pressed:true}]);
    c.shutdown().unwrap();
}
#[test]
fn pointer_receives_a_burst_in_order_before_the_first_software_poll() {
    use aluminos_input::Axis;
    let mut model=Model::new();
    model.tablet=true;
    let mut c=Controller::initialize(model).unwrap();
    struct Positions(Vec<u16>);
    impl InputSink for Positions {
        fn batch(&mut self,events:&[Event]) {
            for event in events {
                if let Event::Absolute{axis:Axis::X,position}=event {self.0.push(*position);}
            }
        }
    }
    let mut positions=Positions(Vec::new());
    let mut cursor=BASE+0x10000;
    for _ in 0..32 {
        for x in 1u8..=16 {
            let (address,trb,next)=c.bus_mut().next(cursor);
            cursor=next;
            assert_eq!(trb.kind(),1);
            c.bus_mut().write_bytes((trb.parameter-BASE) as usize,&[0,x,0,0,0,0]).unwrap();
            c.bus_mut().emit(Trb::new(32,address,(13<<24)|2,(1<<24)|(3<<16)));
        }
        c.poll(256,&mut positions).unwrap();
        assert_eq!(positions.0,(1..=16).map(|x|x*2).collect::<Vec<_>>());
        positions.0.clear();
    }
    c.shutdown().unwrap();
}

#[test]fn reconnect_retires_slots_and_restores_keyboard_led_state_across_ring_wraps() {
    let mut c=Controller::initialize(Model::new()).unwrap();
    c.set_led(Led::CapsLock,true).unwrap();
    for cycle in 1..=80 {
        c.bus_mut().regs[0x440/4]=1<<17;
        c.bus_mut().emit(Trb::new(34,1<<24,1<<24,0));
        c.poll(256,&mut Sink).unwrap();
        assert_eq!(c.counts(),(cycle,cycle));assert!(!c.capabilities().keyboard);
        c.bus_mut().regs[0x440/4]=(1<<17)|(1<<10)|1;
        c.bus_mut().emit(Trb::new(34,1<<24,1<<24,0));
        c.poll(256,&mut Sink).unwrap();
        assert_eq!(c.counts(),(cycle+1,cycle));assert!(c.capabilities().keyboard);
        assert_eq!(*c.bus_mut().leds.last().unwrap(),2);
    }
    c.shutdown().unwrap();
}
#[test]fn short_descriptor_cannot_be_admitted_as_a_complete_device() {
    let mut model=Model::new();model.fault=Fault::ShortIn;
    assert!(matches!(Controller::initialize(model),Err(Error::Descriptor)));
}
#[test]fn enumerated_keyboard_consumes_control_out_and_preserves_other_led_bits() {
    let mut c=Controller::initialize(Model::new()).unwrap();assert!(c.capabilities().keyboard);
    for (led,on) in [(Led::CapsLock,true),(Led::NumLock,true),(Led::ScrollLock,true),(Led::CapsLock,false)] {c.set_led(led,on).unwrap();}
    assert_eq!(c.bus_mut().leds,[0,2,3,7,5]);
    for (packet,stages) in &c.bus_mut().requests {
        if packet[1]!=9 || packet[0]!=0x21 {continue;}
        assert_eq!(stages.len(),3);assert_eq!(stages[0].control>>16&3,2);
        assert_eq!(stages[1].control>>16&1,0);assert_eq!(stages[2].control>>16&1,1);
    }
    c.shutdown().unwrap();assert_eq!(c.set_led(Led::CapsLock,true),Err(Error::Controller));
}
#[test]fn repeated_control_transfers_wrap_both_producer_and_event_rings() {
    let mut c=Controller::initialize(Model::new()).unwrap();
    for i in 0..600 {c.set_led(Led::CapsLock,i%2==0).unwrap();}
    assert_eq!(c.bus_mut().leds.len(),601);assert_eq!(*c.bus_mut().leds.last().unwrap(),0);
    c.shutdown().unwrap();
}
#[test]fn failed_transfer_never_allows_reuse_or_false_led_success() {
    for fault in [Fault::StatusError,Fault::Foreign,Fault::Doorbell] {
        let mut c=Controller::initialize(Model::new()).unwrap();c.bus_mut().fault=fault;
        assert!(c.set_led(Led::CapsLock,true).is_err());let submitted=c.bus_mut().doorbells;
        assert_eq!(c.set_led(Led::NumLock,true),Err(Error::Controller));
        assert_eq!(c.poll(1,&mut Sink),Err(Error::Controller));assert_eq!(c.bus_mut().doorbells,submitted);
        c.shutdown().unwrap();
    }
}

#[test]
fn control_timeout_releases_td_only_after_endpoint_fence() {
    for failed_command in [None, Some(15), Some(16)] {
        let mut c = Controller::initialize(Model::new()).unwrap();
        c.bus_mut().fault = Fault::NoCompletion;
        c.bus_mut().fail_command = failed_command;
        assert!(c.set_led(Led::CapsLock, true).is_err());
        c.bus_mut().fault = Fault::None;
        if failed_command.is_none() {
            assert_eq!(c.bus_mut().resets, [(15, 1), (16, 1)]);
            c.poll(1, &mut Sink).unwrap();
            c.set_led(Led::NumLock, true).unwrap();
        } else {
            assert_eq!(c.poll(1, &mut Sink), Err(Error::Controller));
        }
        c.shutdown().unwrap();
    }
}

#[test]fn control_stall_requires_reset_and_new_dequeue_before_reuse() {
    for fault in [Fault::StallSetup,Fault::StallData] {
        let mut c=Controller::initialize(Model::new()).unwrap();c.bus_mut().fault=fault;
        assert_eq!(c.set_led(Led::CapsLock,true),Err(Error::Stall));
        assert_eq!(c.bus_mut().resets,[(14,1),(16,1)]);
        c.bus_mut().fault=Fault::None;c.set_led(Led::NumLock,true).unwrap();
        assert_eq!(*c.bus_mut().leds.last().unwrap(),1);c.shutdown().unwrap();
    }
}
#[test]fn bot_uses_actual_control_and_bulk_trbs_through_ring_wraps() {
    use aluminos_usb::bot::{Device,Data,Status};
    let mut model=Model::new();model.storage=true;
    let mut c=Controller::initialize(model).unwrap();assert_eq!(c.counts(),(1,0));
    let disk=c.storage_devices()[0];let mut t=c.storage_transport(disk.id).unwrap();
    let mut bot=Device::discover(&mut t,disk.interface).unwrap();assert_eq!(bot.max_lun(),2);
    for lun in (0..600u32).map(|i|(i%3) as u8) {
        let mut bytes=[0;512];let done=bot.execute(&mut t,lun,&[0x28],Data::In(&mut bytes)).unwrap();
        assert_eq!((done.status,done.processed),(Status::Passed,512));
        for (i,b) in bytes.iter().enumerate(){assert_eq!(*b,(i%251) as u8);}
        let done=bot.execute(&mut t,lun,&[0x2a],Data::Out(&bytes)).unwrap();assert_eq!(done.processed,512);
    }
    assert_eq!(c.bus_mut().bulk_writes.len(),1800);c.shutdown().unwrap();
}
#[test]fn bulk_short_and_stall_preserve_ownership_until_endpoint_reset() {
    use aluminos_usb::bot::Transport;
    let mut model=Model::new();model.storage=true;
    let mut c=Controller::initialize(model).unwrap();let disk=c.storage_devices()[0];
    c.bus_mut().bulk_code=13;c.bus_mut().bulk_residual=6;
    let mut bytes=[0;8];let result=c.storage_transport(disk.id).unwrap().bulk_in(0x81,&mut bytes).unwrap();
    assert_eq!((result.bytes,result.stalled),(2,false));assert_eq!(bytes,[0,1,0,0,0,0,0,0]);
    c.bus_mut().bulk_code=6;c.bus_mut().bulk_residual=8;
    assert!(c.storage_transport(disk.id).unwrap().bulk_in(0x81,&mut bytes).unwrap().stalled);
    let before=c.bus_mut().doorbells;
    assert_eq!(c.storage_transport(disk.id).unwrap().bulk_in(0x81,&mut bytes),Err(Error::Busy));assert_eq!(c.bus_mut().doorbells,before);
    c.storage_transport(disk.id).unwrap().clear_halt(0x81).unwrap();
    assert_eq!(c.bus_mut().resets,[(14,3),(16,3)]);
    c.bus_mut().bulk_code=1;c.bus_mut().bulk_residual=0;
    assert_eq!(c.storage_transport(disk.id).unwrap().bulk_in(0x81,&mut bytes).unwrap().bytes,8);c.shutdown().unwrap();
}
#[test]fn stale_storage_identity_is_rejected_after_same_slot_reconnect() {
    use aluminos_usb::bot::Transport;
    let mut model=Model::new();model.storage=true;
    let mut c=Controller::initialize(model).unwrap();let old=c.storage_devices()[0];
    c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
    assert!(c.storage_devices().is_empty());
    c.bus_mut().regs[0x440/4]=(1<<17)|(1<<10)|3;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
    let new=c.storage_devices()[0];assert_ne!(old.id,new.id);
    assert!(matches!(c.storage_transport(old.id),Err(Error::Disconnected)));
    assert_eq!(c.storage_transport(new.id).unwrap().bulk_in(0x81,&mut[0;8]).unwrap().bytes,8);c.shutdown().unwrap();
}

#[test]
fn boot_disk_selection_preserves_unclaimed_luns() {
    use aluminos_usb::storage_service::Storage;
    let mut model=Model::new();
    model.storage=true;
    let mut controller=Controller::initialize(model).unwrap();
    let mut service=Storage::default();
    service.refresh(&mut controller).unwrap();
    assert!(service.select_client::<()>(|_,_,_|Err(())).is_err());
    let root=service.select_client::<()>(|_,lun,_|Ok(lun==1)).unwrap();
    assert!(root.is_some());
    assert_eq!(service.take_clients().iter().map(|(_,lun,_)|*lun).collect::<Vec<_>>(),vec![0,2]);
    controller.shutdown().unwrap();
}

#[test]fn block_clients_share_usb_owner_without_sharing_dma_or_completions() {
    use aluminos_usb::storage_service::Storage;
    use aluminos_block::{BlockDevice,Completion};
    let mut model=Model::new();model.storage=true;
    let mut c=Controller::initialize(model).unwrap();let mut service=Storage::default();service.refresh(&mut c).unwrap();
    let mut clients=service.take_clients();assert_eq!(clients.len(),3);assert!(service.take_clients().is_empty());
    for (i,(_,lun,client)) in clients.iter_mut().enumerate() {
        assert_eq!(*lun,i as u8);assert_eq!(client.geometry().sectors,128);
        let mut bytes=vec![0x30+i as u8;4096];client.try_write(8,&bytes).unwrap();bytes.fill(0xff);
        assert_eq!(client.try_flush(),Err(aluminos_block::Error::Busy));assert!(client.poll().unwrap().is_none());
    }
    assert!(service.ready());for _ in 0..3 {assert_eq!(service.poll(&mut c),1);}assert!(!service.ready());
    for (_,_,client) in &mut clients {
        assert_eq!(client.try_read(8,8),Err(aluminos_block::Error::Busy));
        assert!(matches!(client.poll().unwrap(),Some(Completion::Write{sector:8,sectors:8})));
        client.try_flush().unwrap();
    }
    for _ in 0..3 {assert_eq!(service.poll(&mut c),1);}
    for (_,_,client) in &mut clients {assert_eq!(client.poll().unwrap(),Some(Completion::Flush));client.try_read(8,8).unwrap();}
    for _ in 0..3 {assert_eq!(service.poll(&mut c),1);}
    for (i,(_,_,client)) in clients.iter_mut().enumerate() {
        let Some(Completion::Read{sector:8,data})=client.poll().unwrap() else{panic!("read result")};
        assert_eq!(data.as_ref(),vec![0x30+i as u8;4096]);
    }
    clients[0].2.try_read(0,1).unwrap();service.close();
    for (_,_,client) in &mut clients {assert_eq!(client.poll(),Err(aluminos_block::Error::Device));assert_eq!(client.try_read(0,1),Err(aluminos_block::Error::Device));}
    c.shutdown().unwrap();
}
#[test]fn unplug_completes_queued_block_request_and_reconnect_publishes_new_clients() {
    use aluminos_usb::storage_service::Storage;
    use aluminos_block::BlockDevice;
    let mut model=Model::new();model.storage=true;let mut c=Controller::initialize(model).unwrap();
    let mut service=Storage::default();service.refresh(&mut c).unwrap();let mut old=service.take_clients();old[0].2.try_read(0,1).unwrap();
    c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();service.refresh(&mut c).unwrap();
    assert_eq!(old[0].2.poll(),Err(aluminos_block::Error::Device));assert_eq!(service.poll(&mut c),0);
    c.bus_mut().regs[0x440/4]=(1<<17)|(1<<10)|3;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();service.refresh(&mut c).unwrap();
    let new=service.take_clients();assert_eq!(new.len(),3);assert_ne!(old[0].0,new[0].0);
    assert_eq!(old[1].2.try_flush(),Err(aluminos_block::Error::Device));c.shutdown().unwrap();
}

#[test]fn superspeed_bot_sets_1024_packet_and_burst_from_companions() {
    use aluminos_usb::bot::Transport;
    let mut model=Model::new();model.storage=true;model.super_speed=true;model.regs[0x440/4]=(4<<10)|3;
    let mut c=Controller::initialize(model).unwrap();let disk=c.storage_devices()[0];
    let ep=c.bus_mut().read_word(0xd000+3*32+4).unwrap();assert_eq!(ep>>16,1024);assert_eq!((ep>>8)&255,15);
    assert_eq!(c.storage_transport(disk.id).unwrap().bulk_in(0x81,&mut[0;1024]).unwrap().bytes,1024);c.shutdown().unwrap();
}
#[test]fn runtime_disk_workload_checks_full_fixture_before_any_write() {
    use aluminos_usb::{storage_service::Storage,storage_diagnostic::{Run,initial,written}};
    for corrupt in [false,true] {
        let mut model=Model::new();model.storage=true;
        for lun in 0..3 {for sector in 0..128 {for i in 0..512 {model.disk_data[(lun*128+sector)*512+i]=initial(sector as u64,i);}}}
        if corrupt {model.disk_data[127*512+511]^=1;}
        let mut c=Controller::initialize(model).unwrap();let mut storage=Storage::default();storage.refresh(&mut c).unwrap();
        let mut run=Run::start(storage.take_clients()).unwrap();let mut outcome=None;
        for _ in 0..1000 {storage.poll(&mut c);if let Some(result)=run.advance(){outcome=Some(result);break;}}
        if corrupt {
            assert_eq!(outcome,Some(Err(aluminos_block::Error::Device)));
            assert!(c.bus_mut().bulk_writes.iter().all(|b|b.len()==31));
        }else {
            assert_eq!(outcome,Some(Ok(3)));
            for lun in 0..3 {for sector in 0..128 {for i in 0..512 {
                let expected=if (7..15).contains(&sector){written(lun as u8,7,(sector-7)*512+i)}else{initial(sector as u64,i)};
                assert_eq!(c.bus_mut().disk_data[(lun*128+sector)*512+i],expected);
            }}}
        }
        c.shutdown().unwrap();
    }
}

#[test]fn root_unplug_during_bulk_disables_slot_before_reuse_without_poisoning_controller() {
    use aluminos_usb::bot::Transport;
    for code in [0,1,4] {for late in [false,true] {
        let mut model=Model::new();model.storage=true;let mut c=Controller::initialize(model).unwrap();let old=c.storage_devices()[0];
        c.bus_mut().unplug_bulk=true;c.bus_mut().bulk_code=code;c.bus_mut().late_bulk=late;
        let mut bytes=[0xa5;512];
        assert_eq!(c.storage_transport(old.id).unwrap().bulk_in(0x81,&mut bytes),Err(Error::Disconnected));
        assert_eq!(bytes,[0xa5;512]);assert_eq!(c.bus_mut().disabled,1);assert_eq!(c.counts(),(1,1));
        c.poll(256,&mut Sink).unwrap();assert!(matches!(c.storage_transport(old.id),Err(Error::Disconnected)));
        c.bus_mut().unplug_bulk=false;c.bus_mut().bulk_code=1;c.bus_mut().late_bulk=false;
        c.bus_mut().regs[0x440/4]=(1<<17)|(1<<10)|3;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
        let new=c.storage_devices()[0];assert_ne!(new.id,old.id);
        assert_eq!(c.storage_transport(new.id).unwrap().bulk_in(0x81,&mut bytes).unwrap().bytes,512);c.shutdown().unwrap();
    }}
}
#[test]fn connected_bulk_timeout_and_transaction_error_fence_dma_and_allow_fresh_io() {
    use aluminos_usb::bot::Transport;
    for code in [0,4] {for incoming in [false,true] {for late in [false,true] {
        let mut model=Model::new();model.storage=true;let mut c=Controller::initialize(model).unwrap();let disk=c.storage_devices()[0];
        c.bus_mut().bulk_code=code;c.bus_mut().late_bulk=late;
        let mut data=[0xa5;512];
        let started=c.bus_mut().now.get();
        let result=if incoming {c.storage_transport(disk.id).unwrap().bulk_in(0x81,&mut data)}else{c.storage_transport(disk.id).unwrap().bulk_out(2,&data)};
        assert_eq!(result,Err(if code==0{Error::Timeout}else{Error::Completion}));
        if code==0 {
            let elapsed=c.bus_mut().now.get()-started;
            assert!((30_000_000_000..31_000_000_000).contains(&elapsed),"BOT timeout: {elapsed} ns");
        }
        assert_eq!(data,[0xa5;512]);assert_eq!(c.bus_mut().disabled,0);
        let endpoint=if incoming{3}else{4};
        assert_eq!(c.bus_mut().resets,[(if code==0{15}else{14},endpoint),(16,endpoint)]);
        c.bus_mut().bulk_code=1;c.bus_mut().late_bulk=false;
        c.poll(256,&mut Sink).unwrap();
        assert_eq!(c.storage_transport(disk.id).unwrap().bulk_in(0x81,&mut data).unwrap().bytes,512);
        c.shutdown().unwrap();
    }}}
}

#[test]fn reconnect_uses_fresh_clients_and_verifies_saved_data_without_rewriting_it() {
    use aluminos_usb::{storage_service::Storage,storage_diagnostic::{Run,initial}};
    for corrupt in [false,true] {
        let mut model=Model::new();model.storage=true;
        for lun in 0..3 {for sector in 0..128 {for i in 0..512 {model.disk_data[(lun*128+sector)*512+i]=initial(sector as u64,i);}}}
        let mut c=Controller::initialize(model).unwrap();let mut storage=Storage::default();storage.refresh(&mut c).unwrap();
        let mut old=Run::start(storage.take_clients()).unwrap();let mut result=None;
        for _ in 0..1000 {storage.poll(&mut c);if let Some(r)=old.advance(){result=Some(r);break;}}
        assert_eq!(result,Some(Ok(3)));assert_eq!(old.retired(),Err(aluminos_block::Error::Busy));
        old.watch().unwrap();c.bus_mut().unplug_bulk=true;c.bus_mut().bulk_code=4;
        storage.poll(&mut c);assert_eq!(old.advance(),Some(Err(aluminos_block::Error::Device)));
        c.poll(256,&mut Sink).unwrap();storage.refresh(&mut c).unwrap();old.retired().unwrap();
        let writes=c.bus_mut().bulk_writes.iter().filter(|b|b.len()!=31).count();
        c.bus_mut().unplug_bulk=false;c.bus_mut().bulk_code=1;
        if corrupt {c.bus_mut().disk_data[7*512+42]^=1;}
        c.bus_mut().regs[0x440/4]=(1<<17)|(1<<10)|3;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();storage.refresh(&mut c).unwrap();
        let mut new=Run::saved(storage.take_clients()).unwrap();let mut result=None;
        for _ in 0..1000 {storage.poll(&mut c);if let Some(r)=new.advance(){result=Some(r);break;}}
        assert_eq!(result,Some(if corrupt{Err(aluminos_block::Error::Device)}else{Ok(3)}));
        assert_eq!(c.bus_mut().bulk_writes.iter().filter(|b|b.len()!=31).count(),writes);
        old.retired().unwrap();c.shutdown().unwrap();
    }
}

#[test]fn interrupted_write_never_replays_or_publishes_success_at_any_bot_stage() {
    use aluminos_usb::storage_service::Storage;
    use aluminos_block::BlockDevice;
    for stage in [(4,31),(4,512),(3,13)] {
        let mut model=Model::new();model.storage=true;
        let mut c=Controller::initialize(model).unwrap();let mut storage=Storage::default();storage.refresh(&mut c).unwrap();
        let mut clients=storage.take_clients();
        let before=c.bus_mut().bulk_writes.len();c.bus_mut().unplug_at=Some(stage);
        clients[0].2.try_write(32,&[0xa5;4096]).unwrap();
        clients[1].2.try_write(32,&[0x5a;4096]).unwrap();
        assert_eq!(storage.poll(&mut c),1);
        assert_eq!(clients[0].2.poll(),Err(aluminos_block::Error::Device));
        assert_eq!(c.bus_mut().disabled,1);
        c.poll(256,&mut Sink).unwrap();storage.refresh(&mut c).unwrap();
        assert_eq!(clients[1].2.poll(),Err(aluminos_block::Error::Device));
        for _ in 0..4 {assert_eq!(storage.poll(&mut c),0);}
        let writes=&c.bus_mut().bulk_writes[before..];
        assert_eq!(writes.iter().filter(|b|b.len()==31).count(),1);
        assert_eq!(writes.iter().filter(|b|b.len()!=31).count(),usize::from(stage!=(4,31)));
        let bytes=&c.bus_mut().disk_data;
        assert!(bytes[..32*512].iter().all(|b|*b==0));
        assert!(bytes[33*512..].iter().all(|b|*b==0));
        assert!(bytes[32*512..33*512].iter().all(|b|*b==if stage==(4,31){0}else{0xa5}));
        assert_eq!(clients[0].2.try_flush(),Err(aluminos_block::Error::Device));
        c.shutdown().unwrap();
    }
}

#[test]fn failed_bulk_fence_never_reopens_dma() {
    use aluminos_usb::bot::Transport;
    for (code,command) in [(0,15),(4,14),(4,16)] {
        let mut model=Model::new();model.storage=true;
        let mut c=Controller::initialize(model).unwrap();let disk=c.storage_devices()[0];
        c.bus_mut().bulk_code=code;c.bus_mut().fail_command=Some(command);
        let mut bytes=[0xa5;512];
        assert_eq!(c.storage_transport(disk.id).unwrap().bulk_in(0x81,&mut bytes),Err(Error::Completion));
        assert_eq!(bytes,[0xa5;512]);
        assert!(matches!(c.storage_transport(disk.id),Err(Error::Controller)));
        c.bus_mut().fail_command=None;c.shutdown().unwrap();
    }
}
#[test]fn bot_recovers_failed_write_without_replay_then_serves_new_requests() {
    use aluminos_usb::storage_service::Storage;
    use aluminos_block::{BlockDevice,Completion};
    for code in [0,4] {for (endpoint,length) in [(4,31),(4,512),(3,13)] {
        let mut model=Model::new();model.storage=true;
        let mut c=Controller::initialize(model).unwrap();let mut storage=Storage::default();storage.refresh(&mut c).unwrap();
        let mut clients=storage.take_clients();let before=c.bus_mut().bulk_writes.len();
        c.bus_mut().fail_bulk_at=Some((endpoint,length,code));
        clients[0].2.try_write(32,&[0xa5;512]).unwrap();assert_eq!(storage.poll(&mut c),1);
        assert_eq!(clients[0].2.poll(),Err(if code==0{aluminos_block::Error::Timeout}else{aluminos_block::Error::Device}));
        let writes=&c.bus_mut().bulk_writes[before..];
        assert_eq!(writes.iter().filter(|b|b.len()==31).count(),1);
        assert_eq!(writes.iter().filter(|b|b.len()!=31).count(),usize::from(length!=31));
        let requests=&c.bus_mut().requests;
        assert_eq!(requests[requests.len()-3..].iter().map(|(r,_)|*r).collect::<Vec<_>>(),vec![[0x21,0xff,0,0,0,0,0,0],[2,1,0,0,0x81,0,0,0],[2,1,0,0,2,0,0,0]]);
        clients[0].2.try_read(32,1).unwrap();assert_eq!(storage.poll(&mut c),1);
        assert_eq!(clients[0].2.poll(),Ok(Some(Completion::Read{sector:32,data:vec![if length==31{0}else{0xa5};512].into()})));
        c.poll(256,&mut Sink).unwrap();c.shutdown().unwrap();
    }}
}

#[test]fn directory_separates_controllers_and_never_reissues_claimed_or_removed_clients() {
    use aluminos_usb::{storage_directory::Directory,storage_service::Storage};
    use aluminos_block::BlockDevice;
    let directory=Directory::new();let owners=[directory.register().unwrap(),directory.register().unwrap()];
    let mut controllers=Vec::new();let mut services=Vec::new();
    for owner in owners {
        let mut model=Model::new();model.storage=true;let mut c=Controller::initialize(model).unwrap();
        let mut service=Storage::default();service.refresh(&mut c).unwrap();
        for (id,lun,client) in service.take_clients(){directory.publish(owner,id,lun,client).unwrap();}
        controllers.push(c);services.push(service);
    }
    let descriptors=directory.list();assert_eq!(descriptors.len(),6);
    assert_eq!(descriptors[0].key.device,descriptors[3].key.device);
    assert_ne!(descriptors[0].key,descriptors[3].key);
    let mut first=directory.claim(descriptors[0].key).unwrap();
    assert!(matches!(directory.claim(descriptors[0].key),Err(aluminos_block::Error::Busy)));
    assert!(!directory.list()[0].available);
    services[0].close();assert!(directory.withdraw(owners[0]));assert!(!directory.withdraw(owners[0]));
    assert_eq!(first.try_read(0,1),Err(aluminos_block::Error::Device));
    assert!(matches!(directory.claim(descriptors[0].key),Err(aluminos_block::Error::Device)));
    assert_eq!(directory.list().len(),3);
    let mut other=directory.claim(descriptors[3].key).unwrap();other.try_read(0,1).unwrap();
    assert_eq!(services[1].poll(&mut controllers[1]),1);assert!(other.poll().unwrap().is_some());
    for c in &mut controllers {c.shutdown().unwrap();}
}

#[test]fn independent_directory_consumer_uses_request_and_completion_notifications() {
    use aluminos_usb::{storage_directory::Directory,storage_service::{Storage,Notify}};
    use aluminos_block::{BlockDevice,Completion};
    use std::sync::{Arc,Mutex,Condvar};
    struct Signals {requests:Mutex<usize>,request:Condvar,epoch:Mutex<u64>,completion:Condvar,owner:std::thread::ThreadId}
    impl Notify for Signals {
        fn request(&self){assert_ne!(std::thread::current().id(),self.owner);*self.requests.lock().unwrap()+=1;self.request.notify_one();}
        fn completion(&self){assert_eq!(std::thread::current().id(),self.owner);*self.epoch.lock().unwrap()+=1;self.completion.notify_all();}
    }
    fn complete(c:&mut aluminos_usb::storage_service::Client,s:&Signals)->Completion {
        loop {
            let observed=s.epoch.lock().unwrap();
            if let Some(result)=c.poll().unwrap(){return result;}
            if c.prepare_wait().unwrap(){drop(observed);continue;}
            let (epoch,timeout)=s.completion.wait_timeout(observed,std::time::Duration::from_secs(5)).unwrap();
            drop(epoch);assert!(!timeout.timed_out(),"completion wake missing");
        }
    }
    let directory=Directory::new();let owner=directory.register().unwrap();
    let mut model=Model::new();model.storage=true;let mut c=Controller::initialize(model).unwrap();
    let mut service=Storage::default();service.refresh(&mut c).unwrap();
    let signals=Arc::new(Signals{requests:Mutex::new(0),request:Condvar::new(),epoch:Mutex::new(0),completion:Condvar::new(),owner:std::thread::current().id()});
    for (id,lun,mut client) in service.take_clients(){client.set_notifier(signals.clone()).unwrap();directory.publish(owner,id,lun,client).unwrap();}
    let key=directory.list()[0].key;
    std::thread::scope(|scope| {
        let consumer=scope.spawn(|| {
            let mut client=directory.claim(key).unwrap();
            for cycle in 0..32u8 {
                client.try_write(32,&[cycle;512]).unwrap();
                assert!(matches!(complete(&mut client,&signals),Completion::Write{sector:32,sectors:1}));
                client.try_flush().unwrap();assert_eq!(complete(&mut client,&signals),Completion::Flush);
                client.try_read(32,1).unwrap();
                let Completion::Read{sector:32,data}=complete(&mut client,&signals) else{panic!("read completion")};
                assert_eq!(&*data,&[cycle;512]);
            }
        });
        for handled in 0..96 {
            let requests=signals.requests.lock().unwrap();
            let (requests,timeout)=signals.request.wait_timeout_while(requests,std::time::Duration::from_secs(5),|n|*n<=handled).unwrap();
            assert!(!timeout.timed_out(),"request wake missing");drop(requests);
            assert_eq!(service.poll(&mut c),1);
        }
        consumer.join().unwrap();
    });
    assert_eq!(*signals.requests.lock().unwrap(),96);service.close();directory.withdraw(owner);c.shutdown().unwrap();
}

#[test]fn async_bulk_pending_does_not_spin_copy_early_or_accept_stale_receipts(){
    let mut model=Model::new();model.storage=true;let mut c=Controller::initialize(model).unwrap();let disk=c.storage_devices()[0];
    let mut previous=None;let mut seen=std::collections::HashSet::new();let mut reused=false;
    for _ in 0..600 {
        c.bus_mut().bulk_code=0;
        let token=c.submit_bulk_in(disk.id,0x81,512).unwrap();
        let address=c.bus_mut().last_bulk;reused |= !seen.insert(address);
        let before=c.bus_mut().now.get();let mut bytes=[0xa5;512];
        assert_eq!(c.poll_bulk(token,&mut bytes),Ok(None));assert_eq!(bytes,[0xa5;512]);
        assert!(c.bus_mut().now.get()-before<50_000_000,"pending poll spun until timeout");
        assert!(c.bulk_deadline(token).unwrap()>c.bus_mut().now.get());
        assert_eq!(c.poll_bulk(token,&mut[0;511]),Err(Error::Bounds));
        assert_eq!(c.submit_bulk_in(disk.id,0x81,8),Err(Error::Busy));
        if let Some(old)=previous {
            assert_ne!(old,token);assert_eq!(c.poll_bulk(old,&mut bytes),Err(Error::Bounds));
            assert_eq!(c.cancel_bulk(old),Err(Error::Bounds));
        }
        c.bus_mut().emit(Trb::new(32,address,1<<24,(1<<24)|(3<<16)));
        c.poll(256,&mut Sink).unwrap();assert!(c.prepare_wait().unwrap());
        assert_eq!(c.poll_bulk(token,&mut bytes).unwrap().unwrap().bytes,512);
        assert!(!c.prepare_wait().unwrap());
        assert_eq!(bytes,core::array::from_fn(|i|(i%251) as u8));
        assert_eq!(c.poll_bulk(token,&mut bytes),Err(Error::Bounds));previous=Some(token);
    }
    assert!(reused);c.shutdown().unwrap();
}
#[test]
fn stop_after_td_completion_accepts_ring_dequeue_then_fences_dma() {
    let mut model = Model::new();
    model.storage = true;
    model.late_bulk = true;
    model.stop_at_next = true;
    let mut controller = Controller::initialize(model).unwrap();
    let disk = controller.storage_devices()[0];
    let token = controller.submit_bulk_in(disk.id, 0x81, 512).unwrap();
    controller.cancel_bulk(token).unwrap();
    assert_eq!(controller.bus_mut().resets, [(15, 3), (16, 3)]);
    assert_eq!(controller.poll_bulk(token, &mut [0; 512]), Err(Error::Bounds));
}

#[test]fn async_bulk_cancel_fences_owned_dma_before_reusing_ring(){
    for incoming in [false,true] {for completed in [false,true] {for late in [false,true] {
        let mut model=Model::new();model.storage=true;let mut c=Controller::initialize(model).unwrap();let disk=c.storage_devices()[0];
        c.bus_mut().bulk_code=u8::from(completed);c.bus_mut().late_bulk=late;
        let token=if incoming{c.submit_bulk_in(disk.id,0x81,512).unwrap()}else{c.submit_bulk_out(disk.id,2,&[0xa5;512]).unwrap()};
        c.cancel_bulk(token).unwrap();assert_eq!(c.poll_bulk(token,&mut[0xa5;512]),Err(Error::Bounds));
        let ep=if incoming{3}else{4};assert_eq!(c.bus_mut().resets,[(15,ep),(16,ep)]);
        c.bus_mut().bulk_code=1;c.bus_mut().late_bulk=false;
        let fresh=c.submit_bulk_in(disk.id,0x81,512).unwrap();assert_ne!(fresh,token);
        assert_eq!(c.poll_bulk(fresh,&mut[0;512]).unwrap().unwrap().bytes,512);c.shutdown().unwrap();
    }}}
}
#[test]fn async_bulk_external_topology_poll_and_shutdown_retire_pending_receipts(){
    for shutdown in [false,true] {
        let mut model=Model::new();model.storage=true;let mut c=Controller::initialize(model).unwrap();let disk=c.storage_devices()[0];
        c.bus_mut().bulk_code=0;
        let token=c.submit_bulk_in(disk.id,0x81,512).unwrap();
        if shutdown {c.shutdown().unwrap();}else{
            c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().late_bulk=true;
            c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
            assert_eq!(c.bus_mut().disabled,1);
            // Reuse the slot before collecting the old disconnected receipt.
            c.bus_mut().late_bulk=false;c.bus_mut().bulk_code=1;
            c.bus_mut().regs[0x440/4]=(1<<17)|(1<<10)|3;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
            assert_ne!(c.storage_devices()[0].id,disk.id);
        }
        let mut data=[0xa5;512];assert_eq!(c.poll_bulk(token,&mut data),Err(Error::Disconnected));assert_eq!(data,[0xa5;512]);
        assert_eq!(c.cancel_bulk(token),Err(Error::Bounds));
        if !shutdown {
            let fresh=c.submit_bulk_in(c.storage_devices()[0].id,0x81,512).unwrap();
            assert_eq!(c.poll_bulk(fresh,&mut data).unwrap().unwrap().bytes,512);c.shutdown().unwrap();
        }
    }
}

#[test]fn async_bulk_tokens_cannot_complete_or_cancel_another_controller(){
    let mut first=Model::new();first.storage=true;let mut a=Controller::initialize(first).unwrap();
    let mut second=Model::new();second.storage=true;let mut b=Controller::initialize(second).unwrap();
    let left=a.storage_devices()[0].id;let right=b.storage_devices()[0].id;
    assert_eq!(left,right); // DeviceId remains local to its directory owner.
    let ta=a.submit_bulk_in(left,0x81,512).unwrap();let tb=b.submit_bulk_in(right,0x81,512).unwrap();
    assert_ne!(ta,tb);let mut bytes=[0xa5;512];
    assert_eq!(a.poll_bulk(tb,&mut bytes),Err(Error::Bounds));assert_eq!(b.cancel_bulk(ta),Err(Error::Bounds));
    assert_eq!(bytes,[0xa5;512]);
    assert_eq!(a.poll_bulk(ta,&mut bytes).unwrap().unwrap().bytes,512);
    assert_eq!(b.poll_bulk(tb,&mut bytes).unwrap().unwrap().bytes,512);
    a.shutdown().unwrap();b.shutdown().unwrap();
}

#[test]fn async_storage_parks_with_queued_luns_and_preserves_4096_byte_neighbours(){
    use aluminos_usb::storage_service::Storage;
    use aluminos_block::{BlockDevice,Completion};
    let mut model=Model::new();model.storage=true;model.block_bytes=4096;
    for (i,b) in model.disk_data.iter_mut().enumerate(){*b=(i%251) as u8;}
    let before=model.disk_data.clone();let mut c=Controller::initialize(model).unwrap();
    let mut storage=Storage::default();storage.refresh(&mut c).unwrap();let mut clients=storage.take_clients();
    clients[0].2.try_write(7,&[0xa5;4096]).unwrap();clients[1].2.try_read(0,1).unwrap();
    c.bus_mut().bulk_code=0;assert_eq!(storage.advance(&mut c),1);assert!(!storage.ready());
    let before_poll=c.bus_mut().now.get();assert_eq!(storage.advance(&mut c),0);
    assert!(c.bus_mut().now.get()-before_poll<50_000_000);assert!(!storage.ready());
    assert!(clients[0].2.poll().unwrap().is_none());assert!(clients[1].2.poll().unwrap().is_none());
    let address=c.bus_mut().last_bulk;c.bus_mut().bulk_code=1;
    c.bus_mut().emit(Trb::new(32,address,1<<24,(1<<24)|(4<<16)));
    let mut result=None;
    for _ in 0..80 {storage.advance(&mut c);if let Some(r)=clients[0].2.poll().unwrap(){result=Some(r);break;}}
    assert_eq!(result,Some(Completion::Write{sector:7,sectors:8}));
    let actual=&c.bus_mut().disk_data;
    assert_eq!(&actual[..7*512],&before[..7*512]);assert_eq!(&actual[7*512..15*512],&[0xa5;4096]);assert_eq!(&actual[15*512..],&before[15*512..]);
    assert!(storage.ready());
    let mut second=None;
    for _ in 0..32 {storage.advance(&mut c);if let Some(r)=clients[1].2.poll().unwrap(){second=Some(r);break;}}
    assert_eq!(second,Some(Completion::Read{sector:0,data:before[65536..65536+512].to_vec().into()}));
    clients[0].2.try_read(7,8).unwrap();let mut result=None;
    for _ in 0..80 {storage.advance(&mut c);if let Some(r)=clients[0].2.poll().unwrap(){result=Some(r);break;}}
    assert_eq!(result,Some(Completion::Read{sector:7,data:vec![0xa5;4096].into()}));
    clients[0].2.try_flush().unwrap();let mut result=None;
    for _ in 0..16 {storage.advance(&mut c);if let Some(r)=clients[0].2.poll().unwrap(){result=Some(r);break;}}
    assert_eq!(result,Some(Completion::Flush));c.shutdown().unwrap();storage.close();
}
#[test]fn async_storage_removal_or_halt_closes_waiters_and_clears_retired_transfer(){
    use aluminos_usb::storage_service::Storage;use aluminos_block::BlockDevice;
    for halt in [false,true] {
        let mut model=Model::new();model.storage=true;let mut c=Controller::initialize(model).unwrap();
        let mut storage=Storage::default();storage.refresh(&mut c).unwrap();let mut old=storage.take_clients();
        c.bus_mut().bulk_code=0;old[0].2.try_read(0,1).unwrap();old[1].2.try_flush().unwrap();storage.advance(&mut c);
        if halt {c.shutdown().unwrap();storage.close();}else{
            c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();storage.refresh(&mut c).unwrap();
        }
        for index in [0,1]{assert_eq!(old[index].2.poll(),Err(aluminos_block::Error::Device));}
        if !halt {
            c.bus_mut().bulk_code=1;c.bus_mut().regs[0x440/4]=(1<<17)|(1<<10)|3;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();storage.refresh(&mut c).unwrap();
            let mut fresh=storage.take_clients();assert_ne!(old[0].0,fresh[0].0);fresh[0].2.try_read(0,1).unwrap();
            let mut done=false;for _ in 0..16{storage.advance(&mut c);if fresh[0].2.poll().unwrap().is_some(){done=true;break;}}assert!(done);
            c.shutdown().unwrap();storage.close();
        }
    }
}
#[test]fn async_storage_uses_one_progress_deadline_then_timeout_and_recovers(){
    use aluminos_usb::storage_service::Storage;use aluminos_block::BlockDevice;
    let mut model=Model::new();model.storage=true;let mut c=Controller::initialize(model).unwrap();
    let mut storage=Storage::default();storage.refresh(&mut c).unwrap();let mut clients=storage.take_clients();
    c.bus_mut().bulk_code=0;clients[0].2.try_write(7,&[0xa5;512]).unwrap();storage.advance(&mut c);
    let progress=storage.deadline(&mut c).unwrap().unwrap();c.bus_mut().now.set(progress+1);
    assert_eq!(storage.advance(&mut c),0);let timeout=storage.deadline(&mut c).unwrap().unwrap();assert!(timeout>progress);
    c.bus_mut().now.set(timeout+1);assert_eq!(storage.advance(&mut c),1);
    assert_eq!(clients[0].2.poll(),Err(aluminos_block::Error::Timeout));assert_eq!(storage.deadline(&mut c),Ok(None));
    assert!(c.bus_mut().disk_data.iter().all(|b|*b==0));
    c.bus_mut().bulk_code=1;clients[0].2.try_read(0,1).unwrap();let mut done=false;
    for _ in 0..16 {storage.advance(&mut c);if clients[0].2.poll().unwrap().is_some(){done=true;break;}}
    assert!(done);c.shutdown().unwrap();storage.close();
}

#[test]fn concurrent_bulk_endpoints_keep_payloads_and_receipts_independent(){
    use aluminos_usb::bot::Transport;
    let mut model=Model::new();model.storage=true;model.bulk_code=0;
    let mut c=Controller::initialize(model).unwrap();let id=c.storage_devices()[0].id;
    for cycle in 0..600 {
        let input=c.submit_bulk_in(id,0x81,512).unwrap();let input_address=c.bus_mut().last_bulk;
        let output=c.submit_bulk_out(id,2,&[0xa5;512]).unwrap();let output_address=c.bus_mut().last_bulk;
        assert_eq!(c.submit_bulk_in(id,0x81,1),Err(Error::Busy));
        assert_eq!(c.submit_bulk_out(id,2,&[0]),Err(Error::Busy));
        assert_eq!(c.storage_transport(id).unwrap().clear_halt(0x81),Err(Error::Busy));
        let mut bytes=[0xcc;512];assert_eq!(c.poll_bulk(input,&mut bytes),Ok(None));assert_eq!(bytes,[0xcc;512]);
        let events=[Trb::new(32,input_address,1<<24,(1<<24)|(3<<16)),Trb::new(32,output_address,1<<24,(1<<24)|(4<<16))];
        for i in if cycle%2==0{[0,1]}else{[1,0]}{c.bus_mut().emit(events[i]);}
        assert_eq!(c.poll_bulk(output,&mut[]).unwrap().unwrap().bytes,512);
        assert!(c.prepare_wait().unwrap());
        assert_eq!(c.poll_bulk(input,&mut bytes).unwrap().unwrap().bytes,512);
        assert_eq!(bytes,core::array::from_fn(|i|(i%251) as u8));
        assert!(!c.prepare_wait().unwrap());
        assert_eq!(c.cancel_bulk(output),Err(Error::Bounds));
    }
    c.shutdown().unwrap();
}

#[test]
fn storage_write_can_finish_after_a_two_second_media_stall() {
    let mut model=Model::new();
    model.storage=true;
    model.bulk_code=0;
    let mut c=Controller::initialize(model).unwrap();
    let id=c.storage_devices()[0].id;
    let token=c.submit_bulk_out(id,2,&[0xa5;512]).unwrap();
    let address=c.bus_mut().last_bulk;
    let later=c.bus_mut().now.get()+2_000_000_000;
    c.bus_mut().now.set(later);
    assert_eq!(c.poll_bulk(token,&mut[]),Ok(None));
    c.bus_mut().emit(Trb::new(32,address,1<<24,(1<<24)|(4<<16)));
    assert_eq!(c.poll_bulk(token,&mut[]).unwrap().unwrap().bytes,512);
    c.shutdown().unwrap();
}

#[test]fn concurrent_bulk_cancel_timeout_and_removal_preserve_other_receipts(){
    for mode in ["cancel","timeout","remove","halt"] {
        let mut model=Model::new();model.storage=true;model.bulk_code=0;
        let mut c=Controller::initialize(model).unwrap();let id=c.storage_devices()[0].id;
        let input=c.submit_bulk_in(id,0x81,512).unwrap();let address=c.bus_mut().last_bulk;
        let output=c.submit_bulk_out(id,2,&[0xa5;512]).unwrap();
        if matches!(mode,"cancel"|"timeout") {
            // An unrelated completion may arrive during the endpoint fence.
            c.bus_mut().emit(Trb::new(32,address,1<<24,(1<<24)|(3<<16)));
            if mode=="cancel" {c.cancel_bulk(output).unwrap();}else{
                let deadline=c.bulk_deadline(output).unwrap();c.bus_mut().now.set(deadline+1);
                assert_eq!(c.poll_bulk(output,&mut[]),Err(Error::Timeout));
            }
            let mut bytes=[0;512];assert_eq!(c.poll_bulk(input,&mut bytes).unwrap().unwrap().bytes,512);
            assert_eq!(bytes,core::array::from_fn(|i|(i%251) as u8));
            assert_eq!(c.cancel_bulk(output),Err(Error::Bounds));
            c.shutdown().unwrap();
        }else{
            if mode=="halt"{c.shutdown().unwrap();}else{
                c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
            }
            let mut bytes=[0xcc;512];assert_eq!(c.poll_bulk(input,&mut bytes),Err(Error::Disconnected));assert_eq!(bytes,[0xcc;512]);
            c.cancel_bulk(output).unwrap();assert_eq!(c.cancel_bulk(output),Err(Error::Bounds));
            if mode!="halt"{c.shutdown().unwrap();}
        }
    }
}

#[test]fn dropping_client_cancels_active_request_and_preserves_other_lun_progress(){
    use aluminos_usb::storage_service::Storage;use aluminos_block::{BlockDevice,Completion};
    for submitted in [false,true] {
        let mut model=Model::new();model.storage=true;
        let mut c=Controller::initialize(model).unwrap();let mut storage=Storage::default();storage.refresh(&mut c).unwrap();
        let mut clients=storage.take_clients();let (_,_,mut abandoned)=clients.remove(0);
        abandoned.try_read(0,1).unwrap();clients[0].2.try_read(0,1).unwrap();
        c.bus_mut().bulk_code=0;
        if submitted {assert_eq!(storage.advance(&mut c),1);assert!(!storage.ready());}
        let before=c.bus_mut().resets.len();drop(abandoned);
        assert!(storage.ready());c.bus_mut().bulk_code=1;
        if submitted {
            assert_eq!(storage.advance(&mut c),1);
            assert_eq!(&c.bus_mut().resets[before..],&[(15,4),(16,4)]);
        }
        let mut result=None;
        for _ in 0..32 {storage.advance(&mut c);if let Some(r)=clients[0].2.poll().unwrap(){result=Some(r);break;}}
        assert_eq!(result,Some(Completion::Read{sector:0,data:vec![0;512].into()}));
        assert!(!storage.ready());c.shutdown().unwrap();storage.close();
    }
}

#[test]fn abandoned_bot_stages_are_fenced_without_replay_and_failed_fences_block_admission(){
    use aluminos_usb::storage_service::Storage;use aluminos_block::BlockDevice;
    for writing in [false,true] {for phase in 0..3 {for failed in [false,true] {
        let mut model=Model::new();model.storage=true;
        let mut c=Controller::initialize(model).unwrap();let mut storage=Storage::default();storage.refresh(&mut c).unwrap();
        let mut clients=storage.take_clients();let (_,_,mut abandoned)=clients.remove(0);
        if writing{abandoned.try_write(8,&[0xa5;512]).unwrap();}else{abandoned.try_read(8,1).unwrap();}
        clients[0].2.try_read(0,1).unwrap();
        for step in 0..=phase {c.bus_mut().bulk_code=if step==phase{0}else{1};storage.advance(&mut c);}
        let writes=c.bus_mut().bulk_writes.len();let image=c.bus_mut().disk_data.clone();
        drop(abandoned);assert!(storage.ready());
        c.bus_mut().bulk_code=1;if failed{c.bus_mut().fail_command=Some(15);}
        storage.advance(&mut c);
        assert_eq!(c.bus_mut().bulk_writes.len(),writes,"abandoned command replayed");
        assert_eq!(c.bus_mut().disk_data,image,"cancellation changed data");
        if failed {
            for _ in 0..3 {storage.advance(&mut c);}
            assert!(clients[0].2.poll().unwrap().is_none());
            assert_eq!(c.bus_mut().bulk_writes.len(),writes);
        }else{
            let mut done=false;for _ in 0..32 {storage.advance(&mut c);if clients[0].2.poll().unwrap().is_some(){done=true;break;}}
            assert!(done,"other LUN blocked after cancellation");
        }
        c.bus_mut().fail_command=None;c.shutdown().unwrap();storage.close();
    }}}
}

#[test]fn uas_high_speed_configures_four_independent_bulk_pipes(){
    let mut model=Model::new();model.uas=true;model.regs[0x440/4]=(3<<10)|3;
    let mut c=Controller::initialize(model).unwrap();assert!(c.storage_devices().is_empty());
    let device=c.uas_devices()[0];let id=device.id;
    assert_eq!([device.interface.command.address,device.interface.status.address,device.interface.input.address,device.interface.output.address],[5,0x86,0x87,8]);
    assert_eq!(c.bus_mut().read_word(0xd000).unwrap()>>27,16);
    for ep in [10,13,15,16] {let word=c.bus_mut().read_word(0xd000+ep*32+4).unwrap();assert_eq!(word>>16,512);assert_eq!((word>>3)&7,if ep&1!=0{6}else{2});}
    for _ in 0..300 {
        c.bus_mut().bulk_code=0;
        let tokens=[c.submit_bulk_out(id,5,&[0xa1;32]).unwrap(),c.submit_bulk_in(id,0x86,34).unwrap(),c.submit_bulk_in(id,0x87,512).unwrap(),c.submit_bulk_out(id,8,&[0xa4;512]).unwrap()];
        assert_eq!(c.submit_bulk_in(id,0x86,4),Err(Error::Busy));
        assert_eq!(c.submit_bulk_in(id,5,4),Err(Error::Bounds));
        // Cancel one OUT pipe while both IN buffers and the other OUT remain owned.
        c.cancel_bulk(tokens[3]).unwrap();
        for (token,ep) in [(tokens[2],15),(tokens[0],10),(tokens[1],13)] {
            // The currently published TRB lies immediately before this model's
            // consumer position, except at the Link TRB wrap.
            let next=c.bus_mut().uas_rings[ep];let at=next-16;
            c.bus_mut().emit(Trb::new(32,at,1<<24,(1<<24)|((ep as u32)<<16)));
            let mut bytes=vec![0xcc;if ep==15{512}else if ep==13{34}else{0}];
            assert!(c.poll_bulk(token,&mut bytes).unwrap().is_some());
            assert!(bytes.iter().all(|b|*b==ep as u8));
        }
        assert!(!c.prepare_wait().unwrap());
    }
    c.shutdown().unwrap();
}

#[test]fn uas_recovery_does_not_clear_feature_on_nonhalted_pipes(){
    let mut c=stream_controller();let id=c.uas_devices()[0].id;
    let before=c.bus_mut().requests.len();
    for ep in [5,0x86,0x87,8]{aluminos_usb::uas::Transport::clear_halt(&mut c.storage_transport(id).unwrap(),ep).unwrap();}
    assert_eq!(c.bus_mut().requests.len(),before);
    c.bus_mut().bulk_code=0;let k=c.submit_bulk_in_stream(id,0x87,1,512).unwrap();c.cancel_bulk(k).unwrap();
    aluminos_usb::uas::Transport::clear_halt(&mut c.storage_transport(id).unwrap(),0x87).unwrap();
    assert_eq!(c.bus_mut().requests.len(),before);
    c.bus_mut().bulk_code=6;let k=c.submit_bulk_in_stream(id,0x87,1,512).unwrap();assert!(c.poll_bulk(k,&mut[0;512]).unwrap().unwrap().stalled);
    aluminos_usb::uas::Transport::clear_halt(&mut c.storage_transport(id).unwrap(),0x87).unwrap();
    assert_eq!(c.bus_mut().requests.last().unwrap().0,[2,1,0,0,0x87,0,0,0]);
}
fn stream_controller()->Controller<Model>{
    let mut model=Model::new();model.uas=true;model.super_speed=true;model.regs[0x440/4]=(4<<10)|3;model.regs[0x10/4]=1|(7<<12);
    Controller::initialize(model).unwrap()
}
#[test]fn superspeed_streams_have_private_rings_payloads_and_out_of_order_receipts(){
    let mut c=stream_controller();let disk=c.uas_devices()[0];
    assert_eq!(disk.interface.mode,aluminos_usb::uas::Mode::SuperSpeed{streams:16});
    let id=disk.id;c.bus_mut().bulk_code=0;
    assert_eq!(c.submit_bulk_in(id,0x87,512),Err(Error::Bounds));
    assert_eq!(c.submit_bulk_in_stream(id,0x87,17,512),Err(Error::Bounds));
    assert_eq!(c.submit_bulk_out_stream(id,5,1,&[1]),Err(Error::Bounds));
    for _ in 0..300 {
        let mut tokens=Vec::new();
        for stream in 1..=16 {
            let token=c.submit_bulk_in_stream(id,0x87,stream,512).unwrap();let address=c.bus_mut().last_bulk;
            tokens.push((stream,token,address));
            assert_eq!(c.submit_bulk_in_stream(id,0x87,stream,1),Err(Error::Busy));
        }
        for &(stream,token,address) in tokens.iter().rev() {
            c.bus_mut().emit(Trb::new(32,address,1<<24,(1<<24)|(15<<16)));
            let mut bytes=[0;512];assert_eq!(c.poll_bulk(token,&mut bytes).unwrap().unwrap().bytes,512);
            assert_eq!(bytes,[15+stream as u8;512]);
        }
        assert!(!c.prepare_wait().unwrap());
    }
    c.shutdown().unwrap();
}
#[test]fn stream_endpoint_cancellation_fences_peers_and_preserves_other_endpoints(){
    for timeout in [false,true] {
        let mut c=stream_controller();let id=c.uas_devices()[0].id;c.bus_mut().bulk_code=0;
        let first=c.submit_bulk_in_stream(id,0x87,1,512).unwrap();
        let peer=c.submit_bulk_in_stream(id,0x87,16,512).unwrap();let peer_address=c.bus_mut().last_bulk;
        let other=c.submit_bulk_in_stream(id,0x86,1,34).unwrap();let other_address=c.bus_mut().last_bulk;
        c.bus_mut().emit(Trb::new(32,other_address,1<<24,(1<<24)|(13<<16)));
        if timeout {let deadline=c.bulk_deadline(first).unwrap();c.bus_mut().now.set(deadline+1);assert_eq!(c.poll_bulk(first,&mut[0;512]),Err(Error::Timeout));}else{c.cancel_bulk(first).unwrap();}
        assert_eq!(c.bus_mut().stream_resets,[(15,1),(15,16)]);
        assert_eq!(c.submit_bulk_in_stream(id,0x87,16,512),Err(Error::Busy));
        // Retired stream events cannot turn a cancelled receipt into success.
        c.bus_mut().emit(Trb::new(32,peer_address,26<<24,(1<<24)|(15<<16)));
        c.poll(256,&mut Sink).unwrap();let mut bytes=[0xcc;512];
        assert_eq!(c.poll_bulk(peer,&mut bytes),Err(Error::Cancelled));assert_eq!(bytes,[0xcc;512]);
        let mut bytes=[0;34];assert!(c.poll_bulk(other,&mut bytes).unwrap().is_some());assert_eq!(bytes,[14;34]);
        c.bus_mut().bulk_code=1;let next=c.submit_bulk_in_stream(id,0x87,16,512).unwrap();assert!(c.poll_bulk(next,&mut[0;512]).unwrap().is_some());
        c.shutdown().unwrap();
    }
}

#[test]fn stream_capabilities_halt_and_removal_are_bounded(){
    use aluminos_usb::bot::Transport;
    for capability in 0..=4 {
        let mut model=Model::new();model.uas=true;model.super_speed=true;model.regs[0x440/4]=(4<<10)|3;model.regs[0x10/4]=1|(capability<<12);
        let initialized=Controller::initialize(model);
        if capability==0{assert!(matches!(initialized,Err(Error::Unsupported)));continue;}
        let mut c=initialized.unwrap();let device=c.uas_devices()[0];let count=((2u16<<capability)-1).min(16);
        assert_eq!(device.interface.mode,aluminos_usb::uas::Mode::SuperSpeed{streams:count});
        c.bus_mut().bulk_code=6;let t=c.submit_bulk_in_stream(device.id,0x87,count,32).unwrap();assert!(c.poll_bulk(t,&mut[0;32]).unwrap().unwrap().stalled);
        assert_eq!(c.submit_bulk_in_stream(device.id,0x87,1,32),Err(Error::Busy));
        c.storage_transport(device.id).unwrap().clear_halt(0x87).unwrap();
        assert_eq!(c.bus_mut().stream_resets,(1..=count).map(|s|(15,s)).collect::<Vec<_>>());
        c.bus_mut().bulk_code=0;let mut tokens=Vec::new();
        for stream in 1..=count{tokens.push(c.submit_bulk_in_stream(device.id,0x87,stream,32).unwrap());}
        c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
        for t in tokens {let mut bytes=[0xcc;32];assert_eq!(c.poll_bulk(t,&mut bytes),Err(Error::Disconnected));assert_eq!(bytes,[0xcc;32]);}
        c.shutdown().unwrap();
    }
}
#[test]fn failed_stream_endpoint_fence_retains_all_requests_and_blocks_reuse(){
    for command in [15,16] {
        let mut c=stream_controller();let id=c.uas_devices()[0].id;c.bus_mut().bulk_code=0;
        let first=c.submit_bulk_out_stream(id,8,1,&[1;512]).unwrap();
        let peer=c.submit_bulk_out_stream(id,8,2,&[2;512]).unwrap();
        c.bus_mut().fail_command=Some(command);assert!(c.cancel_bulk(first).is_err());
        assert!(c.bulk_deadline(first).is_ok());assert!(c.bulk_deadline(peer).is_ok());
        assert_eq!(c.submit_bulk_out_stream(id,8,1,&[3]),Err(Error::Controller));
        c.bus_mut().fail_command=None;c.shutdown().unwrap();
        c.cancel_bulk(first).unwrap();c.cancel_bulk(peer).unwrap();
    }
}

#[test]fn ethernet_configures_data_and_notification_without_storage_admission(){
    for cdc in [false,true]{
        let mut model=Model::new();model.network=Some(cdc);
        let mut c=Controller::initialize(model).unwrap();
        assert!(c.storage_devices().is_empty());assert!(c.uas_devices().is_empty());
        let devices=c.ethernet_devices();assert_eq!(devices.len(),1);let device=devices[0];
        assert_eq!(device.interface.alternate,u8::from(cdc));
        let requests=&c.bus_mut().requests;
        assert!(requests.iter().any(|(p,_)|*p==[0,9,if cdc{1}else{2},0,0,0,0,0]));
        assert_eq!(requests.iter().filter(|(p,_)|*p==[1,11,1,0,7,0,0,0]).count(),usize::from(cdc));
        for (ep,kind,packet) in [(11,7,16),(12,2,64),(13,6,64)] {
            let at=0xd000+ep*32;let word=c.bus_mut().read_word(at+4).unwrap();
            assert_eq!((word>>3)&7,kind);assert_eq!(word>>16,packet);
            if ep==11 {assert_eq!((c.bus_mut().read_word(at).unwrap()>>16)&255,6);assert_eq!(c.bus_mut().read_word(at+16).unwrap()>>16,16);}
        }
        for (ep,n) in [(0x85,16),(0x86,1514)] {
            let token=c.submit_ethernet_receive(device.id,ep,n).unwrap();let mut bytes=vec![0;n];
            assert_eq!(c.bulk_deadline(token),Ok(u64::MAX));
            assert_eq!(c.poll_bulk(token,&mut bytes).unwrap().unwrap().bytes,if cdc && ep==0x85{8}else{n});
            if cdc && ep==0x85{assert_eq!(&bytes[..8],&[0xa1,0,1,0,7,0,0,0]);}else{assert!(bytes.iter().all(|b|*b==(ep&15)*2+1));}
        }
        let token=c.submit_bulk_out(device.id,6,&[0x5a;64]).unwrap();assert_eq!(c.poll_bulk(token,&mut[]).unwrap().unwrap().bytes,64);
        let zlp=c.submit_bulk_out(device.id,6,&[]).unwrap();assert_eq!(c.poll_bulk(zlp,&mut[]).unwrap().unwrap().bytes,0);
        assert_eq!(c.bus_mut().bulk_writes,vec![vec![0x5a;64],vec![]]);c.shutdown().unwrap();
    }
}
#[test]fn ethernet_idle_receive_survives_time_but_not_cancel_removal_or_shutdown(){
    for action in ["cancel","remove","shutdown"] {
        let mut model=Model::new();model.network=Some(false);model.bulk_code=0;
        let mut c=Controller::initialize(model).unwrap();let id=c.ethernet_devices()[0].id;
        assert_eq!(c.submit_ethernet_receive(id,6,64),Err(Error::Bounds));
        assert_eq!(c.submit_ethernet_receive(id,0x85,17),Err(Error::Bounds));
        assert_eq!(c.submit_ethernet_receive(id,0x86,0),Err(Error::Bounds));
        let rx=c.submit_ethernet_receive(id,0x86,1514).unwrap();
        let notice=c.submit_ethernet_receive(id,0x85,16).unwrap();
        let tx=c.submit_bulk_out(id,6,&[0x5a;64]).unwrap();
        c.bus_mut().now.set(60_000_000_000);
        assert_eq!(c.poll_bulk(rx,&mut[0;1514]),Ok(None));assert_eq!(c.poll_bulk(notice,&mut[0;16]),Ok(None));
        assert_eq!(c.poll_bulk(tx,&mut[]),Err(Error::Timeout));
        if action=="cancel" {c.cancel_bulk(rx).unwrap();c.cancel_bulk(notice).unwrap();assert_eq!(c.poll_bulk(rx,&mut[0;1514]),Err(Error::Bounds));c.shutdown().unwrap();}
        else if action=="remove" {
            c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
            assert!(c.ethernet_devices().is_empty());assert_eq!(c.poll_bulk(rx,&mut[0;1514]),Err(Error::Disconnected));assert_eq!(c.poll_bulk(notice,&mut[0;16]),Err(Error::Disconnected));c.shutdown().unwrap();
        }else{c.shutdown().unwrap();c.cancel_bulk(rx).unwrap();c.cancel_bulk(notice).unwrap();}
    }
}

#[test]fn ethernet_frame_transmitter_uses_actual_bulk_adapter_and_zlp(){
    use aluminos_usb::ethernet::{rndis,transmit::Transmit};use aluminos_net::FrameRef;
    for cdc in [false,true]{for n in [20,64,128,1514]{
        let mut model=Model::new();model.network=Some(cdc);let mut c=Controller::initialize(model).unwrap();let device=c.ethernet_devices()[0];
        let bytes=vec![0x42;n];let frame=FrameRef::new(&bytes).unwrap();
        let mut tx=Transmit::start(&mut c.storage_transport(device.id).unwrap(),device.interface,frame).unwrap();
        let zlp=cdc && n%64==0;
        assert_eq!(tx.advance(&mut c.storage_transport(device.id).unwrap()),Ok(!zlp));
        if zlp{assert_eq!(tx.advance(&mut c.storage_transport(device.id).unwrap()),Ok(true));}
        let mut expected=vec![if cdc{bytes.clone()}else{rndis::encode(frame)}];if zlp{expected.push(vec![]);}
        assert_eq!(c.bus_mut().bulk_writes,expected);c.shutdown().unwrap();
    }}
}
#[test]fn ethernet_transmitter_timeout_fences_actual_endpoint_without_replaying_frame(){
    use aluminos_usb::ethernet::transmit::Transmit;use aluminos_net::FrameRef;
    for terminator in [false,true]{
        let mut model=Model::new();model.network=Some(true);if !terminator{model.bulk_code=0;}
        let mut c=Controller::initialize(model).unwrap();let device=c.ethernet_devices()[0];
        let mut tx=Transmit::start(&mut c.storage_transport(device.id).unwrap(),device.interface,FrameRef::new(&[0x42;64]).unwrap()).unwrap();
        if terminator{c.bus_mut().bulk_code=0;assert_eq!(tx.advance(&mut c.storage_transport(device.id).unwrap()),Ok(false));}
        c.bus_mut().now.set(10_000_000_000);
        assert_eq!(tx.advance(&mut c.storage_transport(device.id).unwrap()),Err(Error::Timeout));
        tx.cancel(&mut c.storage_transport(device.id).unwrap()).unwrap();
        assert!(c.bus_mut().resets.contains(&(15,12)));assert!(c.bus_mut().resets.contains(&(16,12)));
        assert_eq!(c.bus_mut().bulk_writes.len(),if terminator{2}else{1});c.shutdown().unwrap();
    }
}

#[test]fn ethernet_receive_adapter_preserves_backpressure_and_acquires_only_actual_bytes(){
    use aluminos_usb::ethernet::receive::Receive;use aluminos_net::{FrameRef,FrameSink};
    struct Frames{ready:bool,bytes:Vec<u8>}
    impl FrameSink for Frames{fn can_receive(&self)->bool{self.ready}fn receive(&mut self,f:FrameRef<'_>){self.bytes.extend_from_slice(f.bytes());}}
    let mut model=Model::new();model.network=Some(true);model.bulk_code=13;model.bulk_residual=4096-64;
    let mut c=Controller::initialize(model).unwrap();let device=c.ethernet_devices()[0];let mut rx=Receive::new(device.interface);let mut frames=Frames{ready:true,bytes:vec![]};
    assert_eq!(rx.advance(&mut c.storage_transport(device.id).unwrap(),&mut frames),Ok(false));
    frames.ready=false;c.bus_mut().now.set(60_000_000_000);
    assert_eq!(rx.advance(&mut c.storage_transport(device.id).unwrap(),&mut frames),Ok(false));assert!(frames.bytes.is_empty());
    frames.ready=true;assert_eq!(rx.advance(&mut c.storage_transport(device.id).unwrap(),&mut frames),Ok(true));assert_eq!(frames.bytes,vec![13;64]);
    c.bus_mut().bulk_code=0;assert_eq!(rx.advance(&mut c.storage_transport(device.id).unwrap(),&mut frames),Ok(false));
    c.bus_mut().now.set(120_000_000_000);assert_eq!(rx.advance(&mut c.storage_transport(device.id).unwrap(),&mut frames),Ok(false));
    rx.cancel(&mut c.storage_transport(device.id).unwrap()).unwrap();assert!(c.bus_mut().resets.contains(&(15,13)));assert!(c.bus_mut().resets.contains(&(16,13)));c.shutdown().unwrap();
}

#[test]fn ethernet_service_initializes_publishes_and_retires_generation_scoped_clients(){
    use aluminos_usb::ethernet::{service::Service,channel::Notify};use aluminos_net::{NetworkDevice,FrameRef,FrameSink};
    struct Signals;impl Notify for Signals{fn request(&self){}fn completion(&self){}}
    struct Frames;impl FrameSink for Frames{fn can_receive(&self)->bool{false}fn receive(&mut self,_:FrameRef<'_>){panic!("full consumer");}}
    let mut model=Model::new();model.network=Some(true);model.bulk_code=0;let mut c=Controller::initialize(model).unwrap();
    let mut service=Service::new(std::sync::Arc::new(Signals));service.refresh(&mut c).unwrap();assert!(service.ready());
    for _ in 0..2{assert_eq!(service.advance(&mut c),Ok(1));assert!(service.take_clients().is_empty());}
    service.advance(&mut c).unwrap();let (id,mut client)=service.take_clients().pop().unwrap();assert_eq!(client.mac_address().0,[0x52,0x54,0,0x12,0x34,0x56]);
    service.refresh(&mut c).unwrap();assert!(service.take_clients().is_empty());service.advance(&mut c).unwrap();assert!(!service.ready());assert_eq!(service.deadline(&mut c),Ok(None));
    c.bus_mut().bulk_code=1;client.transmit(FrameRef::new(&[7;64]).unwrap()).unwrap();assert!(service.ready());service.advance(&mut c).unwrap();assert!(service.deadline(&mut c).unwrap().is_some());
    service.advance(&mut c).unwrap();service.advance(&mut c).unwrap();assert_eq!(client.poll(1,&mut Frames),Ok(1));assert_eq!(c.bus_mut().bulk_writes,vec![vec![7;64],vec![]]);
    c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();service.refresh(&mut c).unwrap();assert_eq!(client.prepare_wait(),Err(aluminos_net::Error::Device));assert!(!service.ready());
    c.bus_mut().bulk_code=0;c.bus_mut().regs[0x440/4]=(1<<17)|(1<<10)|3;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();service.refresh(&mut c).unwrap();for _ in 0..3{service.advance(&mut c).unwrap();}
    let (next,fresh)=service.take_clients().pop().unwrap();assert_ne!(id,next);assert_eq!(fresh.prepare_wait(),Ok(false));service.advance(&mut c).unwrap();
    c.shutdown().unwrap();service.close(&mut c).unwrap();assert_eq!(fresh.prepare_wait(),Err(aluminos_net::Error::Device));assert!(service.errors().is_empty());
}

#[test]fn ethernet_service_does_not_publish_or_retry_failed_class_setup(){
    use aluminos_usb::ethernet::{service::Service,channel::Notify};
    struct Signals;impl Notify for Signals{fn request(&self){}fn completion(&self){}}
    let mut model=Model::new();model.network=Some(true);let mut c=Controller::initialize(model).unwrap();let mut service=Service::new(std::sync::Arc::new(Signals));
    service.refresh(&mut c).unwrap();service.advance(&mut c).unwrap();c.bus_mut().fault=Fault::StallSetup;
    assert_eq!(service.advance(&mut c),Ok(1));assert_eq!(service.errors().len(),1);assert_eq!(service.errors()[0].1,Error::Stall);assert!(service.take_clients().is_empty());assert!(!service.ready());
    let requests=c.bus_mut().requests.len();c.bus_mut().fault=Fault::None;
    for _ in 0..5{service.refresh(&mut c).unwrap();assert_eq!(service.advance(&mut c),Ok(0));}assert_eq!(c.bus_mut().requests.len(),requests);assert!(service.take_clients().is_empty());c.shutdown().unwrap();service.close(&mut c).unwrap();
}

#[test]fn ethernet_directory_claims_once_and_keeps_controllers_with_equal_slot_ids_separate(){
    use aluminos_usb::ethernet::{channel::{self,Notify},directory::Directory};use aluminos_net::{MacAddress,NetworkDevice};
    struct Signals;impl Notify for Signals{fn request(&self){}fn completion(&self){}}
    let mut left=Model::new();left.network=Some(true);let mut right=Model::new();right.network=Some(true);
    let mut a=Controller::initialize(left).unwrap();let mut b=Controller::initialize(right).unwrap();let id=a.ethernet_devices()[0].id;assert_eq!(id,b.ethernet_devices()[0].id);
    let directory=Directory::new();let one=directory.register().unwrap();let two=directory.register().unwrap();assert_ne!(one,two);
    let (mut owner1,client1)=channel::pair(MacAddress([2,0,0,0,0,1]),std::sync::Arc::new(Signals));let (mut owner2,client2)=channel::pair(MacAddress([2,0,0,0,0,2]),std::sync::Arc::new(Signals));
    directory.publish(one,id,client1).unwrap();directory.publish(two,id,client2).unwrap();let entries=directory.list();assert_eq!(entries.len(),2);assert!(entries.iter().all(|d|d.available));
    let first=directory.claim(entries[0].key).unwrap();assert_eq!(first.mac_address(),entries[0].mac);assert_eq!(directory.claim(entries[0].key).err(),Some(aluminos_net::Error::Busy));assert!(!directory.list()[0].available);
    let (_extra,duplicate)=channel::pair(MacAddress([2,0,0,0,0,3]),std::sync::Arc::new(Signals));assert_eq!(directory.publish(one,id,duplicate),Err(aluminos_net::Error::Busy));
    owner1.close();assert!(directory.withdraw(one));assert_eq!(directory.claim(entries[0].key).err(),Some(aluminos_net::Error::Device));assert_eq!(first.prepare_wait(),Err(aluminos_net::Error::Device));
    assert_eq!(directory.list().len(),1);let second=directory.claim(entries[1].key).unwrap();assert_eq!(second.prepare_wait(),Ok(false));assert!(!directory.retain(two,&[id]));owner2.close();assert!(directory.withdraw(two));assert!(!directory.withdraw(two));a.shutdown().unwrap();b.shutdown().unwrap();
}
#[test]fn ethernet_directory_drops_unclaimed_clients_outside_lock(){
    use aluminos_usb::ethernet::{channel::{self,Notify},directory::Directory};use aluminos_net::MacAddress;
    struct Reenter(std::sync::Arc<Directory>);impl Notify for Reenter{fn request(&self){assert!(self.0.list().is_empty());}fn completion(&self){assert!(self.0.list().is_empty());}}
    let mut model=Model::new();model.network=Some(true);let mut c=Controller::initialize(model).unwrap();let id=c.ethernet_devices()[0].id;
    let d=std::sync::Arc::new(Directory::new());let publisher=d.register().unwrap();let (owner,client)=channel::pair(MacAddress([2,0,0,0,0,1]),std::sync::Arc::new(Reenter(d.clone())));
    d.publish(publisher,id,client).unwrap();assert!(d.withdraw(publisher));assert!(owner.closed());c.shutdown().unwrap();
}

#[test]fn ethernet_service_notification_idle_link_changes_and_foreign_function_rejection(){
    use aluminos_usb::ethernet::{service::Service,channel::Notify};
    struct Signals;impl Notify for Signals{fn request(&self){}fn completion(&self){}}
    fn deliver(c:&mut Controller<Model>,interface:u8,up:bool){
        let address=c.bus_mut().last_bulk;let trb=c.bus_mut().trb(address);let at=(trb.parameter-BASE) as usize;
        c.bus_mut().memory[at..at+8].copy_from_slice(&[0xa1,0,u8::from(up),0,interface,0,0,0]);
        c.bus_mut().emit(Trb::new(32,address,(13<<24)|8,(1<<24)|(11<<16)));
    }
    let mut model=Model::new();model.network=Some(true);model.bulk_code=0;let mut c=Controller::initialize(model).unwrap();let mut service=Service::new(std::sync::Arc::new(Signals));service.refresh(&mut c).unwrap();
    for _ in 0..3{service.advance(&mut c).unwrap();}let (id,client)=service.take_clients().pop().unwrap();assert_eq!(service.links(),vec![(id,None)]);
    service.advance(&mut c).unwrap();assert!(!service.ready());c.bus_mut().now.set(60_000_000_000);assert_eq!(service.advance(&mut c),Ok(0));assert_eq!(service.deadline(&mut c),Ok(None));
    deliver(&mut c,7,true);assert_eq!(service.advance(&mut c),Ok(1));assert_eq!(service.links(),vec![(id,Some(true))]);assert!(service.ready());
    service.advance(&mut c).unwrap();deliver(&mut c,3,false);assert_eq!(service.advance(&mut c),Ok(1));assert_eq!(service.links(),vec![(id,Some(false))]);
    service.advance(&mut c).unwrap();deliver(&mut c,9,true);service.advance(&mut c).unwrap();assert_eq!(service.errors(),vec![(id,Error::Completion)]);assert_eq!(client.prepare_wait(),Err(aluminos_net::Error::Device));assert!(!service.ready());assert!(c.bus_mut().resets.contains(&(15,13)));c.shutdown().unwrap();service.close(&mut c).unwrap();
}

#[test]fn ethernet_selects_cdc_by_descriptor_index_and_uses_its_configuration_value(){
    let mut model=Model::new();model.network=Some(false);
    let mut second=ethernet_config::config(true);second[5]=7;model.network_second=Some(second);
    let mut c=Controller::initialize(model).unwrap();
    assert!(matches!(c.ethernet_devices()[0].interface.mode,aluminos_usb::ethernet::Mode::Cdc{..}));
    let requests=&c.bus_mut().requests;
    assert!(requests.iter().any(|(p,_)|*p==[0x80,6,1,2,0,0,9,0]));
    assert!(requests.iter().any(|(p,_)|*p==[0,9,7,0,0,0,0,0]));
    assert!(!requests.iter().any(|(p,_)|*p==[0,9,2,0,0,0,0,0]));
    c.shutdown().unwrap();
}
#[test]fn ethernet_keeps_rndis_when_other_configuration_has_no_cdc(){
    let mut model=Model::new();model.network=Some(false);model.network_second=Some(CONFIG.to_vec());
    let mut c=Controller::initialize(model).unwrap();
    assert!(matches!(c.ethernet_devices()[0].interface.mode,aluminos_usb::ethernet::Mode::Rndis));c.shutdown().unwrap();
}
#[test]fn ethernet_rejects_malformed_alternate_configuration_without_silent_fallback(){
    let mut model=Model::new();model.network=Some(false);let mut second=ethernet_config::config(true);second[2..4].copy_from_slice(&1025u16.to_le_bytes());model.network_second=Some(second);
    assert_eq!(Controller::initialize(model).err(),Some(Error::Descriptor));
}

#[test]fn ethernet_connection_rebinds_only_new_matching_generation_without_replaying_frames(){
    use aluminos_usb::ethernet::{channel::{self,Notify},directory::Directory,connection::Connection};
    use aluminos_net::{MacAddress,NetworkDevice,FrameRef};
    struct Signals;impl Notify for Signals{fn request(&self){}fn completion(&self){}}
    for active in [false,true]{
        let mut model=Model::new();model.network=Some(true);let mut c=Controller::initialize(model).unwrap();
        let directory=Directory::new();let owner=directory.register().unwrap();let foreign=directory.register().unwrap();
        let mac=MacAddress([2,0,0,0,0,1]);let id=c.ethernet_devices()[0].id;
        let (mut old,client)=channel::pair(mac,std::sync::Arc::new(Signals));directory.publish(owner,id,client).unwrap();
        let key=directory.list()[0].key;let mut connection=Connection::claim(&directory,key).unwrap();
        connection.transmit(FrameRef::new(&[0x11;64]).unwrap()).unwrap();if active{old.take_transmit().unwrap();}
        old.close();assert!(!connection.refresh(&directory).unwrap());
        assert_eq!(connection.transmit(FrameRef::new(&[0x22;64]).unwrap()),Err(aluminos_net::Error::Busy));assert_eq!(connection.prepare_wait(),Ok(false));
        directory.retain(owner,&[]);
        c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
        c.bus_mut().regs[0x440/4]=(1<<17)|(1<<10)|3;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();let next=c.ethernet_devices()[0].id;assert_ne!(id,next);
        let (_foreign,client)=channel::pair(mac,std::sync::Arc::new(Signals));directory.publish(foreign,next,client).unwrap();
        let (_wrong,client)=channel::pair(MacAddress([2,0,0,0,0,2]),std::sync::Arc::new(Signals));directory.publish(owner,next,client).unwrap();
        assert!(!connection.refresh(&directory).unwrap());assert_eq!(connection.key(),key);directory.retain(owner,&[]);
        let (mut replacement,client)=channel::pair(mac,std::sync::Arc::new(Signals));directory.publish(owner,next,client).unwrap();
        assert!(connection.refresh(&directory).unwrap());assert_ne!(connection.key(),key);assert_eq!(connection.mac_address(),mac);
        assert!(!replacement.has_request());assert!(replacement.take_transmit().is_none());
        connection.transmit(FrameRef::new(&[0x33;64]).unwrap()).unwrap();assert_eq!(replacement.take_transmit().unwrap().as_ref().bytes(),&[0x33;64]);
        c.shutdown().unwrap();
    }
}

#[test]fn audio_controller_queues_owned_packets_and_reuses_only_receipted_buffers(){
 let mut model=Model::new();model.audio=true;let mut c=Controller::initialize(model).unwrap();let d=c.audio_devices()[0];
 assert!(c.storage_devices().is_empty());assert!(c.ethernet_devices().is_empty());
 let at=0xd000+2*32;assert_eq!(c.bus_mut().read_word(at).unwrap(),3<<16);assert_eq!(c.bus_mut().read_word(at+4).unwrap(),192<<16|1<<3);
 assert_eq!(c.submit_audio(d.id,&[0;192]),Err(Error::Controller));c.start_audio(d.id).unwrap();
 assert!(c.bus_mut().requests.iter().any(|(packet,_)|packet[..4]==[0xa1,0x81,0,1]));
 assert_eq!(c.submit_audio(d.id,&[0;191]),Err(Error::Bounds));
 let mut pending=std::collections::VecDeque::new();for i in 0..32{pending.push_back(c.submit_audio(d.id,&[i;192]).unwrap());}
 assert_eq!(c.submit_audio(d.id,&[99;192]),Err(Error::Busy));
 assert_eq!(c.poll_audio(pending[1]),Err(Error::Busy));
 for i in 0..1024{
  let token=pending.pop_front().unwrap();assert_eq!(c.poll_audio(token),Ok(Some(192)));assert_eq!(c.poll_audio(token),Err(Error::Bounds));
  pending.push_back(c.submit_audio(d.id,&[(i%251) as u8;192]).unwrap());
 }
 for token in pending{assert_eq!(c.poll_audio(token),Ok(Some(192)));}
 let mut snapshot=String::new(); c.describe(&mut snapshot).unwrap();
 assert!(snapshot.lines().any(|line|line.contains("audio-output") && line.contains("running=true completed=1056 ") && line.contains("signal-packets=1050 peak=32640")));
 assert_eq!(c.bus_mut().audio_packets.len(),1056);for (i,p) in c.bus_mut().audio_packets[..32].iter().enumerate(){assert_eq!(p,&vec![i as u8;192]);}
 c.stop_audio(d.id).unwrap();assert!(c.bus_mut().resets.contains(&(15,2)));assert!(c.bus_mut().resets.contains(&(16,2)));c.start_audio(d.id).unwrap();c.stop_audio(d.id).unwrap();c.shutdown().unwrap();
}
#[test]
fn drained_audio_stop_accepts_controller_dequeue_event_without_pending_token() {
    let mut model = Model::new();
    model.audio = true;
    let mut controller = Controller::initialize(model).unwrap();
    let id = controller.audio_devices()[0].id;
    controller.start_audio(id).unwrap();
    let token = controller.submit_audio(id, &[3; 192]).unwrap();
    assert_eq!(controller.poll_audio(token), Ok(Some(192)));
    let dequeue = controller.bus_mut().audio_ring;
    controller.bus_mut().emit(Trb::new(32, dequeue, 27 << 24, (1 << 24) | (2 << 16)));
    controller.stop_audio(id).unwrap();
    controller.start_audio(id).unwrap();
    controller.stop_audio(id).unwrap();
    controller.shutdown().unwrap();
}
#[test]fn audio_stop_cancels_pending_after_fence_and_restart_waits_for_retirement(){
 let mut model=Model::new();model.audio=true;model.bulk_code=0;let mut c=Controller::initialize(model).unwrap();let id=c.audio_devices()[0].id;c.start_audio(id).unwrap();
 let token=c.submit_audio(id,&[7;192]).unwrap();c.bus_mut().late_bulk=true;c.stop_audio(id).unwrap();assert_eq!(c.start_audio(id),Err(Error::Busy));
 assert_eq!(c.poll_audio(token),Err(Error::Cancelled));c.bus_mut().late_bulk=false;c.start_audio(id).unwrap();c.stop_audio(id).unwrap();c.shutdown().unwrap();
}
#[test]fn audio_missed_service_is_not_replayed_and_removal_retires_old_generation(){
 let mut model=Model::new();model.audio=true;model.bulk_code=23;let mut c=Controller::initialize(model).unwrap();let id=c.audio_devices()[0].id;c.start_audio(id).unwrap();
 let token=c.submit_audio(id,&[8;192]).unwrap();assert_eq!(c.poll_audio(token),Err(Error::Timeout));assert_eq!(c.bus_mut().audio_packets.len(),1);assert_eq!(c.submit_audio(id,&[8;192]),Err(Error::Controller));c.stop_audio(id).unwrap();
 c.bus_mut().bulk_code=0;c.start_audio(id).unwrap();let token=c.submit_audio(id,&[9;192]).unwrap();
 c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();assert!(c.audio_devices().is_empty());assert_eq!(c.poll_audio(token),Err(Error::Disconnected));assert_eq!(c.start_audio(id),Err(Error::Disconnected));c.shutdown().unwrap();
}
#[test]fn audio_failed_stop_retains_ownership_until_controller_shutdown(){
 let mut model=Model::new();model.audio=true;model.bulk_code=0;let mut c=Controller::initialize(model).unwrap();let id=c.audio_devices()[0].id;c.start_audio(id).unwrap();let token=c.submit_audio(id,&[1;192]).unwrap();
 c.bus_mut().fail_command=Some(15);assert!(c.stop_audio(id).is_err());assert_eq!(c.submit_audio(id,&[2;192]),Err(Error::Controller));assert_eq!(c.poll_audio(token),Ok(None));
 c.shutdown().unwrap();assert_eq!(c.poll_audio(token),Err(Error::Disconnected));
}

#[test]fn audio_reconnect_cannot_alias_unretired_tokens_or_another_controller(){
 let mut m=Model::new();m.audio=true;m.bulk_code=0;let mut c=Controller::initialize(m).unwrap();let old=c.audio_devices()[0].id;c.start_audio(old).unwrap();let token=c.submit_audio(old,&[3;192]).unwrap();
 let mut other=Model::new();other.audio=true;let mut other=Controller::initialize(other).unwrap();assert_eq!(other.poll_audio(token),Err(Error::Bounds));other.shutdown().unwrap();
 c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
 c.bus_mut().regs[0x440/4]=(1<<17)|(1<<10)|3;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();let new=c.audio_devices()[0].id;assert_ne!(old,new);
 assert_eq!(c.start_audio(new),Err(Error::Busy));assert_eq!(c.poll_audio(token),Err(Error::Disconnected));assert_eq!(c.start_audio(old),Err(Error::Disconnected));
 c.start_audio(new).unwrap();c.bus_mut().bulk_code=1;let fresh=c.submit_audio(new,&[4;192]).unwrap();assert_eq!(c.poll_audio(token),Err(Error::Bounds));assert_eq!(c.poll_audio(fresh),Ok(Some(192)));c.stop_audio(new).unwrap();c.shutdown().unwrap();
}

#[test]fn pcm_session_owns_samples_and_completes_only_after_ten_iso_receipts(){
 use aluminos_usb::audio::session::{Session,Notify};use aluminos_audio::{Playback,QueuedPlayback,Error as PcmError};
 struct Signals;impl Notify for Signals{fn request(&self){}fn completion(&self){}}
 let mut m=Model::new();m.audio=true;let mut c=Controller::initialize(m).unwrap();let (mut s,mut client)=Session::new(c.audio_devices()[0],std::sync::Arc::new(Signals)).unwrap();
 assert_eq!(client.format().period_frames,480);assert_eq!(client.begin(),Err(PcmError::Busy));assert!(!client.prepare_wait().unwrap());assert!(s.ready());assert_eq!(s.advance(&mut c),Ok(1));assert_eq!(client.begin(),Ok(()));
 let mut samples:Vec<i16>=(0..960).map(|n|n-480).collect();let expected:Vec<u8>=samples.iter().flat_map(|s|s.to_le_bytes()).collect();
 assert_eq!(client.try_write_period(&samples[..959]),Err(PcmError::InvalidPeriod));client.try_write_period(&samples).unwrap();samples.fill(0);
 assert_eq!(client.try_write_period(&samples),Err(PcmError::Busy));assert_eq!(client.poll_period(),Ok(None));assert!(!client.prepare_wait().unwrap());
 assert_eq!(s.advance(&mut c),Ok(10));assert!(!s.ready());assert_eq!(client.poll_period(),Ok(None));
 assert_eq!(s.advance(&mut c),Ok(11));assert!(client.prepare_wait().unwrap());assert_eq!(client.poll_period().unwrap().unwrap().frames,480);assert_eq!(client.poll_period(),Ok(None));
 assert_eq!(c.bus_mut().audio_packets.concat(),expected);assert_eq!(client.end(),Err(PcmError::Busy));assert_eq!(s.advance(&mut c),Ok(1));assert_eq!(client.end(),Ok(()));s.close(&mut c).unwrap();c.shutdown().unwrap();
}
#[test]fn pcm_stop_and_drop_cancel_without_publishing_a_partial_period(){
 use aluminos_usb::audio::session::{Session,Notify};use aluminos_audio::{Playback,QueuedPlayback,Error as PcmError};
 struct Signals;impl Notify for Signals{fn request(&self){}fn completion(&self){}}
 for dropped in [false,true]{let mut m=Model::new();m.audio=true;m.bulk_code=0;let mut c=Controller::initialize(m).unwrap();let (mut s,mut client)=Session::new(c.audio_devices()[0],std::sync::Arc::new(Signals)).unwrap();
  assert_eq!(client.begin(),Err(PcmError::Busy));s.advance(&mut c).unwrap();client.try_write_period(&[10;960]).unwrap();s.advance(&mut c).unwrap();assert!(!s.ready());
  if dropped{drop(client);assert!(s.ready());s.advance(&mut c).unwrap();assert!(s.closed());}else{
   assert_eq!(client.end(),Err(PcmError::Busy));s.advance(&mut c).unwrap();assert_eq!(client.poll_period(),Ok(None));assert_eq!(client.end(),Ok(()));assert_eq!(client.begin(),Err(PcmError::Busy));s.advance(&mut c).unwrap();assert_eq!(client.begin(),Ok(()));s.close(&mut c).unwrap();
  }assert!(c.bus_mut().resets.contains(&(15,2)));c.shutdown().unwrap();
 }
}
#[test]fn pcm_missed_service_closes_client_and_retains_failed_fence_until_halt(){
 use aluminos_usb::audio::session::{Session,Notify};use aluminos_audio::{Playback,QueuedPlayback,Error as PcmError};
 struct Signals;impl Notify for Signals{fn request(&self){}fn completion(&self){}}
 let mut m=Model::new();m.audio=true;m.bulk_code=23;let mut c=Controller::initialize(m).unwrap();let (mut s,mut client)=Session::new(c.audio_devices()[0],std::sync::Arc::new(Signals)).unwrap();
 assert_eq!(client.begin(),Err(PcmError::Busy));s.advance(&mut c).unwrap();client.try_write_period(&[1;960]).unwrap();s.advance(&mut c).unwrap();c.bus_mut().fail_command=Some(15);
 assert!(s.advance(&mut c).is_err());assert!(!s.closed());assert_eq!(client.poll_period(),Err(PcmError::Device));assert_eq!(c.bus_mut().audio_packets.len(),10);
 c.shutdown().unwrap();s.close(&mut c).unwrap();assert!(s.closed());
}

#[test]fn pcm_session_rejects_inconsistent_public_profile_before_queue_allocation(){
 use aluminos_usb::audio::session::{Session,Notify};struct Signals;impl Notify for Signals{fn request(&self){}fn completion(&self){}}
 let mut m=Model::new();m.audio=true;let mut c=Controller::initialize(m).unwrap();let original=c.audio_devices()[0];
 for field in 0..4{let mut device=original;match field{0=>device.profile.channels=255,1=>device.profile.sample_rate=44100,2=>device.profile.endpoint.packet=191,_=>device.profile.endpoint.packet=1024};assert!(matches!(Session::new(device,std::sync::Arc::new(Signals)),Err(Error::Descriptor)));}c.shutdown().unwrap();
}

#[test]fn audio_service_retires_generation_and_publishes_replacement_once(){
 use aluminos_usb::audio::{service::Service,session::Notify,directory::Directory};use aluminos_audio::{Playback,QueuedPlayback,Error as PcmError};
 struct Signals;impl Notify for Signals{fn request(&self){}fn completion(&self){}}
 let mut m=Model::new();m.audio=true;m.bulk_code=0;let mut c=Controller::initialize(m).unwrap();let mut s=Service::new(std::sync::Arc::new(Signals));let directory=Directory::new();let owner=directory.register().unwrap();
 s.refresh(&mut c).unwrap();let (old,client)=s.take_clients().pop().unwrap();directory.publish(owner,old,client).unwrap();let key=directory.list()[0].key;let mut client=directory.claim(key).unwrap();assert!(matches!(directory.claim(key),Err(PcmError::Busy)));
 s.refresh(&mut c).unwrap();assert!(s.take_clients().is_empty());assert_eq!(client.begin(),Err(PcmError::Busy));s.advance(&mut c).unwrap();client.try_write_period(&[1;960]).unwrap();s.advance(&mut c).unwrap();assert!(s.deadline().is_some());
 c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();s.refresh(&mut c).unwrap();assert!(s.devices().is_empty());assert_eq!(client.poll_period(),Err(PcmError::Device));directory.retain(owner,&s.devices());assert!(directory.list().is_empty());
 c.bus_mut().regs[0x440/4]=(1<<17)|(1<<10)|3;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();s.refresh(&mut c).unwrap();let (new,client)=s.take_clients().pop().unwrap();assert_ne!(old,new);directory.publish(owner,new,client).unwrap();s.refresh(&mut c).unwrap();assert!(s.take_clients().is_empty());
 assert!(directory.withdraw(owner));s.advance(&mut c).unwrap();assert!(s.devices().is_empty());s.refresh(&mut c).unwrap();assert!(s.take_clients().is_empty());s.close(&mut c).unwrap();c.shutdown().unwrap();
}
#[test]fn audio_service_timeout_fences_and_does_not_rediscover_failed_generation(){
 use aluminos_usb::audio::{service::Service,session::Notify};use aluminos_audio::{Playback,QueuedPlayback,Error as PcmError};
 struct Signals;impl Notify for Signals{fn request(&self){}fn completion(&self){}}
 for failed_fence in [false,true]{
  let mut m=Model::new();m.audio=true;m.bulk_code=0;let mut c=Controller::initialize(m).unwrap();let mut s=Service::new(std::sync::Arc::new(Signals));s.refresh(&mut c).unwrap();let (id,mut client)=s.take_clients().pop().unwrap();
  assert_eq!(client.begin(),Err(PcmError::Busy));s.advance(&mut c).unwrap();client.try_write_period(&[2;960]).unwrap();s.advance(&mut c).unwrap();let deadline=s.deadline().unwrap();assert!(!s.ready());c.bus_mut().now.set(deadline);
  if failed_fence{c.bus_mut().fail_command=Some(15);assert!(s.advance(&mut c).is_err());assert!(s.close(&mut c).is_err());c.shutdown().unwrap();s.close(&mut c).unwrap();}else{
   s.advance(&mut c).unwrap();assert_eq!(s.errors(),vec![(id,Error::Timeout)]);assert!(s.deadline().is_none());assert!(s.devices().is_empty());s.refresh(&mut c).unwrap();assert!(s.take_clients().is_empty());assert!(c.bus_mut().resets.contains(&(15,2)));s.close(&mut c).unwrap();c.shutdown().unwrap();
  }assert_eq!(client.poll_period(),Err(PcmError::Device));assert_eq!(c.bus_mut().audio_packets.len(),10);
 }
}
#[test]fn audio_directory_withdraw_notifies_outside_discovery_lock(){
 use aluminos_usb::audio::{session::{Session,Notify},directory::Directory};use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};
 struct Signals{directory:Arc<Directory>,calls:AtomicUsize}impl Notify for Signals{fn request(&self){let _=self.directory.list();self.calls.fetch_add(1,Ordering::Relaxed);}fn completion(&self){let _=self.directory.list();self.calls.fetch_add(1,Ordering::Relaxed);}}
 let directory=Arc::new(Directory::new());let notify=Arc::new(Signals{directory:directory.clone(),calls:AtomicUsize::new(0)});let mut m=Model::new();m.audio=true;let mut c=Controller::initialize(m).unwrap();let device=c.audio_devices()[0];let (mut session,client)=Session::new(device,notify.clone()).unwrap();let owner=directory.register().unwrap();let other=directory.register().unwrap();directory.publish(owner,device.id,client).unwrap();assert!(!directory.withdraw(other));assert!(directory.withdraw(owner));assert_eq!(notify.calls.load(Ordering::Relaxed),2);assert!(session.ready());session.advance(&mut c).unwrap();assert!(session.closed());c.shutdown().unwrap();
}

struct PcmSignals(std::sync::atomic::AtomicU64);
impl aluminos_usb::audio::session::Notify for PcmSignals{
 fn request(&self){self.0.fetch_add(1,std::sync::atomic::Ordering::Release);}
 fn completion(&self){self.0.fetch_add(1,std::sync::atomic::Ordering::Release);}
}
struct PcmWait{
 owner:std::cell::RefCell<(Controller<Model>,aluminos_usb::audio::session::Session)>,
 signals:std::sync::Arc<PcmSignals>,gate:std::cell::Cell<bool>,progress:std::cell::Cell<bool>,clock:std::cell::Cell<u64>,waits:std::cell::Cell<usize>,
}
impl PcmWait{
 fn new()->(Self,aluminos_usb::audio::session::Client){
  let signals=std::sync::Arc::new(PcmSignals(std::sync::atomic::AtomicU64::new(0)));let mut m=Model::new();m.audio=true;let c=Controller::initialize(m).unwrap();
  let (s,client)=aluminos_usb::audio::session::Session::new(c.audio_devices()[0],signals.clone()).unwrap();
  (Self{owner:std::cell::RefCell::new((c,s)),signals,gate:false.into(),progress:true.into(),clock:0.into(),waits:0.into()},client)
 }
 fn advance(&self){let mut owner=self.owner.borrow_mut();let (c,s)=&mut *owner;s.advance(c).unwrap();}
 fn shutdown(&self){let mut owner=self.owner.borrow_mut();let (c,s)=&mut *owner;c.shutdown().unwrap();s.close(c).unwrap();}
}
impl aluminos_usb::audio::consumer::Wait for &PcmWait{
 fn now_ns(&self)->u64{self.clock.get()}
 fn epoch(&self)->u64{self.signals.0.load(std::sync::atomic::Ordering::Acquire)}
 fn wait(&self,epoch:u64,deadline:u64){
  assert!(!self.gate.get(),"PCM parked inside access gate");assert!(self.clock.get()<deadline);self.waits.set(self.waits.get()+1);self.clock.set((self.clock.get()+1_000_000).min(deadline));
  // A notification between the state check and registration must avoid parking.
  if self.epoch()!=epoch{return;}if self.progress.get(){self.advance();}
 }
 fn access<T>(&self,f:impl FnOnce()->T)->T{assert!(!self.gate.replace(true));let result=f();assert!(self.gate.replace(false));result}
}
#[test]fn pcm_consumer_waits_outside_gate_and_reuses_stopped_stream(){
 use aluminos_usb::audio::consumer::Consumer;use aluminos_audio::QueuedPlayback;
 let (wait,client)=PcmWait::new();let mut consumer=Consumer::new(client,&wait);assert_eq!(consumer.format().channels,2);
 for _ in 0..2{
  consumer.begin(20_000_000).unwrap();consumer.try_write_period(&[31;960]).unwrap();assert_eq!(consumer.wait_period(20_000_000).unwrap().frames,480);consumer.end(20_000_000).unwrap();assert!(consumer.prepare_wait().unwrap());
 }
 assert!(wait.waits.get()>=8);assert_eq!(wait.owner.borrow_mut().0.bus_mut().audio_packets.len(),20);drop(consumer);wait.advance();assert!(wait.owner.borrow().1.closed());wait.shutdown();
}
#[test]fn pcm_consumer_timeout_closes_channel_and_owner_fences_pending_dma(){
 use aluminos_usb::audio::consumer::Consumer;use aluminos_audio::{QueuedPlayback,Error as PcmError};
 for starting in [true,false]{
  let (wait,client)=PcmWait::new();let mut consumer=Consumer::new(client,&wait);
  if !starting{consumer.begin(20_000_000).unwrap();wait.owner.borrow_mut().0.bus_mut().bulk_code=0;consumer.try_write_period(&[4;960]).unwrap();wait.advance();}
  wait.progress.set(false);
  if starting{assert_eq!(consumer.begin(3_000_000),Err(PcmError::Device));}else{assert_eq!(consumer.wait_period(3_000_000),Err(PcmError::Device));}
  assert_eq!(consumer.prepare_wait(),Err(PcmError::Device));assert_eq!(consumer.try_write_period(&[5;960]),Err(PcmError::Device));
  wait.advance();assert!(wait.owner.borrow().1.closed());
  if !starting{assert!(wait.owner.borrow_mut().0.bus_mut().resets.contains(&(15,2)));assert_eq!(wait.owner.borrow_mut().0.bus_mut().audio_packets.len(),10);}
  drop(consumer);wait.shutdown();
 }
}
#[test]fn pcm_consumer_discard_and_disconnect_never_report_partial_success(){
 use aluminos_usb::audio::consumer::Consumer;use aluminos_audio::{QueuedPlayback,Error as PcmError};
 for unplug in [false,true]{let (wait,client)=PcmWait::new();let mut consumer=Consumer::new(client,&wait);consumer.begin(20_000_000).unwrap();wait.owner.borrow_mut().0.bus_mut().bulk_code=0;consumer.try_write_period(&[7;960]).unwrap();wait.advance();
  if unplug{let mut owner=wait.owner.borrow_mut();let (c,s)=&mut *owner;c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();s.close(c).unwrap();drop(owner);assert_eq!(consumer.wait_period(20_000_000),Err(PcmError::Device));}
  else{consumer.end(20_000_000).unwrap();assert_eq!(consumer.poll_period(),Ok(None));}
  drop(consumer);wait.advance();wait.shutdown();
 }
}

#[test]fn audio_ring_empty_events_do_not_retire_dma_and_allow_later_submission(){
 let mut m=Model::new();m.audio=true;m.bulk_code=0;let mut c=Controller::initialize(m).unwrap();let id=c.audio_devices()[0].id;c.start_audio(id).unwrap();let token=c.submit_audio(id,&[1;192]).unwrap();let pointer=c.bus_mut().audio_ring;
 c.bus_mut().emit(Trb::new(32,pointer,14<<24,(1<<24)|(2<<16)));assert_eq!(c.poll_audio(token),Ok(None));assert_eq!(c.audio_underruns(id),Ok(1));
 c.stop_audio(id).unwrap();assert_eq!(c.poll_audio(token),Err(Error::Cancelled));c.start_audio(id).unwrap();c.bus_mut().bulk_code=1;let fresh=c.submit_audio(id,&[2;192]).unwrap();assert_eq!(c.poll_audio(fresh),Ok(Some(192)));
 // The notification can remain after the final packet receipt was consumed.
 let pointer=c.bus_mut().audio_ring;c.bus_mut().emit(Trb::new(32,pointer,14<<24,(1<<24)|(2<<16)));c.poll(256,&mut Sink).unwrap();assert_eq!(c.audio_underruns(id),Ok(2));c.stop_audio(id).unwrap();c.shutdown().unwrap();
}
#[test]fn audio_ring_empty_rejects_foreign_pointer_residual_and_event_data(){
 for field in 0..3{let mut m=Model::new();m.audio=true;let mut c=Controller::initialize(m).unwrap();let id=c.audio_devices()[0].id;c.start_audio(id).unwrap();let mut event=Trb::new(32,c.bus_mut().audio_ring,14<<24,(1<<24)|(2<<16));match field{0=>event.parameter=BASE,1=>event.status|=1,_=>event.control|=4};c.bus_mut().emit(event);assert_eq!(c.poll(256,&mut Sink),Err(Error::Completion));c.shutdown().unwrap();}
}

#[test]fn pcm_timing_counts_completed_periods_idle_and_underruns_per_lease(){
 use aluminos_usb::audio::session::{Session,Notify,Timing};use aluminos_audio::{Playback,QueuedPlayback};
 struct Signals;impl Notify for Signals{fn request(&self){}fn completion(&self){}}
 let mut m=Model::new();m.audio=true;let mut c=Controller::initialize(m).unwrap();
 let (mut s,mut client)=Session::new(c.audio_devices()[0],std::sync::Arc::new(Signals)).unwrap();
 assert_eq!(client.timing(),Timing::default());let _=client.begin();s.advance(&mut c).unwrap();
 for period in 0..2{
  client.try_write_period(&[8;960]).unwrap();s.advance(&mut c).unwrap();
  assert_eq!(client.timing().periods,period);
  s.advance(&mut c).unwrap();client.poll_period().unwrap().unwrap();
  assert_eq!(client.timing().periods,period+1);
  if period==0{let now=c.bus_mut().now.get();c.bus_mut().now.set(now+70_000_000);}
 }
 let pointer=c.bus_mut().audio_ring;c.bus_mut().emit(Trb::new(32,pointer,14<<24,(1<<24)|(2<<16)));c.poll(256,&mut Sink).unwrap();
 let _=client.end();s.advance(&mut c).unwrap();
 let timing=client.timing();assert_eq!(timing.periods,2);assert_eq!(timing.underruns,1);assert!(timing.max_idle_ns>=70_000_000);assert!(timing.last_complete_ns.unwrap()>timing.first_submit_ns.unwrap());
 let _=client.begin();s.advance(&mut c).unwrap();assert_eq!(client.timing(),Timing::default());
 let _=client.end();s.advance(&mut c).unwrap();assert_eq!(client.timing().underruns,0);
 s.close(&mut c).unwrap();c.shutdown().unwrap();
}

#[test]fn pcm_pipeline_copies_three_periods_and_retains_receipts_until_consumed(){
 use aluminos_usb::audio::session::{Session,Notify};use aluminos_audio::{Playback,QueuedPlayback,Error as PcmError};
 struct Signals;impl Notify for Signals{fn request(&self){}fn completion(&self){}}
 let mut m=Model::new();m.audio=true;let mut c=Controller::initialize(m).unwrap();
 let (mut s,mut client)=Session::new(c.audio_devices()[0],std::sync::Arc::new(Signals)).unwrap();
 assert_eq!(client.set_queue_depth(0),Err(PcmError::InvalidPeriod));assert_eq!(client.set_queue_depth(4),Err(PcmError::InvalidPeriod));client.set_queue_depth(3).unwrap();
 let _=client.begin();s.advance(&mut c).unwrap();assert_eq!(client.set_queue_depth(1),Err(PcmError::Busy));
 for value in [11,22,33]{let mut data=[value;960];client.try_write_period(&data).unwrap();data.fill(99);}
 assert_eq!(client.try_write_period(&[44;960]),Err(PcmError::Busy));
 assert_eq!(s.advance(&mut c),Ok(30));assert_eq!(c.bus_mut().audio_batches,vec![30]);assert_eq!(client.poll_period(),Ok(None));
 assert_eq!(s.advance(&mut c),Ok(33));assert_eq!(client.timing().periods,3);
 assert_eq!(client.try_write_period(&[44;960]),Err(PcmError::Busy));
 let bytes=c.bus_mut().audio_packets.concat();assert_eq!(bytes.len(),5760);
 for (n,value) in [11i16,22,33].iter().enumerate(){assert!(bytes[n*1920..(n+1)*1920].chunks_exact(2).all(|b|b==value.to_le_bytes()));}
 let last_completed = client.timing().last_complete_ns.unwrap();
 let mut previous = None;
 for _ in 0..3 {
     let (receipt, observed) = client.poll_timed_period().unwrap().unwrap();
     assert_eq!(receipt.frames, 480);
     assert!(previous.is_none_or(|earlier| earlier < observed));
     previous = Some(observed);
 }
 assert_eq!(previous, Some(last_completed));
 assert_eq!(client.poll_period(), Ok(None));
 // Uncompleted queued DMA is cancelled as a group; no partial success leaks.
 c.bus_mut().bulk_code=0;for _ in 0..3{client.try_write_period(&[44;960]).unwrap();}assert_eq!(s.advance(&mut c),Ok(30));
 let _=client.end();s.advance(&mut c).unwrap();assert_eq!(client.poll_period(),Ok(None));
 assert_eq!(client.begin(),Err(PcmError::Busy));s.advance(&mut c).unwrap();c.bus_mut().bulk_code=1;
 client.try_write_period(&[55;960]).unwrap();s.advance(&mut c).unwrap();s.advance(&mut c).unwrap();assert_eq!(client.poll_period().unwrap().unwrap().frames,480);
 s.close(&mut c).unwrap();c.shutdown().unwrap();
}

#[test]fn pcm_pipeline_failure_closes_all_queued_periods_without_partial_receipts(){
 use aluminos_usb::audio::session::{Session,Notify};use aluminos_audio::{Playback,QueuedPlayback,Error as PcmError};
 struct Signals;impl Notify for Signals{fn request(&self){}fn completion(&self){}}
 for completion in [0,6,23]{
  let mut m=Model::new();m.audio=true;m.bulk_code=completion;let mut c=Controller::initialize(m).unwrap();
  let (mut s,mut client)=Session::new(c.audio_devices()[0],std::sync::Arc::new(Signals)).unwrap();client.set_queue_depth(3).unwrap();
  let _=client.begin();s.advance(&mut c).unwrap();for _ in 0..3{client.try_write_period(&[7;960]).unwrap();}s.advance(&mut c).unwrap();
  if completion==0{let now=c.bus_mut().now.get();c.bus_mut().now.set(now+100_000_000);}
  assert!(s.advance(&mut c).is_err());assert!(s.closed());assert_eq!(client.poll_period(),Err(PcmError::Device));assert_eq!(client.try_write_period(&[7;960]),Err(PcmError::Device));
  c.shutdown().unwrap();
 }
}

#[test]fn audio_empty_ring_counts_restart_only_with_later_packets_in_same_lease(){
 let mut m=Model::new();m.audio=true;let mut c=Controller::initialize(m).unwrap();let id=c.audio_devices()[0].id;c.start_audio(id).unwrap();
 let empty=|c:&mut Controller<Model>|{let pointer=c.bus_mut().audio_ring;c.bus_mut().emit(Trb::new(32,pointer,14<<24,(1<<24)|(2<<16)));c.poll(256,&mut Sink).unwrap();};
 // An initially empty ring and a terminal empty ring are not mid-stream gaps.
 empty(&mut c);let token=c.submit_audio(id,&[1;192]).unwrap();c.poll_audio(token).unwrap();assert_eq!(c.audio_restarts(id),Ok(0));assert_eq!(c.audio_first_restart_packets(id),Ok(0));
 empty(&mut c);empty(&mut c);assert_eq!(c.audio_restarts(id),Ok(0));assert_eq!(c.audio_first_restart_packets(id),Ok(0));
 let token=c.submit_audio(id,&[2;192]).unwrap();c.poll_audio(token).unwrap();assert_eq!(c.audio_restarts(id),Ok(1));assert_eq!(c.audio_first_restart_packets(id),Ok(1));
 let token=c.submit_audio(id,&[3;192]).unwrap();c.poll_audio(token).unwrap();assert_eq!(c.audio_restarts(id),Ok(1));assert_eq!(c.audio_first_restart_packets(id),Ok(1));
 empty(&mut c);c.stop_audio(id).unwrap();c.start_audio(id).unwrap();assert_eq!(c.audio_restarts(id),Ok(0));assert_eq!(c.audio_first_restart_packets(id),Ok(0));
 let token=c.submit_audio(id,&[4;192]).unwrap();c.poll_audio(token).unwrap();assert_eq!(c.audio_restarts(id),Ok(0));assert_eq!(c.audio_first_restart_packets(id),Ok(0));c.stop_audio(id).unwrap();c.shutdown().unwrap();
}

#[test]fn audio_delayed_empty_event_detects_already_published_restart(){
 let mut m=Model::new();m.audio=true;let mut c=Controller::initialize(m).unwrap();let id=c.audio_devices()[0].id;c.start_audio(id).unwrap();
 let first=c.submit_audio(id,&[1;192]).unwrap();assert_eq!(c.poll_audio(first),Ok(Some(192)));
 let empty_pointer=c.bus_mut().audio_ring;
 c.bus_mut().bulk_code=0;let next=c.submit_audio(id,&[2;192]).unwrap();
 // Hardware observed an empty ring before this publication; its event reaches
 // the host afterwards, before the new packet's completion.
 c.bus_mut().emit(Trb::new(32,empty_pointer,14<<24,(1<<24)|(2<<16)));
 assert_eq!(c.poll_audio(next),Ok(None));assert_eq!(c.audio_restarts(id),Ok(1));assert_eq!(c.audio_first_restart_packets(id),Ok(1));
 c.stop_audio(id).unwrap();assert_eq!(c.poll_audio(next),Err(Error::Cancelled));c.shutdown().unwrap();
}

#[test]fn explicit_ethernet_selection_is_retained_across_hotplug(){
    use aluminos_usb::ethernet::{Selection,Mode};
    for (first,selection) in [(true,Selection::Rndis),(false,Selection::Cdc),(false,Selection::Rndis)]{
        let mut model=Model::new();model.network=Some(first);
        let mut second=ethernet_config::config(!first);second[5]=7;model.network_second=Some(second);
        let mut c=Controller::initialize_with_network(model,selection).unwrap();
        for generation in 0..2 {
            let device=c.ethernet_devices()[0];assert!(selection.accepts(device.interface.mode));
            assert_eq!(matches!(device.interface.mode,Mode::Rndis),selection==Selection::Rndis);
            let value=if first==(selection==Selection::Cdc){ethernet_config::config(first)[5]}else{7};
            assert!(c.bus_mut().requests.iter().any(|(p,_)|*p==[0,9,value,0,0,0,0,0]));
            if generation==0 {
                c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
                c.bus_mut().regs[0x440/4]=(1<<17)|(1<<10)|3;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
                assert_ne!(device.id,c.ethernet_devices()[0].id);
            }
        }
        c.shutdown().unwrap();
    }
}
#[test]fn explicit_ethernet_selection_rejects_absent_or_malformed_protocol(){
    use aluminos_usb::ethernet::Selection;
    for (first,selection) in [(true,Selection::Rndis),(false,Selection::Cdc)]{
        let mut model=Model::new();model.network=Some(first);
        assert_eq!(Controller::initialize_with_network(model,selection).err(),Some(Error::Unsupported));
        let mut model=Model::new();model.network=Some(first);let mut other=ethernet_config::config(!first);other[2..4].copy_from_slice(&1025u16.to_le_bytes());model.network_second=Some(other);
        assert_eq!(Controller::initialize_with_network(model,selection).err(),Some(Error::Descriptor));
    }
}

#[test]fn composite_hid_channels_rearm_independently_route_leds_and_release_every_interface(){
    use aluminos_input::{Key,KeyState,Button};
    struct Collect(Vec<Event>);impl InputSink for Collect{fn batch(&mut self,e:&[Event]){self.0.extend_from_slice(e);}}
    fn report(c:&mut Controller<Model>,ep:usize,bytes:&[u8],sink:&mut Collect){
        let cursor=c.bus_mut().hid_rings[ep];let (address,trb,next)=c.bus_mut().next(cursor);
        c.bus_mut().hid_rings[ep]=next;
        assert_eq!(trb.kind(),1);let payload=(trb.parameter-BASE) as usize;c.bus_mut().write_bytes(payload,bytes).unwrap();
        c.bus_mut().emit(Trb::new(32,address,(13<<24)|(8-bytes.len()) as u32,(1<<24)|((ep as u32)<<16)));
        c.poll(256,sink).unwrap();
    }
    let mut model=Model::new();model.composite=true;let mut c=Controller::initialize(model).unwrap();
    assert!(c.capabilities().keyboard&&c.capabilities().absolute_pointer);assert_eq!(c.counts(),(1,0));
    let rings=c.bus_mut().hid_rings;assert_ne!(rings[3],rings[5]);assert_ne!(rings[5],rings[7]);
    let mut sink=Collect(vec![]);
    // Wrap each endpoint at different rates; a completion on one interface
    // must never retire another interface's TD or overwrite its report buffer.
    for _ in 0..300{report(&mut c,5,&[0;8],&mut sink);report(&mut c,3,&[0;8],&mut sink);}
    report(&mut c,3,&[0,0,4],&mut sink);
    assert!(sink.0.is_empty());
    let mut states = String::new();
    c.describe(&mut states).unwrap();
    assert!(states.lines().any(|line| line.contains("keyboard") && line.contains("dci=3") && line.contains("rejected=1 armed=true")));
    report(&mut c,3,&[0,0,4,0,0,0,0,0],&mut sink);
    report(&mut c,5,&[0,0,5,0,0,0,0,0],&mut sink);
    report(&mut c,7,&[1,0,0,0,0,0],&mut sink);
    let held=sink.0.clone();
    for ep in [3,5,7] {for _ in 0..300 {report(&mut c,ep,&[],&mut sink);}}
    assert_eq!(sink.0,held,"ZLP must preserve all held inputs and rearm across ring wrap");
    assert!(sink.0.contains(&Event::Key{key:Key::Us('a'),state:KeyState::Pressed}));
    assert!(sink.0.contains(&Event::Key{key:Key::Us('b'),state:KeyState::Pressed}));
    c.set_led(Led::CapsLock,true).unwrap();
    let targets:Vec<_>=c.bus_mut().requests.iter().filter(|(p,_)|p[..4]==[0x21,9,0,2]).map(|(p,_)|p[4]).collect();
    assert_eq!(targets,vec![0,7,0,7]);
    assert_eq!(c.bus_mut().requests.iter().filter(|(p,_)|p[0]==0&&p[1]==9).count(),1);
    sink.0.clear();c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut sink).unwrap();
    for key in ['a','b']{assert!(sink.0.contains(&Event::Key{key:Key::Us(key),state:KeyState::Released}));}
    assert!(sink.0.contains(&Event::Button{button:Button::Primary,pressed:false}));
    assert_eq!(c.counts(),(1,1));assert!(!c.capabilities().keyboard&&!c.capabilities().absolute_pointer);
    c.shutdown().unwrap();
}

#[test]fn composite_endpoint_context_entries_cover_highest_endpoint_independent_of_interface_order(){
    let mut model=Model::new();model.composite=true;model.composite_reverse=true;
    let mut c=Controller::initialize(model).unwrap();
    assert_eq!(c.bus_mut().read_word(0xd000).unwrap()>>27,7);
    assert!(c.capabilities().keyboard&&c.capabilities().absolute_pointer);
    c.set_led(Led::NumLock,true).unwrap();
    for _ in 0..3 {
        c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
        c.bus_mut().regs[0x440/4]=(1<<17)|(1<<10)|3;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
        assert!(c.capabilities().keyboard&&c.capabilities().absolute_pointer);
        let leds=&c.bus_mut().leds;assert_eq!(&leds[leds.len()-2..],&[1,1]);
    }
    c.shutdown().unwrap();
}
#[test]fn composite_completion_cannot_retire_another_interfaces_td(){
    for (from,to) in [(3,5),(5,3),(7,5)]{
        let mut model=Model::new();model.composite=true;let mut c=Controller::initialize(model).unwrap();
        let foreign=c.bus_mut().hid_rings[from];
        c.bus_mut().emit(Trb::new(32,foreign,1<<24,(1<<24)|((to as u32)<<16)));
        assert_eq!(c.poll(256,&mut Sink),Err(Error::Completion));
        c.shutdown().unwrap();
    }
}

#[test]fn truncated_keyboard_reports_are_rejected_and_endpoint_rearmed(){
    for length in 1..8 {
        let mut model=Model::new();model.composite=true;
        let mut c=Controller::initialize(model).unwrap();
        let cursor=c.bus_mut().hid_rings[3];let (address,trb,_)=c.bus_mut().next(cursor);
        c.bus_mut().write_bytes((trb.parameter-BASE) as usize,&vec![0;length]).unwrap();
        c.bus_mut().emit(Trb::new(32,address,(13<<24)|(8-length) as u32,(1<<24)|(3<<16)));
        c.poll(256,&mut Sink).unwrap();
        let mut state = String::new();
        c.describe(&mut state).unwrap();
        assert!(state.lines().any(|line| line.contains("dci=3 reports=1 rejected=1 armed=true")));
        c.shutdown().unwrap();
    }
}

#[test]fn pointer_only_owner_retains_led_state_for_later_composite_keyboard(){
    let mut model=Model::new();model.tablet=true;
    let mut c=Controller::initialize(model).unwrap();
    assert!(!c.capabilities().keyboard);
    assert_eq!(c.set_led(Led::CapsLock,true),Err(Error::Unsupported));
    c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
    c.bus_mut().tablet=false;c.bus_mut().composite=true;
    c.bus_mut().regs[0x440/4]=(1<<17)|(1<<10)|3;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
    assert!(c.capabilities().keyboard);
    assert_eq!(&c.bus_mut().leds[..],&[2,2]);
    c.shutdown().unwrap();
}

#[test]fn mixed_hid_and_each_data_class_keep_one_configuration_and_all_endpoint_contexts(){
    use aluminos_input::{Key,KeyState};
    struct Collect(Vec<Event>);impl InputSink for Collect{fn batch(&mut self,e:&[Event]){self.0.extend_from_slice(e);}}
    for kind in 0..5 {
        let mut model=Model::new();model.mixed=true;
        match kind {0=>model.storage=true,1=>{model.uas=true;model.regs[0x440/4]=(3<<10)|3;},2=>model.network=Some(true),3=>model.network=Some(false),_=>model.audio=true}
        let mut c=Controller::initialize(model).unwrap_or_else(|e|panic!("mixed class {kind}: {e:?}"));assert!(c.capabilities().keyboard);assert_eq!(c.counts(),(1,0));
        assert_eq!(c.bus_mut().requests.iter().filter(|(p,_)|p[0]==0&&p[1]==9).count(),1);
        assert_eq!(c.bus_mut().read_word(0xd000).unwrap()>>27,19);
        c.bus_mut().bulk_code=0;
        let pending=if kind<4 {
            let (id,endpoint)=match kind {
                0=>(c.storage_devices()[0].id,0x81),1=>(c.uas_devices()[0].id,0x87),
                _=>{let n=c.ethernet_devices()[0];(n.id,n.interface.input.address)},
            };
            Some((c.submit_bulk_in(id,endpoint,32).unwrap(),(endpoint&15)*2+1))
        }else{None};
        let audio_pending=if kind==4 {let id=c.audio_devices()[0].id;c.start_audio(id).unwrap();Some(c.submit_audio(id,&[7;192]).unwrap())}else{None};
        let data_td=c.bus_mut().last_bulk;
        let cursor=c.bus_mut().hid_rings[19];let (address,trb,next)=c.bus_mut().next(cursor);
        c.bus_mut().hid_rings[19]=next;
        c.bus_mut().write_bytes((trb.parameter-BASE) as usize,&[0,0,4,0,0,0,0,0]).unwrap();
        c.bus_mut().emit(Trb::new(32,address,1<<24,(1<<24)|(19<<16)));
        let mut sink=Collect(vec![]);c.poll(256,&mut sink).unwrap();
        assert!(sink.0.contains(&Event::Key{key:Key::Us('a'),state:KeyState::Pressed}));
        c.set_led(Led::CapsLock,true).unwrap();assert_eq!(*c.bus_mut().leds.last().unwrap(),2);
        // HID reports and LED controls ran while the class data TD remained
        // outstanding; neither may consume or overwrite its completion.
        let endpoint=pending.as_ref().map_or(2,|(_,ep)|*ep);
        c.bus_mut().emit(Trb::new(32,data_td,1<<24,(1<<24)|(u32::from(endpoint)<<16)));
        if let Some((token,_))=pending {let mut bytes=[0;32];assert_eq!(c.poll_bulk(token,&mut bytes).unwrap().unwrap().bytes,32);}
        if let Some(token)=audio_pending {assert_eq!(c.poll_audio(token).unwrap(),Some(192));assert_eq!(c.bus_mut().audio_packets[0],[7;192]);}
        sink.0.clear();c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut sink).unwrap();
        assert!(sink.0.contains(&Event::Key{key:Key::Us('a'),state:KeyState::Released}));
        assert!(c.storage_devices().is_empty()&&c.uas_devices().is_empty()&&c.ethernet_devices().is_empty()&&c.audio_devices().is_empty());
        assert_eq!(c.counts(),(1,1));c.shutdown().unwrap();
    }
}

#[test]fn storage_audio_hid_share_slot_but_never_dma_or_completion_ownership(){
    struct Collect(Vec<Event>);impl InputSink for Collect{fn batch(&mut self,e:&[Event]){self.0.extend_from_slice(e);}}
    let mut model=Model::new();model.storage=true;model.audio=true;model.mixed=true;model.bulk_code=0;
    let mut c=Controller::initialize(model).unwrap();let disk=c.storage_devices()[0];let audio=c.audio_devices()[0];
    assert_ne!(disk.id,audio.id);assert!(c.capabilities().keyboard);assert_eq!(c.counts(),(1,0));
    let before=c.bus_mut().doorbells;
    assert_eq!(c.start_audio(disk.id),Err(Error::Unsupported));
    assert_eq!(c.submit_bulk_out(audio.id,2,&[1;512]),Err(Error::Unsupported));
    assert!(matches!(c.storage_transport(audio.id),Err(Error::Unsupported)));
    assert_eq!(c.bus_mut().doorbells,before);
    assert_eq!(c.bus_mut().requests.iter().filter(|(p,_)|p[0]==0&&p[1]==9).count(),1);
    c.start_audio(audio.id).unwrap();
    for cycle in 0..300 {
        let bulk=c.submit_bulk_out(disk.id,2,&[cycle as u8;512]).unwrap();let bulk_td=c.bus_mut().last_bulk;
        let pcm=c.submit_audio(audio.id,&[17;192]).unwrap();let audio_td=c.bus_mut().last_bulk;
        assert_ne!(bulk_td,audio_td);
        let bulk_trb=c.bus_mut().trb(bulk_td);let audio_trb=c.bus_mut().trb(audio_td);
        assert!(bulk_trb.parameter+512<=audio_trb.parameter || audio_trb.parameter+192<=bulk_trb.parameter);
        assert_eq!(&c.bus_mut().memory[(bulk_trb.parameter-BASE) as usize..(bulk_trb.parameter-BASE) as usize+512],&[cycle as u8;512]);
        assert_eq!(c.poll_audio(pcm),Ok(None));assert_eq!(c.poll_bulk(bulk,&mut[]),Ok(None));
        c.set_led(Led::CapsLock,cycle%2==0).unwrap();
        c.bus_mut().emit(Trb::new(32,audio_td,1<<24,(1<<24)|(2<<16)));
        assert_eq!(c.poll_audio(pcm),Ok(Some(192)));assert_eq!(c.poll_bulk(bulk,&mut[]),Ok(None));
        c.bus_mut().emit(Trb::new(32,bulk_td,1<<24,(1<<24)|(4<<16)));
        assert_eq!(c.poll_bulk(bulk,&mut[]).unwrap().unwrap().bytes,512);
    }
    assert!(c.bus_mut().audio_packets.iter().all(|bytes|bytes==&[17;192]));
    let bulk=c.submit_bulk_in(disk.id,0x81,512).unwrap();let pcm=c.submit_audio(audio.id,&[9;192]).unwrap();
    let cursor=c.bus_mut().hid_rings[19];let (address,trb,_)=c.bus_mut().next(cursor);
    c.bus_mut().write_bytes((trb.parameter-BASE) as usize,&[2,0,0,0,0,0,0,0]).unwrap();
    c.bus_mut().emit(Trb::new(32,address,1<<24,(1<<24)|(19<<16)));
    let mut sink=Collect(vec![]);c.poll(256,&mut sink).unwrap();sink.0.clear();
    c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut sink).unwrap();
    assert_eq!(c.poll_bulk(bulk,&mut[0;512]),Err(Error::Disconnected));assert_eq!(c.poll_audio(pcm),Err(Error::Disconnected));
    assert!(sink.0.contains(&Event::Key{key:aluminos_input::Key::LeftShift,state:aluminos_input::KeyState::Released}));
    assert!(c.storage_devices().is_empty()&&c.audio_devices().is_empty());assert_eq!(c.counts(),(1,1));c.shutdown().unwrap();
}

#[test]fn cdc_and_rndis_each_coexist_with_audio_and_hid_on_disjoint_endpoints(){
    for cdc in [true,false] {
        let mut model=Model::new();model.network=Some(cdc);model.audio=true;model.mixed=true;model.bulk_code=0;
        let mut c=Controller::initialize(model).unwrap();let nic=c.ethernet_devices()[0];let audio=c.audio_devices()[0];
        assert_ne!(nic.id,audio.id);assert_eq!(audio.profile.stream,5);assert!(c.capabilities().keyboard);
        let before=c.bus_mut().doorbells;
        assert_eq!(c.start_audio(nic.id),Err(Error::Unsupported));
        assert_eq!(c.submit_ethernet_receive(audio.id,nic.interface.input.address,512),Err(Error::Unsupported));
        assert_eq!(c.bus_mut().doorbells,before);
        c.start_audio(audio.id).unwrap();
        let network=c.submit_bulk_out(nic.id,nic.interface.output.address,&[0x5a;1024]).unwrap();let network_td=c.bus_mut().last_bulk;
        let pcm=c.submit_audio(audio.id,&[0xa5;192]).unwrap();let pcm_td=c.bus_mut().last_bulk;
        assert_ne!(network_td,pcm_td);assert_eq!(c.bus_mut().bulk_writes.last().unwrap(),&vec![0x5a;1024]);
        assert_eq!(c.bus_mut().audio_packets.last().unwrap(),&vec![0xa5;192]);
        c.set_led(Led::NumLock,true).unwrap();
        c.bus_mut().emit(Trb::new(32,network_td,1<<24,(1<<24)|(u32::from(nic.interface.output.context_index())<<16)));
        assert_eq!(c.poll_bulk(network,&mut[]).unwrap().unwrap().bytes,1024);assert_eq!(c.poll_audio(pcm),Ok(None));
        c.bus_mut().emit(Trb::new(32,pcm_td,1<<24,(1<<24)|(2<<16)));
        assert_eq!(c.poll_audio(pcm),Ok(Some(192)));c.stop_audio(audio.id).unwrap();c.shutdown().unwrap();
    }
}

#[test]fn multiple_bulk_functions_keep_independent_dma_cancellation_and_retirement(){
    for cdc in [true,false] {
        let mut model=Model::new();model.storage=true;model.network=Some(cdc);model.audio=true;model.mixed=true;model.bulk_code=0;
        let mut c=Controller::initialize(model).unwrap();
        let disk=c.storage_devices()[0];let nic=c.ethernet_devices()[0];let audio=c.audio_devices()[0];
        assert_ne!(disk.id,nic.id);assert_ne!(disk.id,audio.id);assert_ne!(nic.id,audio.id);
        assert_eq!(c.counts(),(1,0));assert_eq!(c.bus_mut().requests.iter().filter(|(p,_)|p[0]==0&&p[1]==9).count(),1);
        assert_eq!(c.submit_bulk_out(disk.id,nic.interface.output.address,&[1;512]),Err(Error::Bounds));
        assert_eq!(c.submit_bulk_out(nic.id,disk.interface.output.address,&[1;512]),Err(Error::Bounds));
        c.start_audio(audio.id).unwrap();
        for cycle in 0..300 {
            let one=c.submit_bulk_out(disk.id,2,&[cycle as u8;512]).unwrap();let p1=c.bus_mut().last_bulk;
            let two=c.submit_bulk_out(nic.id,nic.interface.output.address,&[0xa5;1024]).unwrap();let p2=c.bus_mut().last_bulk;
            let pcm=c.submit_audio(audio.id,&[0x5a;192]).unwrap();let pa=c.bus_mut().last_bulk;
            let a=c.bus_mut().trb(p1).parameter;let b=c.bus_mut().trb(p2).parameter;let d=c.bus_mut().trb(pa).parameter;
            assert!(a+512<=b || b+1024<=a);assert!(a+512<=d || d+192<=a);assert!(b+1024<=d || d+192<=b);
            assert_eq!(&c.bus_mut().memory[(a-BASE) as usize..(a-BASE) as usize+512],&[cycle as u8;512]);
            assert_eq!(&c.bus_mut().memory[(b-BASE) as usize..(b-BASE) as usize+1024],&[0xa5;1024]);
            c.bus_mut().emit(Trb::new(32,p2,1<<24,(1<<24)|(12<<16)));
            assert_eq!(c.poll_bulk(two,&mut[]).unwrap().unwrap().bytes,1024);assert_eq!(c.poll_bulk(one,&mut[]),Ok(None));
            c.bus_mut().emit(Trb::new(32,pa,1<<24,(1<<24)|(2<<16)));assert_eq!(c.poll_audio(pcm),Ok(Some(192)));
            if cycle%2==0 {c.cancel_bulk(one).unwrap();}else{
                c.bus_mut().emit(Trb::new(32,p1,1<<24,(1<<24)|(4<<16)));assert_eq!(c.poll_bulk(one,&mut[]).unwrap().unwrap().bytes,512);
            }
        }
        let one=c.submit_bulk_in(disk.id,0x81,512).unwrap();let two=c.submit_ethernet_receive(nic.id,nic.interface.input.address,512).unwrap();
        c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
        assert_eq!(c.poll_bulk(one,&mut[0;512]),Err(Error::Disconnected));assert_eq!(c.poll_bulk(two,&mut[0;512]),Err(Error::Disconnected));
        assert!(c.storage_devices().is_empty()&&c.ethernet_devices().is_empty());
        c.bus_mut().regs[0x440/4]=(1<<17)|(1<<10)|3;c.bus_mut().emit(Trb::new(34,1<<24,0,0));c.poll(256,&mut Sink).unwrap();
        assert_eq!(c.storage_devices().len(),1);assert_eq!(c.ethernet_devices().len(),1);
        assert_ne!(disk.id,c.storage_devices()[0].id);assert_ne!(nic.id,c.ethernet_devices()[0].id);
        c.shutdown().unwrap();
    }
}

#[test]fn failed_slot_disable_keeps_multi_function_receipts_unpublished_until_halt(){
    let mut model=Model::new();model.storage=true;model.network=Some(true);model.bulk_code=0;
    let mut c=Controller::initialize(model).unwrap();let disk=c.storage_devices()[0];let nic=c.ethernet_devices()[0];
    let one=c.submit_bulk_in(disk.id,0x81,512).unwrap();let two=c.submit_ethernet_receive(nic.id,nic.interface.input.address,512).unwrap();
    c.bus_mut().fail_command=Some(10);c.bus_mut().regs[0x440/4]=1<<17;c.bus_mut().emit(Trb::new(34,1<<24,0,0));
    assert_eq!(c.poll(256,&mut Sink),Err(Error::Completion));assert_eq!(c.bus_mut().disabled,0);
    let before=c.bus_mut().doorbells;let mut bytes=[0xa5;512];
    assert_eq!(c.poll_bulk(one,&mut bytes),Err(Error::Controller));assert_eq!(c.poll_bulk(two,&mut bytes),Err(Error::Controller));
    assert_eq!(bytes,[0xa5;512]);assert_eq!(c.submit_bulk_in(disk.id,0x81,512),Err(Error::Controller));
    assert_eq!(c.bus_mut().doorbells,before);
    c.shutdown().unwrap();assert_eq!(c.poll_bulk(one,&mut bytes),Err(Error::Disconnected));assert_eq!(c.poll_bulk(two,&mut bytes),Err(Error::Disconnected));
    assert_eq!(bytes,[0xa5;512]);
}

#[test]
fn keyboard_accepts_input_when_optional_initial_setup_stalls() {
    for fault in [Fault::StallLed, Fault::StallIdle] {
        let mut model = Model::new();
        model.fault = fault;
        let mut c = Controller::initialize(model).unwrap();
        assert!(c.capabilities().keyboard);
        assert_eq!(c.bus_mut().resets, [(14,1), (16,1)]);
        c.shutdown().unwrap();
    }
}

#[test]
fn camera_exposure_priority_round_trips_through_the_control_terminal() {
    let mut model = Model::new();
    model.camera = Some(Camera { exposure_priority: 1, ..Camera::default() });
    model.regs[0x440 / 4] = 3 << 10 | 3;
    let mut controller = Controller::initialize(model).unwrap();
    let id = controller.video_devices().next().unwrap().0;
    assert_eq!(controller.dynamic_frame_rate(id), Ok(true));
    for enabled in [false, true] {
        controller.set_dynamic_frame_rate(id, enabled).unwrap();
        assert_eq!(controller.dynamic_frame_rate(id), Ok(enabled));
    }
    controller.bus_mut().camera.as_mut().unwrap().exposure_priority = 2;
    assert_eq!(controller.dynamic_frame_rate(id), Err(Error::Descriptor));
    controller.shutdown().unwrap();
    assert!(controller.video_devices().next().is_none());
    assert_eq!(controller.dynamic_frame_rate(id), Err(Error::Controller));
    assert_eq!(controller.set_dynamic_frame_rate(id, false), Err(Error::Controller));
}

#[test]
fn camera_stops_in_flight_transfers_before_releasing_stream_bandwidth() {
    let mut model=Model::new();
    model.camera=Some(Camera::default());
    model.regs[0x440/4]=3<<10|3;
    let mut controller=Controller::initialize(model).unwrap();
    let (id,mode)=controller.video_devices().map(|(id,modes)|(id,modes[0])).next().unwrap();
    for _ in 0..2 {
        controller.start_video(id,mode).unwrap();
        controller.stop_capture(id).unwrap();
        assert!(!controller.bus_mut().camera.as_ref().unwrap().streaming);
    }
    assert_eq!(controller.bus_mut().resets,[(15,3),(15,3)]);
    controller.shutdown().unwrap();
}

#[test]
fn camera_recovers_at_next_frame_boundary_after_transaction_loss() {
    exercise_camera_delivery(false);
}

#[test]
fn camera_does_not_publish_a_frame_when_rearming_fails() {
    exercise_camera_delivery(true);
}

fn exercise_camera_delivery(fail_refill: bool) {
    let mut model = Model::new();
    model.camera = Some(Camera::default());
    model.regs[0x440/4] = 3<<10 | 3;
    let mut controller = Controller::initialize(model).unwrap();
    let (id, modes) = controller.video_devices().next().unwrap();
    let mode = *modes.iter().find(|m| m.encoding == aluminos_usb::video::Encoding::Mjpeg).unwrap();
    controller.start_video(id, mode).unwrap();
    let bus = controller.bus_mut();
    let context = 0xd000 + 3*32 + 8;
    let ring = u64::from_le_bytes(bus.memory[context..context+8].try_into().unwrap()) & !15;
    for (index, (code, payload)) in [
        (13, &[2,0,0xff,0xd8][..]),
        (4, &[]),
        (13, &[2,2,0xff,0xd9]),
        (13, &[2,3,0xff,0xd8,0x42,0xff,0xd9]),
    ].into_iter().enumerate() {
        let ptr = ring + index as u64 * 16;
        let td = bus.trb(ptr);
        let offset = (td.parameter - BASE) as usize;
        bus.memory[offset..offset+payload.len()].copy_from_slice(payload);
        let residual = (td.status & 0x1ffff) - payload.len() as u32;
        bus.emit(Trb::new(32,ptr,code<<24 | residual,1<<24 | 3<<16));
    }
    controller.poll(256,&mut Sink).unwrap();
    assert!(controller.prepare_wait().unwrap(), "a drained xHCI event ring still has captured packets");
    let doorbells = controller.bus_mut().doorbells;
    let before = controller.bus_mut().camera.as_ref().unwrap().status_reads;
    if fail_refill {
        controller.bus_mut().camera.as_mut().unwrap().fail_refill = true;
        let result = controller.with_video_frame(id, |_| panic!("frame published before ring refill"));
        assert_eq!(result, Err(Error::Backend));
        controller.bus_mut().camera.as_mut().unwrap().fail_refill = false;
        controller.stop_capture(id).unwrap();
        controller.shutdown().unwrap();
        return;
    }
    let mut frame = vec![0xaa; 32];
    assert!(controller.exchange_video_frame(id, &mut frame).unwrap());
    assert_eq!(frame, [0xff,0xd8,0x42,0xff,0xd9]);
    assert_eq!(controller.bus_mut().camera.as_ref().unwrap().status_reads - before, 1);
    assert_eq!(controller.bus_mut().doorbells - doorbells, 1);
    assert!(!controller.exchange_video_frame(id, &mut frame).unwrap());
    assert_eq!(frame, [0xff,0xd8,0x42,0xff,0xd9]);
    let empty = ring + 4*16;
    let residual = controller.bus_mut().trb(empty).status & 0x1ffff;
    controller.bus_mut().emit(Trb::new(32, empty, 13<<24 | residual, 1<<24 | 3<<16));
    let ptr=ring+5*16;
    let rejected=Trb::new(32,ptr,3<<24 | 51,1<<24 | 3<<16);
    controller.bus_mut().emit(rejected);
    let doorbells = controller.bus_mut().doorbells;
    assert_eq!(controller.exchange_video_frame(id, &mut frame), Err(Error::Completion));
    assert_eq!(frame, [0xff,0xd8,0x42,0xff,0xd9]);
    assert_eq!(controller.bus_mut().doorbells - doorbells, 1, "the good buffer was returned before the error");
    let events=&controller.bus_mut().camera.as_ref().unwrap().rejected;
    assert_eq!(events.len(),1);
    assert_eq!((events[0].parameter,events[0].status),(ptr,rejected.status));
    controller.stop_capture(id).unwrap();
    controller.shutdown().unwrap();
}

#[test]
fn stale_camera_handle_cannot_consume_or_stop_replacement_stream() {
    let mut model = Model::new();
    model.camera = Some(Camera::default());
    model.regs[0x440 / 4] = (3 << 10) | 3;
    let mut controller = Controller::initialize(model).unwrap();
    let (old, modes) = controller.video_devices().next().unwrap();
    let mode = modes[0];
    controller.start_video(old, mode).unwrap();

    controller.bus_mut().regs[0x440 / 4] = 1 << 17;
    controller.bus_mut().emit(Trb::new(34, 1 << 24, 0, 0));
    controller.poll(256, &mut Sink).unwrap();
    assert!(controller.video_devices().next().is_none());

    controller.bus_mut().regs[0x440 / 4] = (1 << 17) | (3 << 10) | 3;
    controller.bus_mut().emit(Trb::new(34, 1 << 24, 0, 0));
    controller.poll(256, &mut Sink).unwrap();
    let (replacement, _) = controller.video_devices().next().unwrap();
    assert_ne!(replacement, old);
    controller.start_video(replacement, mode).unwrap();
    assert_eq!(controller.start_video(old, mode), Err(Error::Disconnected));
    assert_eq!(controller.read_video_frame(old), Err(Error::Disconnected));
    assert_eq!(controller.stop_capture(old), Err(Error::Disconnected));
    assert!(controller.bus_mut().camera.as_ref().unwrap().streaming);
    controller.stop_capture(replacement).unwrap();
    controller.shutdown().unwrap();
}

#[test]
fn non_ethernet_cdc_mbim_modem_is_retained_without_failing_controller() {
    // Composite cellular modem (e.g., Quectel EM05-CN): vendor-specific + CDC-MBIM (2, 0x0e, 0) + CDC-Data (10, 0, 0).
    let mut cfg = vec![
        9, 2, 0, 0, 3, 1, 0, 0x80, 50,
        // If 0: Vendor-specific
        9, 4, 0, 0, 0, 0xff, 0, 0, 0,
        // If 1: CDC-MBIM Communications (class 2, subclass 0x0e, protocol 0)
        9, 4, 1, 0, 1, 2, 0x0e, 0, 0,
        7, 5, 0x82, 3, 16, 0, 9,
        // If 2: CDC-Data (class 10, subclass 0, protocol 0)
        9, 4, 2, 0, 0, 10, 0, 0, 0,
    ];
    let len = (cfg.len() as u16).to_le_bytes();
    cfg[2..4].copy_from_slice(&len);
    let mut model = Model::new();
    model.custom_config = Some(cfg);
    let mut controller = Controller::initialize(model).unwrap();
    assert_eq!(controller.counts(), (1, 0));
    assert!(controller.ethernet_devices().is_empty());
    controller.poll(256, &mut Sink).unwrap();
    controller.shutdown().unwrap();
}
