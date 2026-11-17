use aluminos_usb::{Error,configuration::Configuration,uas::{self,Interface,Mode,Receipt,Status,Task}};
fn config(super_speed:bool,order:[u8;4])->Vec<u8>{
    let mut b=vec![9,2,0,0,1,1,0,0x80,0,9,4,0,0,4,8,6,0x62,0];
    for pipe in order {
        let address=match pipe{1=>5,2=>0x86,3=>0x87,4=>8,_=>unreachable!()};
        b.extend([7,5,address,2,0,if super_speed{4}else{2},0]);
        if super_speed{b.extend([6,48,15,if pipe==1{0}else{4},0,0]);}
        b.extend([4,0x24,pipe,0]);
    }
    let n=(b.len() as u16).to_le_bytes();b[2..4].copy_from_slice(&n);b
}
#[test]fn pipe_usage_follows_actual_endpoints_in_any_order(){
    for super_speed in [false,true] {for order in [[1,2,3,4],[4,3,2,1],[2,4,1,3]]{
        let bytes=config(super_speed,order);let c=Configuration::parse(&bytes).unwrap();
        let i=Interface::parse(&c,0,0).unwrap();
        assert_eq!([i.command.address,i.status.address,i.input.address,i.output.address],[5,0x86,0x87,8]);
        assert_eq!(i.mode,if super_speed{Mode::SuperSpeed{streams:16}}else{Mode::HighSpeed});
        assert_eq!(c.interfaces[0].endpoint_extra.len(),4);
    }}
}
#[test]fn bad_usage_missing_duplicate_direction_and_stream_topology_fail(){
    for super_speed in [false,true] {
        let good=config(super_speed,[1,2,3,4]);let stride=if super_speed{17}else{11};let usage=18+stride-4;
        for (offset,value) in [(usage+2,0),(usage+2,5),(usage+3,1),(usage+stride+2,1),(20,0x85),(21,3)] {
            let mut bad=good.clone();bad[offset]=value;
            assert!(Configuration::parse(&bad).and_then(|c|Interface::parse(&c,0,0)).is_err(),"offset {offset}");
        }
        // A usage descriptor before the first endpoint must not be assigned to it.
        let mut bad=good.clone();let d:Vec<_>=bad.drain(usage..usage+4).collect();bad.splice(18..18,d);
        assert!(Interface::parse(&Configuration::parse(&bad).unwrap(),0,0).is_err());
        let mut bad=good.clone();bad[usage+1]=0x25;
        assert!(Interface::parse(&Configuration::parse(&bad).unwrap(),0,0).is_err());
        if super_speed {
            for offset in [28,45,62,79] {
                let mut bad=good.clone();bad[offset]=if offset==28{4}else{0};
                assert!(Interface::parse(&Configuration::parse(&bad).unwrap(),0,0).is_err());
            }
        }
    }
}
#[test]fn command_and_task_units_use_big_endian_tags_and_lun_addressing(){
    for tag in [1,16,255,256,65535] {for lun in [0,1,15,255]{
        let cdb=[0x88,0,0,0,0,0,0,0,0,7,0,0,0,1,0,0];
        let c=uas::command(tag,lun,&cdb).unwrap();assert_eq!(c[0],1);assert_eq!(&c[2..4],&tag.to_be_bytes());
        assert_eq!(&c[8..16],&[0,lun,0,0,0,0,0,0]);assert_eq!(&c[16..],&cdb);
        assert!(c[4..8].iter().all(|b|*b==0));
        let t=uas::task(tag,lun,Task::LogicalUnitReset).unwrap();assert_eq!(t[0],5);assert_eq!(t[4],8);assert_eq!(&t[2..4],&tag.to_be_bytes());assert_eq!(t[9],lun);
    }}
    let t=uas::task(0x1234,9,Task::Abort{tag:0xabcd}).unwrap();assert_eq!(&t[4..8],&[1,0,0xab,0xcd]);
    for cdb in [&[][..],&[0;17][..]] {assert_eq!(uas::command(1,0,cdb),Err(Error::Bounds));}
    assert_eq!(uas::command(0,0,&[0]),Err(Error::Bounds));
    for task in [Task::Abort{tag:0},Task::Abort{tag:2}]{assert_eq!(uas::task(2,0,task),Err(Error::Bounds));}
    assert_eq!(uas::task(0,0,Task::LogicalUnitReset),Err(Error::Bounds));
}
#[test]fn status_length_reserved_fields_and_tag_are_checked_before_use(){
    for id in [6,7]{let b=[id,0,0x12,0x34];assert_eq!(Receipt::for_tag(&b,0x1234).unwrap().status,if id==6{Status::ReadReady}else{Status::WriteReady});}
    let mut b=vec![3,0,0x12,0x34,0,0,2,0,0,0,0,0,0,0,0,18];b.extend([0x70,0,5,0,0,0,0,10,0,0,0,0,0x20,0,0,0,0,0]);
    assert_eq!(Receipt::for_tag(&b,0x1234).unwrap().status,Status::Sense{qualifier:0,status:2,sense:&b[16..]});
    for n in 0..b.len(){assert!(Receipt::parse(&b[..n]).is_err(),"truncated at {n}");}
    let mut extra=b.clone();extra.push(0);assert!(Receipt::parse(&extra).is_err());
    for offset in [1,7,8,9,10,11,12,13,14,15]{let mut bad=b.clone();bad[offset]^=1;assert!(Receipt::parse(&bad).is_err(),"offset {offset}");}
    assert!(Receipt::for_tag(&b,0x1235).is_err());b[2]=0;b[3]=0;assert!(Receipt::parse(&b).is_err());
    for code in [0,2,4,5,8,9,10,255]{let b=[4,0,0,7,1,2,3,code];assert_eq!(Receipt::parse(&b).unwrap().status,Status::Response{additional:[1,2,3],code});}
    for id in [0,1,2,5,8,255]{assert!(Receipt::parse(&[id,0,0,1]).is_err());}
}

use aluminos_usb::{bot::{OwnedData,TransferResult},uas::{Device,Transport}};
use std::collections::BTreeMap;
struct Packet {endpoint:u8,stream:u16,bytes:Vec<u8>,incoming:bool,receipt:Option<Result<TransferResult,Error>>}
#[derive(Default)]struct Wire {next:u64,packets:BTreeMap<u64,Packet>,polls:usize,cancelled:Vec<u64>,fail_cancel:bool}
impl Wire {
    fn add(&mut self,endpoint:u8,stream:u16,bytes:Vec<u8>,incoming:bool)->u64{
        assert!(!self.packets.values().any(|p|p.endpoint==endpoint && p.stream==stream),"overlapping lane submission");
        self.next+=1;self.packets.insert(self.next,Packet{endpoint,stream,bytes,incoming,receipt:None});self.next
    }
    fn token(&self,ep:u8,stream:u16)->u64{*self.packets.iter().find(|(_,p)|p.endpoint==ep && p.stream==stream).unwrap().0}
    fn finish(&mut self,ep:u8,stream:u16,bytes:Option<&[u8]>){
        let k=self.token(ep,stream);let p=self.packets.get_mut(&k).unwrap();let n=bytes.map_or(p.bytes.len(),<[u8]>::len);
        if let Some(b)=bytes{assert!(b.len()<=p.bytes.len());p.bytes[..b.len()].copy_from_slice(b);}
        p.receipt=Some(Ok(TransferResult{bytes:n,stalled:false}));
    }
}
impl Transport for Wire {
    type Token=u64;
    fn clear_halt(&mut self,_:u8)->Result<(),Error>{Ok(())}
    fn submit_in(&mut self,e:u8,s:u16,n:usize)->Result<u64,Error>{Ok(self.add(e,s,vec![0;n],true))}
    fn submit_out(&mut self,e:u8,s:u16,b:&[u8])->Result<u64,Error>{Ok(self.add(e,s,b.to_vec(),false))}
    fn poll(&mut self,k:u64,b:&mut[u8])->Result<Option<TransferResult>,Error>{
        self.polls+=1;let p=self.packets.get(&k).ok_or(Error::Bounds)?;
        let Some(receipt)=p.receipt else{return Ok(None);};let p=self.packets.remove(&k).unwrap();
        let receipt=receipt?;if p.incoming{b[..receipt.bytes].copy_from_slice(&p.bytes[..receipt.bytes]);}Ok(Some(receipt))
    }
    fn cancel(&mut self,k:u64)->Result<(),Error>{if self.fail_cancel{return Err(Error::Timeout);}self.packets.remove(&k).ok_or(Error::Bounds)?;self.cancelled.push(k);Ok(())}
    fn deadline(&self,k:u64)->Result<u64,Error>{self.packets.get(&k).map(|_|k+1000).ok_or(Error::Bounds)}
}
fn device(super_speed:bool)->Device<u64>{let b=config(super_speed,[1,2,3,4]);Device::new(Interface::parse(&Configuration::parse(&b).unwrap(),0,0).unwrap()).unwrap()}
fn good(tag:u16)->[u8;16]{let mut b=[0;16];b[0]=3;b[2..4].copy_from_slice(&tag.to_be_bytes());b}
#[test]fn asynchronous_streamed_commands_require_both_data_and_status_in_either_order(){
    let mut d=device(true);let mut w=Wire::default();
    let a=d.start(&mut w,0,&[0x88],OwnedData::In(vec![0;512])).unwrap();
    assert_eq!(d.start(&mut w,1,&[0x8a],OwnedData::Out(vec![8;512])),Err(Error::Busy));
    w.finish(5,0,None);assert!(d.poll(&mut w,a).unwrap().is_none());
    let b=d.start(&mut w,1,&[0x8a],OwnedData::Out(vec![8;512])).unwrap();assert_ne!(a.tag(),b.tag());
    w.finish(5,0,None);assert!(d.poll(&mut w,b).unwrap().is_none());assert_eq!(d.active(),2);
    w.finish(0x86,a.tag(),Some(&good(a.tag())));
    for _ in 0..4{let before=w.polls;assert!(d.poll(&mut w,a).unwrap().is_none());assert!(w.polls-before<=1);}
    w.finish(8,b.tag(),None);assert!(d.poll(&mut w,b).unwrap().is_none());
    w.finish(0x86,b.tag(),Some(&good(b.tag())));let reply=d.poll(&mut w,b).unwrap().unwrap();assert_eq!((reply.status,reply.processed),(0,512));
    w.finish(0x87,a.tag(),Some(&[7;512]));let reply=d.poll(&mut w,a).unwrap().unwrap();assert_eq!(reply.data,OwnedData::In(vec![7;512]));
    assert_eq!(d.active(),0);assert!(w.packets.is_empty());assert_eq!(d.poll(&mut w,a),Err(Error::Bounds));
    let c=d.start(&mut w,0,&[0],OwnedData::None).unwrap();assert_eq!(c.tag(),a.tag());assert_ne!(a,c);assert_eq!(d.poll(&mut w,a),Err(Error::Bounds));
    d.cancel_all(&mut w).unwrap();assert_eq!(d.start(&mut w,0,&[0],OwnedData::None),Err(Error::Controller));
}
#[test]fn high_speed_ready_gates_data_and_empty_commands_need_no_ready(){
    for writing in [false,true]{
        let mut d=device(false);let mut w=Wire::default();
        let data=if writing{OwnedData::Out(vec![9;32])}else{OwnedData::In(vec![0;32])};
        let a=d.start(&mut w,4,&[0x12],data).unwrap();w.finish(5,0,None);d.poll(&mut w,a).unwrap();
        assert_eq!(w.packets.len(),1);assert_eq!(w.packets.values().next().unwrap().endpoint,0x86);
        w.finish(0x86,0,Some(&[if writing{7}else{6},0,0,a.tag() as u8]));d.poll(&mut w,a).unwrap();assert_eq!(w.packets.len(),2);
        let ep=if writing{8}else{0x87};w.finish(ep,0,if writing{None}else{Some(&[4;32])});w.finish(0x86,0,Some(&good(a.tag())));
        let mut reply=None;for _ in 0..4{if let Some(r)=d.poll(&mut w,a).unwrap(){reply=Some(r);break;}}
        assert_eq!(reply.unwrap().processed,32);assert!(!d.needs_recovery());
        let b=d.start(&mut w,4,&[0x35],OwnedData::None).unwrap();w.finish(5,0,None);d.poll(&mut w,b).unwrap();w.finish(0x86,0,Some(&good(b.tag())));
        assert_eq!(d.poll(&mut w,b).unwrap().unwrap().processed,0);
    }
}
#[test]fn malformed_uas_status_poisoning_and_failed_cancellation_retain_tokens(){
    for super_speed in [false,true]{for bad in [vec![6,0,0,99],vec![7,0,0,1],vec![3,0,0,1],vec![4,0,0,1,0,0,0,0]]{
        let mut d=device(super_speed);let mut w=Wire::default();let a=d.start(&mut w,0,&[0x88],OwnedData::In(vec![0;512])).unwrap();
        w.finish(5,0,None);d.poll(&mut w,a).unwrap();w.finish(0x86,if super_speed{a.tag()}else{0},Some(&bad));
        let mut error=false;for _ in 0..3{if d.poll(&mut w,a).is_err(){error=true;break;}}assert!(error);assert!(d.needs_recovery());
        if !w.packets.is_empty(){w.fail_cancel=true;assert_eq!(d.cancel_all(&mut w),Err(Error::Timeout));assert_eq!(d.active(),1);w.fail_cancel=false;}
        d.cancel_all(&mut w).unwrap();assert_eq!(d.active(),0);assert!(w.packets.is_empty());
    }}
}
#[test]fn early_check_condition_never_publishes_unfinished_data(){
    for super_speed in [false,true]{
        let mut d=device(super_speed);let mut w=Wire::default();let a=d.start(&mut w,0,&[0x88],OwnedData::In(vec![0;512])).unwrap();
        w.finish(5,0,None);d.poll(&mut w,a).unwrap();let mut status=good(a.tag());status[6]=2;
        w.finish(0x86,if super_speed{a.tag()}else{0},Some(&status));
        let mut reply=None;for _ in 0..3{if let Some(r)=d.poll(&mut w,a).unwrap(){reply=Some(r);break;}}
        let r=reply.unwrap();assert_eq!((r.status,r.processed),(2,0));assert_eq!(d.needs_recovery(),super_speed);assert!(w.packets.is_empty());
    }
}

#[test]fn command_pool_is_bounded_and_reserves_a_task_management_tag(){
    let mut d=device(true);let mut w=Wire::default();let mut tickets=Vec::new();
    for _ in 0..15 {
        let ticket=d.start(&mut w,0,&[0],OwnedData::None).unwrap();assert_ne!(ticket.tag(),d.recovery_tag());
        assert!(d.deadline(&w,ticket).unwrap().is_some());
        w.finish(5,0,None);d.poll(&mut w,ticket).unwrap();tickets.push(ticket);
    }
    assert_eq!(d.start(&mut w,0,&[0],OwnedData::None),Err(Error::Busy));assert_eq!(w.packets.len(),15);
    let other=device(true);assert_eq!(other.deadline(&w,tickets[0]),Err(Error::Bounds));
    for ticket in tickets.into_iter().rev(){w.finish(0x86,ticket.tag(),Some(&good(ticket.tag())));assert!(d.poll(&mut w,ticket).unwrap().is_some());}
    assert_eq!(d.active(),0);assert!(w.packets.is_empty());
}

// SCSI target behind the real UAS scheduler. Transport receipts are automatic;
// Ready/Sense IUs and data still travel through the independently owned pipes.
struct ScsiWire {wire:Wire,ss:bool,tag:u16,lun:u8,cdb:Vec<u8>,payload:Vec<u8>,writing:bool,ready:bool,fail:bool,short:bool,malformed:bool,history:Vec<(u8,Vec<u8>)>,reset:bool,resets:Vec<u8>,drained:std::collections::BTreeSet<u16>,old_hs:std::collections::VecDeque<Vec<u8>>,bad_reset:bool,fail_drain_cancel:bool}
impl ScsiWire {
    fn new(ss:bool)->Self{Self{wire:Wire::default(),ss,tag:0,lun:0,cdb:Vec::new(),payload:Vec::new(),writing:false,ready:false,fail:false,short:false,malformed:false,history:Vec::new(),reset:false,resets:Vec::new(),drained:std::collections::BTreeSet::new(),old_hs:std::collections::VecDeque::new(),bad_reset:false,fail_drain_cancel:false}}
    fn prepare(&mut self,b:&[u8]){
        self.reset=false;assert_eq!(b.len(),32);assert_eq!(b[0],1);self.tag=u16::from_be_bytes([b[2],b[3]]);self.lun=b[9];self.cdb=b[16..].to_vec();self.history.push((self.lun,self.cdb.clone()));self.ready=false;self.writing=false;
        let size=if self.lun==255{4096usize}else{512};
        self.payload=match self.cdb[0]{
            0xa0=>{assert_eq!(self.lun,0);assert_eq!(u32::from_be_bytes(self.cdb[6..10].try_into().unwrap()),2056);let mut p=vec![0;24];p[3]=16;p[9]=2;p[17]=255;p},
            0x12=>{let mut p=vec![0;36];p[3]=2;p[4]=31;p},
            0x25=>{let mut p=vec![0;8];p[..4].copy_from_slice(&1023u32.to_be_bytes());p[4..8].copy_from_slice(&(size as u32).to_be_bytes());p},
            0x1a=>vec![3,0,0,0],
            0x88=>vec![0x5a;size],
            0x8a=>{self.writing=true;vec![0;size]},
            0|0x35=>Vec::new(),
            op=>panic!("unexpected SCSI opcode {op:x}"),
        };
    }
}
impl Transport for ScsiWire {
    type Token=u64;
    fn clear_halt(&mut self,_:u8)->Result<(),Error>{Ok(())}
    fn submit_out(&mut self,ep:u8,stream:u16,bytes:&[u8])->Result<u64,Error>{
        if ep==5{assert_eq!(stream,0);if bytes.len()==16{
            assert_eq!(bytes[0],5);assert_eq!(bytes[4],8);self.tag=u16::from_be_bytes([bytes[2],bytes[3]]);self.reset=true;self.resets.push(bytes[9]);
        }else{self.prepare(bytes);}}else{assert_eq!(ep,8);assert!(self.writing);assert_eq!(bytes,vec![0xa5;self.payload.len()]);}
        let k=self.wire.submit_out(ep,stream,bytes)?;self.wire.finish(ep,stream,None);Ok(k)
    }
    fn submit_in(&mut self,ep:u8,stream:u16,n:usize)->Result<u64,Error>{
        if !self.reset{assert_eq!(stream,if self.ss{self.tag}else{0});}let k=self.wire.submit_in(ep,stream,n)?;
        if self.reset {
            assert_eq!(ep,0x86);
            let bytes=if self.ss && stream!=self.tag {
                if self.drained.insert(stream){good(stream).to_vec()}else{
                    self.wire.packets.get_mut(&k).unwrap().receipt=Some(Err(Error::Timeout));self.wire.fail_cancel=self.fail_drain_cancel;return Ok(k);
                }
            }else if let Some(old)=self.old_hs.pop_front(){assert!(!self.ss);old}else{vec![4,0,(self.tag>>8) as u8,self.tag as u8,0,0,0,if self.bad_reset{4}else{0}]};
            self.wire.finish(ep,stream,Some(&bytes));return Ok(k);
        }
        let bytes=if ep==0x86 {
            if self.malformed{vec![3,0,0]}else if !self.ss && !self.ready && !self.payload.is_empty() && !self.fail {
                self.ready=true;vec![if self.writing{7}else{6},0,(self.tag>>8) as u8,self.tag as u8]
            }else{
                let mut p=good(self.tag).to_vec();if self.fail{p[6]=2;p[15]=18;let mut sense=vec![0;18];sense[0]=0x70;sense[2]=7;sense[7]=10;sense[12]=0x27;p.extend(sense);}p
            }
        }else{assert_eq!(ep,0x87);let mut p=self.payload.clone();if self.short{p.pop();}p};
        self.wire.finish(ep,stream,Some(&bytes));Ok(k)
    }
    fn poll(&mut self,k:u64,b:&mut[u8])->Result<Option<TransferResult>,Error>{self.wire.poll(k,b)}
    fn cancel(&mut self,k:u64)->Result<(),Error>{self.wire.cancel(k)}
    fn deadline(&self,k:u64)->Result<u64,Error>{self.wire.deadline(k)}
}
#[test]fn common_scsi_discovers_sparse_uas_luns_and_performs_disk_commands(){
    use aluminos_usb::scsi;
    for ss in [false,true]{
        let mut d=device(ss);let mut w=ScsiWire::new(ss);
        let mut c=uas::Commands::new(&mut d,&mut w);
        assert_eq!(scsi::report_luns(&mut c).unwrap(),[2,255]);
        for lun in [2,255]{
            let disk=scsi::Disk::discover(&mut c,lun).unwrap();let size=if lun==255{4096}else{512};
            assert_eq!(disk.capacity.block_bytes,size);let mut bytes=vec![0;size as usize];
            disk.read(&mut c,3,&mut bytes).unwrap();assert_eq!(bytes,vec![0x5a;size as usize]);
            disk.write(&mut c,4,&vec![0xa5;size as usize]).unwrap();disk.flush(&mut c).unwrap();
        }
        assert_eq!(d.active(),0);assert!(!d.needs_recovery());assert!(w.wire.packets.is_empty());
        // Completed REPORT LUNS addressed to zero does not make a nonexistent
        // LUN zero a reset target for this sparse-LUN device.
        assert!(d.recover(&mut w).unwrap().is_empty());assert!(w.resets.is_empty());
    }
}
#[test]fn uas_sense_is_consumed_once_without_request_sense_or_failed_data_copy(){
    use aluminos_usb::{scsi::{self,Commands},bot::Data};
    for ss in [false,true]{
        let mut d=device(ss);let mut w=ScsiWire::new(ss);w.fail=true;
        let mut bytes=[0x33;512];let mut c=uas::Commands::new(&mut d,&mut w);
        assert_eq!(c.execute(2,&[0x88],Data::In(&mut bytes)).unwrap().status,aluminos_usb::bot::Status::Failed);
        assert_eq!(bytes,[0x33;512]);assert_eq!(c.sense(2).unwrap(),scsi::Sense{key:7,asc:0x27,ascq:0});
        assert_eq!(c.sense(2),Err(scsi::Error::Malformed));assert_eq!(w.history.len(),1);assert_eq!(w.history[0].1[0],0x88);
        assert!(w.wire.packets.is_empty());
    }
}
#[test]fn uas_discovery_short_data_and_malformed_status_do_not_publish_a_disk(){
    use aluminos_usb::scsi;
    for ss in [false,true]{for malformed in [false,true]{
        let mut d=device(ss);let mut w=ScsiWire::new(ss);w.short=!malformed;w.malformed=malformed;
        let mut c=uas::Commands::new(&mut d,&mut w);assert!(scsi::Disk::discover(&mut c,2).is_err());
        assert_eq!(d.needs_recovery(),malformed);assert!(w.wire.packets.is_empty());assert_eq!(d.active(),0);
    }}
}

#[test]fn lun_reset_fences_requests_and_drains_old_status_before_tag_reuse(){
    for ss in [false,true]{
        let mut d=device(ss);let mut w=ScsiWire::new(ss);
        let old=d.start(&mut w,2,&[0x88],OwnedData::In(vec![0;512])).unwrap();d.poll(&mut w,old).unwrap();
        if ss{let second=d.start(&mut w,255,&[0x88],OwnedData::In(vec![0;4096])).unwrap();d.poll(&mut w,second).unwrap();}
        else{w.old_hs.push_back(vec![6,0,0,old.tag() as u8]);w.old_hs.push_back(good(old.tag()).to_vec());}
        let reset=d.recover(&mut w).unwrap();assert_eq!(reset,if ss{vec![2,255]}else{vec![2]});assert_eq!(w.resets,reset);
        assert!(!d.needs_recovery());assert_eq!(d.active(),0);assert!(w.wire.packets.is_empty());
        assert_eq!(d.poll(&mut w,old),Err(Error::Bounds));
        assert_eq!(w.history.len(),if ss{2}else{1}); // Reset never replays data.
        let mut commands=uas::Commands::new(&mut d,&mut w);
        aluminos_usb::scsi::test_unit_ready(&mut commands,2).unwrap();
        assert!(w.wire.packets.is_empty());
    }
}
#[test]fn failed_reset_is_not_retried_with_an_ambiguous_management_response(){
    for ss in [false,true]{
        let mut d=device(ss);let mut w=ScsiWire::new(ss);w.bad_reset=true;
        d.start(&mut w,2,&[0x88],OwnedData::In(vec![0;512])).unwrap();
        assert_eq!(d.recover(&mut w),Err(Error::Completion));assert!(d.needs_recovery());
        assert_eq!(d.recover(&mut w),Err(Error::Controller));assert_eq!(w.resets,[2]);
        assert_eq!(d.start(&mut w,2,&[0],OwnedData::None),Err(Error::Controller));d.cancel_all(&mut w).unwrap();
    }
}
#[test]fn reset_never_crosses_a_failed_fence_and_failed_drain_retains_ownership(){
    let mut d=device(true);let mut w=ScsiWire::new(true);
    d.start(&mut w,2,&[0x88],OwnedData::In(vec![0;512])).unwrap();w.wire.fail_cancel=true;
    assert_eq!(d.recover(&mut w),Err(Error::Timeout));assert!(w.resets.is_empty());assert_eq!(d.active(),1);
    w.wire.fail_cancel=false;w.fail_drain_cancel=true;
    assert_eq!(d.recover(&mut w),Err(Error::Timeout));assert_eq!(d.active(),1);assert!(d.needs_recovery());
    assert_eq!(d.cancel_all(&mut w),Err(Error::Timeout));assert_eq!(d.active(),1);
    w.wire.fail_cancel=false;d.cancel_all(&mut w).unwrap();assert_eq!(d.active(),0);
    assert_eq!(d.recover(&mut w),Err(Error::Controller));
}
