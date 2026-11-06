use aluminos_hda::{Command, controller::{Controller, Fault, Transport, Width}};
use std::{cell::{Cell,RefCell},rc::Rc};

#[derive(Default)]
struct Observe { dropped:Cell<bool>, no_reply:Cell<bool>, stuck:Cell<bool>, writes:RefCell<Vec<u16>> }
struct Io {
    state:Rc<Observe>, registers:[u32;128], corb:[u32;256], rirb:[(u32,u32);256],
    self_clearing:bool, now:u64, published:bool, acquired:bool, corb_address:u64,
}
impl Io {
    fn new(state:Rc<Observe>)->Self {
        let mut registers=[0;128];registers[0]=1;registers[3]=1;
        registers[0x0e]=5;registers[0x4e]=0x70;registers[0x5e]=0x70;
        Self{state,registers,corb:[0;256],rirb:[(0,0);256],self_clearing:false,now:0,published:false,acquired:false,corb_address:0x1000}
    }
}
impl Drop for Io {fn drop(&mut self){self.state.dropped.set(true);}}
impl Transport for Io {
    fn read(&mut self,r:u16,_:Width)->Result<u32,Fault>{Ok(self.registers[r as usize])}
    fn write(&mut self,r:u16,w:Width,v:u32)->Result<(),Fault>{
        assert!(match w {Width::U8=>v<=255,Width::U16=>v<=65535,Width::U32=>true});
        self.state.writes.borrow_mut().push(r);
        if matches!(r,0x4c|0x5c) && v==0 && self.state.stuck.get(){return Ok(());}
        if matches!(r,0x4d|0x5d) {self.registers[r as usize]&=!v;return Ok(());}
        self.registers[r as usize]=if r==0x58 || (r==0x4a && self.self_clearing){0}else{v};
        if r==0x48 && self.registers[0x4c]&2!=0 {
            assert!(self.now>=621_000);
            assert!(self.published);self.published=false;
            assert_eq!(self.registers[0x5c],2);
            assert_eq!(self.registers[8]&0x101,1);
            self.registers[0x4a]=v;
            if !self.state.no_reply.get() {
                let count=match self.registers[0x5e]&3 {0=>2,1=>16,_=>256};
                let write=(self.registers[0x58]+1)%count;
                self.rirb[write as usize]=(0x10de009f,self.corb[v as usize]>>28);
                self.registers[0x58]=write;self.registers[0x5d]|=1;
            }
        }
        Ok(())
    }
    fn corb_reset_self_clears(&self)->bool{self.self_clearing}
    fn corb_address(&self)->u64{self.corb_address}
    fn rirb_address(&self)->u64{0x2000}
    fn write_command(&mut self,index:u16,word:u32)->Result<(),Fault>{self.corb[index as usize]=word;self.published=false;Ok(())}
    fn read_response(&mut self,index:u16)->Result<(u32,u32),Fault>{assert!(self.acquired);self.acquired=false;Ok(self.rirb[index as usize])}
    fn publish(&mut self){self.published=true;}
    fn acquire(&mut self){self.acquired=true;}
    fn now_ns(&self)->u64{self.now}
    fn wait(&mut self){self.now+=10_000;}
}
fn started(io:Io)->Controller<Io>{match Controller::start(io){Ok(c)=>c,Err((_,e))=>panic!("start: {e:?}")}}

#[test]
fn actual_controller_sequence_orders_dma_and_wraps_both_ring_sizes() {
    for caps in [0x10,0x20,0x40] {
        let state=Rc::new(Observe::default());let mut io=Io::new(state.clone());
        io.registers[0x4e]=caps; // RIRB remains 256; sizes need not match.
        let mut c=started(io);assert_eq!(c.codecs(),5);
        for _ in 0..600 {assert_eq!(c.execute(Command::parameter(2,0,0).unwrap()),Ok(0x10de009f));}
        assert!(!state.dropped.get());
        let io=match c.stop(){Ok(io)=>io,Err((_,e))=>panic!("stop: {e:?}")};
        assert_eq!(io.registers[0x4c]&2,0);assert_eq!(io.registers[0x5c]&2,0);
        drop(io);assert!(state.dropped.get());
    }
}

#[test]
fn timeout_never_reuses_a_late_response_and_still_allows_safe_stop() {
    let state=Rc::new(Observe::default());let mut c=started(Io::new(state.clone()));
    state.no_reply.set(true);
    let command=Command::parameter(0,0,0).unwrap();
    assert_eq!(c.execute(command),Err(Fault::Timeout(0x58)));
    state.no_reply.set(false);
    assert_eq!(c.execute(command),Err(Fault::Failed));
    assert!(!state.dropped.get());
    match c.stop(){Ok(io)=>drop(io),Err((_,e))=>panic!("stop: {e:?}")};
    assert!(state.dropped.get());
}

#[test]
fn failed_stop_and_accidental_drop_quarantine_dma_owners() {
    let state=Rc::new(Observe::default());let c=started(Io::new(state.clone()));
    state.stuck.set(true);
    let c=match c.stop(){Err((c,Fault::Timeout(0x4c)))=>c,_=>panic!("must retain active DMA")};
    drop(c);assert!(!state.dropped.get());
    let state=Rc::new(Observe::default());drop(started(Io::new(state.clone())));
    assert!(!state.dropped.get());
}

#[test]
fn invalid_dma_geometry_is_rejected_before_register_mutation() {
    for address in [0,1,0x2000,u64::MAX-127] {
        let state=Rc::new(Observe::default());let mut io=Io::new(state.clone());io.corb_address=address;
        match Controller::start(io){Err((_,Fault::Address))=>{},_=>panic!("invalid DMA geometry")};
        assert!(state.writes.borrow().is_empty());
        assert!(!state.dropped.get());
    }
    let state=Rc::new(Observe::default());let mut io=Io::new(state.clone());
    io.registers[0]=0;io.corb_address=1u64<<32;
    assert!(matches!(Controller::start(io),Err((_,Fault::Address))));
    assert!(state.writes.borrow().is_empty());
}

#[test]
fn self_clearing_corb_reset_does_not_require_a_latched_reset_bit() {
    let state=Rc::new(Observe::default());let mut io=Io::new(state);
    io.self_clearing=true;
    let mut c=started(io);
    assert_eq!(c.execute(Command::parameter(0,0,0).unwrap()),Ok(0x10de009f));
    assert!(c.stop().is_ok());
}
