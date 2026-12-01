use aluminos_hda::{Command, controller::{Controller, Fault, Transport, Width}};
use std::{cell::{Cell,RefCell},rc::Rc};

#[derive(Default)]
struct Observe { dropped:Cell<bool>, no_reply:Cell<bool>, stuck:Cell<bool>, writes:RefCell<Vec<u16>>, stream_stuck:Cell<bool>, stream_fault:Cell<bool>, position:Cell<u32>, elapsed:Cell<u64>, slow_copy:Cell<bool>, copied:Cell<usize> }
struct Io {
    state:Rc<Observe>, registers:[u32;1024], corb:[u32;256], rirb:[(u32,u32);256],
    self_clearing:bool, now:u64, published:bool, acquired:bool, corb_address:u64, pcm_address:u64,
}
impl Io {
    fn new(state:Rc<Observe>)->Self {
        let mut registers=[0;1024];registers[0]=1;registers[3]=1;
        registers[0x0e]=5;registers[0x4e]=0x70;registers[0x5e]=0x70;
        Self{state,registers,corb:[0;256],rirb:[(0,0);256],self_clearing:false,now:0,published:false,acquired:false,corb_address:0x1000,pcm_address:0x4000}
    }
}
impl Drop for Io {fn drop(&mut self){self.state.dropped.set(true);}}
impl Transport for Io {
    fn read(&mut self,r:u16,_:Width)->Result<u32,Fault>{
        if r==0xc4{return Ok(self.state.position.get());}
        if r>=0x80 && r%32==3 && self.state.stream_fault.get(){return Ok(0x18);}
        Ok(self.registers[r as usize])
    }
    fn write(&mut self,r:u16,w:Width,v:u32)->Result<(),Fault>{
        assert!(match w {Width::U8=>v<=255,Width::U16=>v<=65535,Width::U32=>true});
        self.state.writes.borrow_mut().push(r);
        if r>=0x80 && r%32==0 && v==0 && self.state.stream_stuck.get(){return Ok(());}
        if r>=0x80 && r%32==3 {self.registers[r as usize]&=!v;return Ok(());}
        if r>=0x80 && r%32==0 && v==2 {assert!(self.published);}
        if matches!(r,0x4c|0x5c) && v==0 && self.state.stuck.get(){return Ok(());}
        if matches!(r,0x4d|0x5d) {self.registers[r as usize]&=!v;return Ok(());}
        self.registers[r as usize]=if r==0x58 || (r==0x4a && self.self_clearing){0}else{v};
        if r==0x48 && self.registers[0x4c]&2!=0 {
            assert!(self.now>=621_000);
            assert!(self.published);self.published=false;
            assert_eq!(self.registers[0x5c],3);
            assert_eq!(self.registers[0x5d] & 1, 0, "previous reply still pending");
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
    fn now_ns(&self)->u64{self.now+self.state.elapsed.get()}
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

impl aluminos_hda::pcm::PlaybackTransport for Io {
    fn write_period(&mut self,index:u16,samples:&[i16])->Result<(),Fault>{
        assert!(index<4);assert_eq!(samples.len(),2048);self.state.copied.set(self.state.copied.get()+1);
        if self.state.slow_copy.get(){self.state.position.set(15000);self.state.elapsed.set(78_000_000);}
        Ok(())
    }
    fn playback_layout(&self)->aluminos_hda::pcm::Layout{
        aluminos_hda::pcm::Layout{bdl:0x3000,samples:self.pcm_address,period_bytes:4096,periods:4}
    }
    fn write_descriptor(&mut self,index:u16,bytes:[u8;16])->Result<(),Fault>{
        assert_eq!(self.registers[0xc0]&2,0);
        assert_eq!(u64::from_le_bytes(bytes[..8].try_into().unwrap()),0x4000+u64::from(index)*4096);
        assert_eq!(&bytes[8..],[0,16,0,0,1,0,0,0]);
        self.published=false;Ok(())
    }
}
fn playback(state:Rc<Observe>)->Controller<Io>{
    let mut io=Io::new(state);io.registers[0]=0x1201; // one output after two input streams
    io.registers[0xd0]=256;
    started(io)
}
#[test]
fn output_uses_discovered_engine_and_stops_before_returning_dma() {
    let state=Rc::new(Observe::default());let mut c=playback(state.clone());
    assert!(c.start_output(3).is_ok());
    assert_eq!(c.start_output(4),Err(Fault::Protocol(aluminos_hda::Error::Busy)));
    assert_eq!(c.output_position().unwrap().frames,0);
    let io=match c.stop(){Ok(io)=>io,Err((_,e))=>panic!("stop {e:?}")};
    assert_eq!(io.registers[0xc2],0x30);assert_eq!(io.registers[0xc8],16384);
    assert_eq!(io.registers[0xcc],3);assert_eq!(io.registers[0xd2],0x11);
    assert_eq!(io.registers[0xd8],0x3000);assert_eq!(io.registers[0xc0],0);
    let writes=state.writes.borrow();let stop=writes.iter().rposition(|&r|r==0xc0).unwrap();
    let rings=writes.iter().rposition(|&r|r==0x4c).unwrap();assert!(stop<rings);
}
#[test]
fn stuck_pcm_quarantines_all_dma_even_when_command_rings_could_stop() {
    let state=Rc::new(Observe::default());let mut c=playback(state.clone());
    c.start_output(1).unwrap();state.stream_stuck.set(true);
    assert!(matches!(c.stop(),Err((_,Fault::Timeout(0xc0)))));
    assert!(!state.dropped.get());
}
#[test]
fn underrun_invalidates_clock_but_keeps_stop_available() {
    let state=Rc::new(Observe::default());let mut c=playback(state.clone());
    c.start_output(1).unwrap();state.stream_fault.set(true);
    assert!(matches!(c.output_position(),Err(Fault::StreamState {status, ..}) if status & 0x18 != 0));
    assert_eq!(c.output_position(),Err(Fault::Failed));
    // Stream failure must not poison the separate command ring. Shutdown
    // still needs codec verbs to detach its converter and HDMI/DP route.
    assert_eq!(c.execute(Command::parameter(0,0,0).unwrap()),Ok(0x10de009f));
    assert!(c.stop().is_ok());
}

#[test]
fn playback_cannot_alias_live_command_dma() {
    let state=Rc::new(Observe::default());let mut io=Io::new(state.clone());
    io.registers[0]=0x1201;io.pcm_address=0x1000;
    let mut c=started(io);state.writes.borrow_mut().clear();
    assert_eq!(c.start_output(1),Err(Fault::Address));
    assert!(state.writes.borrow().is_empty());assert!(c.stop().is_ok());
}

#[test]
fn streaming_backpressure_and_late_copy_stop_without_reusing_stale_audio() {
    let state=Rc::new(Observe::default());let mut c=playback(state.clone());
    c.start_stream(1).unwrap();
    assert_eq!(c.try_write_period(&[0;2048]),Ok(false));assert_eq!(state.copied.get(),0);
    state.position.set(4096);state.elapsed.set(22_000_000);
    assert_eq!(c.try_write_period(&[1;2048]),Ok(true));assert_eq!(state.copied.get(),1);
    assert!(c.stop().is_ok());

    let state=Rc::new(Observe::default());let mut c=playback(state.clone());c.start_stream(1).unwrap();
    state.position.set(4096);state.elapsed.set(22_000_000);state.slow_copy.set(true);
    assert_eq!(c.try_write_period(&[1;2048]),Err(Fault::Io));
    let io=match c.stop(){Ok(io)=>io,Err((_,e))=>panic!("{e:?}")};assert_eq!(io.registers[0xc0]&2,0);
}

#[test]
fn priming_is_only_allowed_while_stopped_and_clock_exposes_next_period(){
    let state=Rc::new(Observe::default());let mut c=playback(state.clone());
    assert_eq!(c.prime_output(&[0;4]),Err(Fault::Address));
    c.prime_output(&[0;2048]).unwrap();assert_eq!(state.copied.get(),4);
    c.start_stream(1).unwrap();assert_eq!(c.prime_output(&[0;2048]),Err(Fault::Failed));
    let (position,next,writable)=c.stream_clock().unwrap();assert_eq!(position.frames,0);assert_eq!(next,4096);assert!(!writable);
    state.position.set(4096);state.elapsed.set(22_000_000);
    assert!(c.stream_clock().unwrap().2);assert!(c.try_write_period(&[1;2048]).unwrap());
    assert_eq!(c.stream_clock().unwrap().1,5120);
    c.stop_output().unwrap();c.prime_output(&[0;2048]).unwrap();assert_eq!(state.copied.get(),9);
    assert!(c.stop().is_ok());
}

#[test]
fn drained_playback_remains_valid_after_the_last_safe_refill_deadline() {
    let state=Rc::new(Observe::default());let mut c=playback(state.clone());
    c.start_stream(1).unwrap();
    state.position.set(3500*4);state.elapsed.set(73_000_000);
    assert_eq!(c.stream_clock(),Err(Fault::Io)); // Too late to start another period copy.
    assert_eq!(c.output_position().unwrap().frames,3500); // Already submitted audio is still valid.
    state.position.set(64);state.elapsed.set(86_000_000);
    assert_eq!(c.output_position(),Err(Fault::Io)); // Real exhaustion is still rejected.
    assert!(c.stop().is_ok());
}
