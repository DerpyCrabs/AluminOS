use std::collections::VecDeque;
use aluminos_usb::{Error,Result,bot::*,configuration::Configuration};
fn config()->Vec<u8> {vec![9,2,32,0,1,1,0,0x80,50,9,4,3,0,2,8,6,0x50,0,7,5,0x81,2,0,2,0,7,5,2,2,0,2,0]}
fn interface()->Interface {Interface::parse(&Configuration::parse(&config()).unwrap(),3).unwrap()}
fn csw(tag:u32,residue:u32,status:u8)->Vec<u8> {
    let mut b=b"USBS".to_vec();b.extend(tag.to_le_bytes());b.extend(residue.to_le_bytes());b.push(status);b
}
fn transferred(bytes:usize)->Result<TransferResult>{Ok(TransferResult{bytes,stalled:false})}
fn stalled(bytes:usize)->Result<TransferResult>{Ok(TransferResult{bytes,stalled:true})}
enum Step {
    Control([u8;8],Vec<u8>,Result<usize>),
    In(u8,usize,Vec<u8>,Result<TransferResult>),
    Out(u8,Vec<u8>,Result<TransferResult>),
    Clear(u8,Result<()>),
}
struct Script(VecDeque<Step>);
impl Script {fn new(steps:Vec<Step>)->Self{Self(steps.into())}fn done(&self){assert!(self.0.is_empty(),"unconsumed device operations");}}
impl Transport for Script {
    fn control(&mut self,setup:[u8;8],data:&mut[u8])->Result<usize>{
        let Some(Step::Control(expected,reply,result))=self.0.pop_front() else {panic!("unexpected control")};
        assert_eq!(setup,expected);assert!(reply.len()<=data.len());data[..reply.len()].copy_from_slice(&reply);result
    }
    fn bulk_in(&mut self,ep:u8,data:&mut[u8])->Result<TransferResult>{
        let Some(Step::In(expected,size,reply,result))=self.0.pop_front() else {panic!("unexpected bulk IN")};
        assert_eq!((ep,data.len()),(expected,size));assert!(reply.len()<=data.len());data[..reply.len()].copy_from_slice(&reply);result
    }
    fn bulk_out(&mut self,ep:u8,data:&[u8])->Result<TransferResult>{
        let Some(Step::Out(expected,bytes,result))=self.0.pop_front() else {panic!("unexpected bulk OUT")};
        assert_eq!(ep,expected);assert_eq!(data,bytes);result
    }
    fn clear_halt(&mut self,ep:u8)->Result<()> {
        let Some(Step::Clear(expected,result))=self.0.pop_front() else {panic!("unexpected clear HALT")};assert_eq!(ep,expected);result
    }
}
fn discover(max:u8,mut steps:Vec<Step>)->(Device,Script) {
    steps.insert(0,Step::Control([0xa1,0xfe,0,0,3,0,1,0],vec![max],Ok(1)));
    let mut script=Script::new(steps);let device=Device::discover(&mut script,interface()).unwrap();(device,script)
}
fn command(tag:u32,lun:u8,cdb:&[u8],length:u32,incoming:bool)->Step {
    Step::Out(2,command_wrapper(tag,lun,cdb,length,incoming).unwrap().to_vec(),transferred(31))
}
fn status(tag:u32,residue:u32,value:u8)->Step {Step::In(0x81,13,csw(tag,residue,value),transferred(13))}
#[test]fn interface_requires_scsi_bot_and_opposite_bulk_endpoints() {
    assert_eq!(interface().input.context_index(),3);assert_eq!(interface().output.context_index(),4);
    for (offset,value) in [(14,3),(15,5),(16,0x62),(28,3),(27,0x82)] {
        let mut bytes=config();bytes[offset]=value;
        assert!(Configuration::parse(&bytes).and_then(|c|Interface::parse(&c,3)).is_err());
    }
    assert!(Interface::parse(&Configuration::parse(&config()).unwrap(),0).is_err());
    let mut bytes=config();bytes[27]=3;
    assert_eq!(Interface::parse(&Configuration::parse(&bytes).unwrap(),3).unwrap().output.address,3);
}
#[test]fn command_wire_bytes_are_little_endian_and_padding_is_zero() {
    let cbw=command_wrapper(0x12345678,15,&[0x28,0,1],512,true).unwrap();
    assert_eq!(&cbw[..18],&[0x55,0x53,0x42,0x43,0x78,0x56,0x34,0x12,0,2,0,0,0x80,15,3,0x28,0,1]);
    assert!(cbw[18..].iter().all(|b|*b==0));
    for length in 0..=32 {assert_eq!(command_wrapper(1,0,&vec![0;length],0,false).is_ok(),(1..=16).contains(&length));}
    for lun in 0..=255 {assert_eq!(command_wrapper(1,lun,&[0],0,false).is_ok(),lun<=15);}
}
#[test]fn status_rejects_bad_lengths_signature_tag_status_and_residue() {
    let good=csw(0x12345678,3,0);
    assert_eq!(status_wrapper(&good,0x12345678,8,5),Ok(Completion{status:Status::Passed,processed:5}));
    for length in 0..13 {assert!(status_wrapper(&good[..length],0x12345678,8,5).is_err());}
    let mut extra=good.clone();extra.push(0);assert!(status_wrapper(&extra,0x12345678,8,5).is_err());
    for index in 0..8 {for bit in 0..8 {let mut bad=good.clone();bad[index]^=1<<bit;assert!(status_wrapper(&bad,0x12345678,8,5).is_err());}}
    for status_byte in 2..=255 {assert!(status_wrapper(&csw(1,0,status_byte),1,0,0).is_err());}
    for requested in 0..32 {for actual in 0..=32 {for residue in 0..=32 {
        assert_eq!(status_wrapper(&csw(1,residue,0),1,requested,actual).is_ok(),residue<=requested && actual<=requested as usize && (requested-residue.min(requested)) as usize<=actual);
    }}}
}
#[test]fn max_lun_stall_is_single_lun_but_malformed_reply_is_not() {
    let setup=[0xa1,0xfe,0,0,3,0,1,0];
    let mut t=Script::new(vec![Step::Control(setup,vec![],Err(Error::Stall))]);
    assert_eq!(Device::discover(&mut t,interface()).unwrap().max_lun(),0);t.done();
    for (reply,result) in [(vec![],Ok(0)),(vec![16],Ok(1)),(vec![0],Ok(2)),(vec![],Err(Error::Timeout))] {
        let mut t=Script::new(vec![Step::Control(setup,reply,result)]);assert!(Device::discover(&mut t,interface()).is_err());t.done();
    }
}
#[test]fn no_data_read_write_and_multiple_luns_have_sequential_tags() {
    let (mut d,mut t)=discover(2,vec![command(1,0,&[0],0,false),status(1,0,0),
        command(2,1,&[0x28],4,true),Step::In(0x81,4,vec![1,2,3,4],transferred(4)),status(2,0,0),
        command(3,2,&[0x2a],4,false),Step::Out(2,vec![5,6,7,8],transferred(4)),status(3,0,0)]);
    assert_eq!(d.execute(&mut t,0,&[0],Data::None).unwrap().processed,0);
    let mut bytes=[0;4];assert_eq!(d.execute(&mut t,1,&[0x28],Data::In(&mut bytes)).unwrap().processed,4);assert_eq!(bytes,[1,2,3,4]);
    assert_eq!(d.execute(&mut t,2,&[0x2a],Data::Out(&[5,6,7,8])).unwrap().processed,4);assert!(!d.needs_recovery());t.done();
}
#[test]fn short_read_uses_residue_and_failed_command_does_not_desynchronize() {
    let (mut d,mut t)=discover(0,vec![command(1,0,&[0x12],8,true),Step::In(0x81,8,vec![1,2,3],transferred(3)),status(1,5,1),command(2,0,&[3],0,false),status(2,0,0)]);
    let mut bytes=[0;8];assert_eq!(d.execute(&mut t,0,&[0x12],Data::In(&mut bytes)),Ok(Completion{status:Status::Failed,processed:3}));
    assert!(!d.needs_recovery());d.execute(&mut t,0,&[3],Data::None).unwrap();t.done();
}
#[test]fn data_stall_is_cleared_before_status_and_csw_stall_retried_once() {
    for incoming in [false,true] {
        let ep=if incoming{0x81}else{2};let data_step=if incoming{Step::In(ep,4,vec![1,2],stalled(2))}else{Step::Out(ep,vec![1,2,3,4],stalled(2))};
        let (mut d,mut t)=discover(0,vec![command(1,0,&[0],4,incoming),data_step,Step::Clear(ep,Ok(())),
            Step::In(0x81,13,vec![],stalled(0)),Step::Clear(0x81,Ok(())),status(1,2,1)]);
        let mut bytes=[1,2,3,4];let data=if incoming{Data::In(&mut bytes)}else{Data::Out(&bytes)};
        assert_eq!(d.execute(&mut t,0,&[0],data).unwrap().processed,2);t.done();
    }
}
#[test]fn invalid_commands_do_not_publish_or_poison_transport() {
    let (mut d,mut t)=discover(0,vec![]);
    assert_eq!(d.execute(&mut t,1,&[0],Data::None),Err(Error::Bounds));
    assert_eq!(d.execute(&mut t,0,&[],Data::None),Err(Error::Bounds));assert!(!d.needs_recovery());t.done();
}
#[test]fn malformed_or_phase_error_status_blocks_commands_until_ordered_reset() {
    for reply in [csw(1,0,2),csw(99,0,0),csw(1,1,0)] {
        let (mut d,mut t)=discover(0,vec![command(1,0,&[0],0,false),Step::In(0x81,13,reply,transferred(13)),
            Step::Control([0x21,0xff,0,0,3,0,0,0],vec![],Ok(0)),Step::Clear(0x81,Ok(())),Step::Clear(2,Ok(())),command(2,0,&[0],0,false),status(2,0,0)]);
        assert_eq!(d.execute(&mut t,0,&[0],Data::None),Err(Error::Completion));assert!(d.needs_recovery());
        assert_eq!(d.execute(&mut t,0,&[0],Data::None),Err(Error::Busy));
        d.recover(&mut t).unwrap();d.execute(&mut t,0,&[0],Data::None).unwrap();t.done();
    }
}
#[test]fn command_stall_short_or_timeout_never_replays_a_write() {
    for result in [stalled(0),transferred(30),Err(Error::Timeout),Err(Error::Disconnected)] {
        let (mut d,mut t)=discover(0,vec![Step::Out(2,command_wrapper(1,0,&[0x2a],4,false).unwrap().to_vec(),result)]);
        assert!(d.execute(&mut t,0,&[0x2a],Data::Out(&[1;4])).is_err());assert!(d.needs_recovery());
        assert_eq!(d.execute(&mut t,0,&[0x2a],Data::Out(&[1;4])),Err(Error::Busy));t.done();
    }
}
#[test]fn second_csw_stall_and_failed_recovery_remain_blocked() {
    for fail_at in 0..3 {
        let mut steps=vec![command(1,0,&[0],0,false),Step::In(0x81,13,vec![],stalled(0)),Step::Clear(0x81,Ok(())),Step::In(0x81,13,vec![],stalled(0))];
        steps.push(Step::Control([0x21,0xff,0,0,3,0,0,0],vec![],if fail_at==0{Err(Error::Timeout)}else{Ok(0)}));
        if fail_at>=1 {steps.push(Step::Clear(0x81,if fail_at==1{Err(Error::Timeout)}else{Ok(())}));}
        if fail_at==2 {steps.push(Step::Clear(2,Err(Error::Timeout)));}
        let (mut d,mut t)=discover(0,steps);assert!(d.execute(&mut t,0,&[0],Data::None).is_err());
        assert_eq!(d.recover(&mut t),Err(Error::Timeout));assert!(d.needs_recovery());
        assert_eq!(d.execute(&mut t,0,&[0],Data::None),Err(Error::Busy));t.done();
    }
}
#[test]fn incomplete_or_impossible_transport_counts_do_not_publish_success() {
    for length in [0,12,14] {
        let (mut d,mut t)=discover(0,vec![command(1,0,&[0],0,false),Step::In(0x81,13,csw(1,0,0),transferred(length))]);
        assert!(d.execute(&mut t,0,&[0],Data::None).is_err());assert!(d.needs_recovery());t.done();
    }
    for incoming in [false,true] {
        let step=if incoming{Step::In(0x81,4,vec![],transferred(5))}else{Step::Out(2,vec![0;4],transferred(3))};
        let (mut d,mut t)=discover(0,vec![command(1,0,&[0],4,incoming),step]);let mut bytes=[0;4];
        let data=if incoming{Data::In(&mut bytes)}else{Data::Out(&bytes)};
        assert!(d.execute(&mut t,0,&[0],data).is_err());assert!(d.needs_recovery());t.done();
    }
}
#[test]fn failed_data_halt_clear_blocks_status_and_new_commands() {
    let (mut d,mut t)=discover(0,vec![command(1,0,&[0x28],4,true),Step::In(0x81,4,vec![],stalled(0)),Step::Clear(0x81,Err(Error::Timeout))]);
    assert_eq!(d.execute(&mut t,0,&[0x28],Data::In(&mut[0;4])),Err(Error::Timeout));
    assert!(d.needs_recovery());t.done();
}

struct AsyncScript {script:Script,next:u64,pending:Option<(u64,Result<TransferResult>,Vec<u8>)>,delay:usize,polls:usize,cancel_fails:bool}
impl AsyncScript {
    fn new(script:Script)->Self{Self{script,next:0,pending:None,delay:0,polls:0,cancel_fails:false}}
    fn queued(&mut self,result:Result<TransferResult>,bytes:Vec<u8>)->Result<u64>{
        assert!(self.pending.is_none());self.next+=1;self.pending=Some((self.next,result,bytes));self.delay=2;Ok(self.next)
    }
}
impl Transport for AsyncScript {
    fn control(&mut self,s:[u8;8],b:&mut[u8])->Result<usize>{self.script.control(s,b)}
    fn clear_halt(&mut self,ep:u8)->Result<()>{assert!(self.pending.is_none());self.script.clear_halt(ep)}
    fn bulk_in(&mut self,_:u8,_:&mut[u8])->Result<TransferResult>{panic!("async BOT called blocking IN")}
    fn bulk_out(&mut self,_:u8,_:&[u8])->Result<TransferResult>{panic!("async BOT called blocking OUT")}
}
impl AsyncTransport for AsyncScript {
    type Token=u64;
    fn submit_in(&mut self,ep:u8,length:usize)->Result<u64>{let mut b=vec![0;length];let result=self.script.bulk_in(ep,&mut b);self.queued(result,b)}
    fn submit_out(&mut self,ep:u8,b:&[u8])->Result<u64>{let result=self.script.bulk_out(ep,b);self.queued(result,vec![])}
    fn poll_transfer(&mut self,token:u64,b:&mut[u8])->Result<Option<TransferResult>>{
        self.polls+=1;assert_eq!(self.pending.as_ref().unwrap().0,token);
        if self.delay>0 {self.delay-=1;return Ok(None);}
        let (_,result,bytes)=self.pending.take().unwrap();let result=result?;
        assert_eq!(b.len(),bytes.len());b.copy_from_slice(&bytes);Ok(Some(result))
    }
    fn deadline(&self,token:u64)->Result<u64>{assert_eq!(self.pending.as_ref().unwrap().0,token);Ok(token*1000)}
    fn cancel(&mut self,token:u64)->Result<()>{assert_eq!(self.pending.as_ref().unwrap().0,token);if self.cancel_fails{return Err(Error::Controller);}self.pending=None;Ok(())}
}
fn advance(d:&mut AsyncDevice<u64>,t:&mut AsyncScript)->Result<Option<Reply>>{
    let polls=t.polls;let result=d.poll(t);assert_eq!(t.polls,polls+1,"one BOT poll spun");result
}
fn reply(d:&mut AsyncDevice<u64>,t:&mut AsyncScript)->Result<Reply>{
    for _ in 0..30 {if let Some(reply)=advance(d,t)? {return Ok(reply);}}panic!("BOT state machine did not finish")
}
#[test]fn async_commands_keep_owned_data_until_status_and_never_call_blocking_bulk(){
    let (d,t)=discover(2,vec![command(1,0,&[0],0,false),status(1,0,0),
        command(2,1,&[0x28],4,true),Step::In(0x81,4,vec![1,2,3,4],transferred(4)),status(2,0,0),
        command(3,2,&[0x2a],4,false),Step::Out(2,vec![5,6,7,8],transferred(4)),status(3,0,0)]);
    let mut d=AsyncDevice::new(d);let mut t=AsyncScript::new(t);
    for (lun,cdb,data,expected) in [(0,0,OwnedData::None,OwnedData::None),(1,0x28,OwnedData::In(vec![0;4]),OwnedData::In(vec![1,2,3,4])),(2,0x2a,OwnedData::Out(vec![5,6,7,8]),OwnedData::Out(vec![5,6,7,8]))] {
        d.start(&mut t,lun,&[cdb],data).unwrap();assert!(d.active());
        assert_eq!(d.deadline(&t).unwrap(),Some(t.next*1000));
        assert_eq!(d.start(&mut t,0,&[0],OwnedData::None),Err(Error::Busy));
        assert_eq!(advance(&mut d,&mut t),Ok(None));assert_eq!(advance(&mut d,&mut t),Ok(None));
        let result=reply(&mut d,&mut t).unwrap();assert_eq!(result.data,expected);assert_eq!(result.completion.status,Status::Passed);
        assert!(!d.active());assert!(!d.needs_recovery());assert_eq!(d.deadline(&t),Ok(None));
        assert_eq!(d.poll(&mut t),Err(Error::Bounds));
    }
    t.script.done();
}
#[test]fn async_stalls_preserve_clear_order_and_status_retry_bound(){
    for incoming in [false,true] {for twice in [false,true] {
        let ep=if incoming{0x81}else{2};
        let data=if incoming{Step::In(ep,4,vec![1,2],stalled(2))}else{Step::Out(ep,vec![1,2,3,4],stalled(2))};
        let (d,t)=discover(0,vec![command(1,0,&[0],4,incoming),data,Step::Clear(ep,Ok(())),
            Step::In(0x81,13,vec![],stalled(0)),Step::Clear(0x81,Ok(())),
            if twice{Step::In(0x81,13,vec![],stalled(0))}else{status(1,2,1)}]);
        let mut d=AsyncDevice::new(d);let mut t=AsyncScript::new(t);
        d.start(&mut t,0,&[0],if incoming{OwnedData::In(vec![0;4])}else{OwnedData::Out(vec![1,2,3,4])}).unwrap();
        let result=reply(&mut d,&mut t);
        if twice {assert_eq!(result,Err(Error::Completion));assert!(d.needs_recovery());}
        else{let result=result.unwrap();assert_eq!(result.completion,Completion{status:Status::Failed,processed:2});assert!(!d.needs_recovery());}
        t.script.done();
    }}
}
fn reset_steps()->Vec<Step>{vec![Step::Control([0x21,0xff,0,0,3,0,0,0],vec![],Ok(0)),Step::Clear(0x81,Ok(())),Step::Clear(2,Ok(()))]}
#[test]fn async_terminal_error_at_every_stage_never_replays_and_requires_reset(){
    for at in 0..3 {for error in [Error::Timeout,Error::Disconnected,Error::Completion] {
        let mut steps=vec![Step::Out(2,command_wrapper(1,0,&[0x2a],4,false).unwrap().to_vec(),if at==0{Err(error)}else{transferred(31)})];
        if at>=1{steps.push(Step::Out(2,vec![1;4],if at==1{Err(error)}else{transferred(4)}));}
        if at==2{steps.push(Step::In(0x81,13,vec![],Err(error)));}
        steps.extend(reset_steps());steps.extend([command(2,0,&[0],0,false),status(2,0,0)]);
        let (d,t)=discover(0,steps);let mut d=AsyncDevice::new(d);let mut t=AsyncScript::new(t);
        d.start(&mut t,0,&[0x2a],OwnedData::Out(vec![1;4])).unwrap();assert_eq!(reply(&mut d,&mut t),Err(error));
        assert!(!d.active());assert!(d.needs_recovery());assert_eq!(d.start(&mut t,0,&[0x2a],OwnedData::Out(vec![1;4])),Err(Error::Busy));
        d.recover(&mut t).unwrap();d.start(&mut t,0,&[0],OwnedData::None).unwrap();reply(&mut d,&mut t).unwrap();t.script.done();
    }}
}
#[test]fn async_cancel_at_every_stage_retains_failed_fence_and_requires_reset(){
    for at in 1..=3 {
        let mut steps=vec![command(1,0,&[0x2a],4,false)];
        if at>=2{steps.push(Step::Out(2,vec![1;4],transferred(4)));}
        if at==3{steps.push(status(1,0,0));}
        let (d,t)=discover(0,steps);let mut d=AsyncDevice::new(d);let mut t=AsyncScript::new(t);
        d.start(&mut t,0,&[0x2a],OwnedData::Out(vec![1;4])).unwrap();
        while t.next<at {assert_eq!(advance(&mut d,&mut t),Ok(None));}
        t.cancel_fails=true;assert_eq!(d.cancel(&mut t),Err(Error::Controller));assert!(d.active());
        assert_eq!(d.recover(&mut t),Err(Error::Busy));
        t.cancel_fails=false;d.cancel(&mut t).unwrap();assert!(!d.active());assert!(d.needs_recovery());
        assert_eq!(d.start(&mut t,0,&[0x2a],OwnedData::Out(vec![1;4])),Err(Error::Busy));t.script.done();
        t.script.0.extend(reset_steps());t.script.0.extend([command(2,0,&[0],0,false),status(2,0,0)]);
        d.recover(&mut t).unwrap();d.start(&mut t,0,&[0],OwnedData::None).unwrap();reply(&mut d,&mut t).unwrap();t.script.done();
    }
}
