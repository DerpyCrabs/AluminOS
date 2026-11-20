//! A two-hub chain with a boot keyboard; consumes the controller's real TRBs.
use std::cell::Cell;
use aluminos_usb::{Result,controller::{Bus,Controller,MEMORY_BYTES},ring::Trb};
use aluminos_input::{Event,InputSink,Key,KeyState};
const BASE:u64=0x100000;
fn base(slot:usize)->usize {0x8000+slot*0x5000}
const KEYBOARD:[u8;34]=[9,2,34,0,1,1,0,0x80,50,9,4,0,0,1,3,1,1,0,9,0x21,0x11,1,0,1,0x22,63,0,7,5,0x81,3,8,0,10];
const HUB:[u8;25]=[9,2,25,0,1,1,0,0xe0,0,9,4,0,0,1,9,0,0,0,7,5,0x81,3,1,0,255];
struct Model {
    regs:Vec<u32>,memory:Vec<u8>,command:u64,event:usize,cycle:bool,now:Cell<u64>,
    routes:[Option<u32>;9],control:[u64;9],interrupt:[u64;9],pending:[Option<u64>;9],
    enabled:[bool;2],changes:[u8;2],disabled:Vec<u32>,reports:usize,
}
impl Model {
    fn new()->Self {
        let mut regs=vec![0;0x4000/4];
        for (o,v) in [(0,0x0100_0040),(4,0x0100_0008),(0x10,1),(0x14,0x2000),(0x18,0x1000),(0x44,1),(0x48,1),(0x440,(1<<10)|3)] {regs[o/4]=v;}
        Self{regs,memory:vec![0;MEMORY_BYTES],command:BASE+0x1000,event:0,cycle:true,now:Cell::new(0),routes:[None;9],control:[0;9],interrupt:[0;9],pending:[None;9],enabled:[false;2],changes:[1;2],disabled:Vec::new(),reports:0}
    }
    fn word(&self,o:usize)->u32 {u32::from_le_bytes(self.memory[o..o+4].try_into().unwrap())}
    fn trb(&self,address:u64)->Trb {let o=(address-BASE) as usize;Trb{parameter:u64::from(self.word(o))|(u64::from(self.word(o+4))<<32),status:self.word(o+8),control:self.word(o+12)}}
    fn next(&self,mut a:u64)->(u64,Trb,u64) {let mut t=self.trb(a);if t.kind()==6 {a=t.parameter;t=self.trb(a);}(a,t,a+16)}
    fn emit(&mut self,t:Trb) {
        let o=self.event*16;self.memory[o..o+8].copy_from_slice(&t.parameter.to_le_bytes());
        self.memory[o+8..o+12].copy_from_slice(&t.status.to_le_bytes());self.memory[o+12..o+16].copy_from_slice(&(t.control|u32::from(self.cycle)).to_le_bytes());
        self.event+=1;if self.event==256 {self.event=0;self.cycle=!self.cycle;}
    }
    fn command(&mut self) {
        let (address,t,next)=self.next(self.command);self.command=next;
        let mut slot=t.slot() as usize;
        match t.kind() {
            9=>{slot=(1..9).find(|&s|self.routes[s].is_none()).unwrap();self.routes[slot]=Some(u32::MAX);self.control[slot]=BASE+(base(slot)+0x2000) as u64;self.interrupt[slot]=BASE+(base(slot)+0x3000) as u64;},
            10=>{self.disabled.push(self.routes[slot].take().unwrap());self.pending[slot]=None;},
            11|12|13=>{
                let input=(t.parameter-BASE) as usize+32;
                if t.kind()==11 {
                    let route=self.word(input)&0xfffff;assert!(matches!(route,0|1|0x11));
                    self.routes[slot]=Some(route);
                    if route!=0 {assert!(self.enabled[usize::from(route==0x11)]);}
                }
                self.memory.copy_within(input..input+1024,base(slot));
            },_=>panic!("unexpected command {}",t.kind()),
        }
        self.emit(Trb::new(33,address,1<<24,(slot as u32)<<24));
    }
    fn control(&mut self,slot:usize) {
        let (_,t,next)=self.next(self.control[slot]);assert_eq!(t.kind(),2);
        let setup=t.parameter.to_le_bytes();let length=u16::from_le_bytes([setup[6],setup[7]]) as usize;
        let route=self.routes[slot].unwrap();let hub=route!=0x11;let which=usize::from(route==1);
        let status;
        if length!=0 {
            let (_,data,next)=self.next(next);assert_eq!(data.kind(),3);
            let offset=(data.parameter-BASE) as usize;
            if setup[0]&0x80!=0 {
                let mut device=[18,1,0x10,1,0,0,0,8,0,0,0,0,0,0,0,0,0,1];if hub {device[4]=9;}
                let port=[1|u8::from(self.enabled[which])*2,1,self.changes[which],0];
                let bytes:&[u8]=match (setup[0],setup[1],setup[3]) {
                    (0x80,6,1)=>&device,(0x80,6,2)=>if hub {&HUB}else{&KEYBOARD},
                    (0xa0,6,0x29) if hub=>&[9,0x29,1,0x0a,0,1,0,0,255],
                    (0xa3,0,0) if hub=>&port,_=>panic!("unexpected control IN {setup:?}"),
                };
                self.memory[offset..offset+length].copy_from_slice(&bytes[..length]);
            }else{assert!(!hub);assert_eq!(&setup[..4],&[0x21,9,0,2]);}
            let (a,t,next)=self.next(next);assert_eq!(t.kind(),4);status=a;self.control[slot]=next;
        }else{
            if setup[0]==0x23 {
                assert!(hub);assert_eq!(setup[4],1);
                match (setup[1],setup[2]) {
                    (3,8)=>{},(3,4)=>{self.enabled[which]=true;self.changes[which]|=16;},
                    (1,16..=20)=>self.changes[which]&=!(1<<(setup[2]-16)),_=>panic!("hub request {setup:?}"),
                }
            }
            let (a,t,next)=self.next(next);assert_eq!(t.kind(),4);status=a;self.control[slot]=next;
        }
        self.emit(Trb::new(32,status,1<<24,((slot as u32)<<24)|(1<<16)));
    }
    fn report(&mut self,slot:usize,bytes:&[u8]) {
        let address=self.pending[slot].take().unwrap();let t=self.trb(address);let o=(t.parameter-BASE) as usize;
        self.memory[o..o+bytes.len()].copy_from_slice(bytes);self.reports+=1;
        self.emit(Trb::new(32,address,(13<<24)|(t.status-bytes.len() as u32),((slot as u32)<<24)|(3<<16)));
    }
    fn root(&mut self,connected:bool) {
        self.regs[0x440/4]=(1<<17)|(1<<10)|u32::from(connected);
        if connected {self.enabled=[false;2];self.changes=[1;2];}
        self.emit(Trb::new(34,1<<24,1<<24,0));
    }
}
impl Bus for Model {
    fn base(&self)->u64{BASE}
    fn read_reg(&mut self,o:usize)->Result<u32>{Ok(self.regs[o/4])}
    fn write_reg(&mut self,o:usize,v:u32)->Result<()> {
        if o==0x440 {self.regs[o/4]&=!(v&0x00fe_0000);if v&16!=0 {self.regs[o/4]|=2 | (1<<10);}return Ok(());}
        if o==0x44 {self.regs[o/4]&=!v;return Ok(());}
        self.regs[o/4]=v;
        if o==0x40 {if v&2!=0{self.regs[o/4]=0;}self.regs[0x44/4]=u32::from(v&1==0);}
        if o==0x2000 {self.command();}
        if (0x2004..=0x2020).contains(&o) {
            let slot=(o-0x2000)/4;
            if v==1 {self.control(slot);} else {
                assert_eq!(v,3);let (address,_,next)=self.next(self.interrupt[slot]);self.interrupt[slot]=next;self.pending[slot]=Some(address);
                if self.routes[slot]!=Some(0x11) {
                    let i=usize::from(self.routes[slot]==Some(1));if self.changes[i]!=0 {self.report(slot,&[2]);}
                }
            }
        }
        Ok(())
    }
    fn read_word(&mut self,o:usize)->Result<u32>{Ok(self.word(o))}
    fn write_word(&mut self,o:usize,v:u32)->Result<()>{self.memory[o..o+4].copy_from_slice(&v.to_le_bytes());Ok(())}
    fn read_bytes(&mut self,o:usize,b:&mut[u8])->Result<()>{b.copy_from_slice(&self.memory[o..o+b.len()]);Ok(())}
    fn write_bytes(&mut self,o:usize,b:&[u8])->Result<()>{self.memory[o..o+b.len()].copy_from_slice(b);Ok(())}
    fn acquire(&mut self){} fn publish(&mut self){}
    fn now_ns(&self)->u64{let now=self.now.get();self.now.set(now+1_000_000);now}
}
#[derive(Default)]struct Sink(Vec<Event>);impl InputSink for Sink {fn batch(&mut self,e:&[Event]){self.0.extend_from_slice(e);}}
#[test]fn nested_hubs_clear_changes_before_rearming_and_address_child_routes() {
    let mut c=Controller::initialize(Model::new()).unwrap();assert!(c.capabilities().keyboard);assert_eq!(c.counts(),(3,0));
    assert_eq!(&c.bus_mut().routes[1..4],&[Some(0),Some(1),Some(0x11)]);
    assert_eq!(c.bus_mut().changes,[0,0]);assert_eq!(c.bus_mut().reports,0);
    c.shutdown().unwrap();
}
#[test]fn repeated_branch_removal_releases_keys_and_disables_descendants_first() {
    let mut c=Controller::initialize(Model::new()).unwrap();let mut sink=Sink::default();
    for cycle in 0..32 {
        c.bus_mut().report(3,&[0,0,4,0,0,0,0,0]);c.poll(256,&mut sink).unwrap();
        assert_eq!(sink.0.pop(),Some(Event::Key{key:Key::Us('a'),state:KeyState::Pressed}));
        c.bus_mut().root(false);c.poll(256,&mut sink).unwrap();
        assert_eq!(sink.0.pop(),Some(Event::Key{key:Key::Us('a'),state:KeyState::Released}));
        assert_eq!(&c.bus_mut().disabled[cycle*3..],&[0x11,1,0]);
        assert!(!c.capabilities().keyboard);c.bus_mut().root(true);c.poll(256,&mut sink).unwrap();
        assert_eq!(c.counts(),(((cycle+2)*3) as u64,((cycle+1)*3) as u64));assert!(c.capabilities().keyboard);
    }
    c.shutdown().unwrap();
}

#[test]
fn boot_rescan_finds_late_usb2_hub_with_speed_reported_after_reset() {
    let mut model=Model::new();
    model.regs[0x440/4]=0;
    let mut controller=Controller::initialize(model).unwrap();
    controller.bus_mut().regs[0x440/4]=1;
    controller.refresh_ports().unwrap();
    assert!(controller.capabilities().keyboard);
    controller.refresh_ports().unwrap();
    assert_eq!(controller.counts(),(3,0));
}
