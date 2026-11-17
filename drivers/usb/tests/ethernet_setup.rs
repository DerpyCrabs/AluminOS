use std::collections::VecDeque;
use aluminos_usb::{ethernet::{Interface,rndis,setup::{Control,Setup}},configuration::Configuration,Error,Result};
#[path="support/ethernet_config.rs"] mod ethernet_config;
struct Operation {setup:[u8;8],bytes:Vec<u8>,result:Result<usize>}
struct Model {ops:VecDeque<Operation>,calls:usize}
impl Control for Model {
    fn control(&mut self,setup:[u8;8],data:&mut[u8])->Result<usize>{
        self.calls+=1;let op=self.ops.pop_front().expect("unexpected control transfer");assert_eq!(setup,op.setup);
        assert_eq!(usize::from(u16::from_le_bytes([setup[6],setup[7]])),data.len());
        if setup[0]&0x80==0 {assert_eq!(data,op.bytes);}else{data[..op.bytes.len()].copy_from_slice(&op.bytes);}
        op.result
    }
}
fn interface(cdc:bool)->Interface{Interface::parse(&Configuration::parse(&ethernet_config::config(cdc)).unwrap(),3).unwrap()}
fn op(setup:[u8;8],bytes:Vec<u8>)->Operation{let n=bytes.len();Operation{setup,bytes,result:Ok(n)}}
fn string()->Vec<u8>{let mut b=vec![26,3];for c in b"525400123456"{b.extend([*c,0]);}b}
fn cdc()->Model{Model{calls:0,ops:VecDeque::from([
    op([0x80,6,0,3,0,0,255,0],vec![6,3,0x19,4,9,4]),
    op([0x80,6,4,3,0x19,4,26,0],string()),
    op([0x21,0x43,12,0,3,0,0,0],vec![]),
])}}
fn set(b:&mut[u8],at:usize,value:u32){b[at..at+4].copy_from_slice(&value.to_le_bytes());}
fn response(kind:u32,id:u32,n:usize)->Vec<u8>{let mut b=vec![0;n];set(&mut b,0,kind|0x80000000);set(&mut b,4,n as u32);set(&mut b,8,id);b}
fn rndis_model(connected:bool)->Model{
    let mut init=response(2,1,52);for (at,n) in [(16,1),(24,1),(32,1),(36,1558)]{set(&mut init,at,n);}
    let mut mac=response(4,2,30);set(&mut mac,16,6);set(&mut mac,20,16);mac[24..].copy_from_slice(&[0x52,0x54,0,0x12,0x34,0x56]);
    let mut media=response(4,3,28);set(&mut media,16,4);set(&mut media,20,16);set(&mut media,24,u32::from(!connected));
    let mut ops=VecDeque::new();
    for (command,reply) in [(rndis::initialize(1).unwrap(),init),(rndis::query(2,rndis::CURRENT_ADDRESS).unwrap(),mac),(rndis::query(3,rndis::MEDIA_CONNECT_STATUS).unwrap(),media),(rndis::filter(4,9).unwrap(),response(5,4,16))]{
        ops.push_back(op([0x21,0,0,0,3,0,command.len() as u8,0],command));
        ops.push_back(op([0xa1,1,0,0,3,0,0,4],reply));
    }
    Model{ops,calls:0}
}
fn finish(cdc_mode:bool,m:&mut Model)->aluminos_usb::ethernet::setup::Ready{
    let mut setup=Setup::new(interface(cdc_mode));
    for _ in 0..64 {
        let before=m.calls;let result=setup.advance(m).unwrap();assert_eq!(m.calls,before+1);
        if let Some(ready)=result {assert!(m.ops.is_empty());assert_eq!(setup.advance(m),Err(Error::Bounds));assert_eq!(m.calls,before+1);return ready;}
    }
    panic!("no admission")
}
#[test]fn cdc_uses_advertised_language_then_mac_then_acknowledged_filter(){
    let ready=finish(true,&mut cdc());assert_eq!(ready.mac.0,[0x52,0x54,0,0x12,0x34,0x56]);assert_eq!(ready.connected,None);
}
#[test]fn rndis_initializes_queries_address_and_media_then_enables_only_directed_broadcast(){
    for connected in [false,true]{let ready=finish(false,&mut rndis_model(connected));assert_eq!(ready.connected,Some(connected));assert_eq!(ready.mac.0,[0x52,0x54,0,0x12,0x34,0x56]);}
}
#[test]fn delayed_response_never_resends_command_and_is_bounded(){
    let mut m=rndis_model(true);m.ops.insert(1,op([0xa1,1,0,0,3,0,0,4],vec![0]));m.ops.insert(2,op([0xa1,1,0,0,3,0,0,4],vec![]));finish(false,&mut m);
    let mut m=rndis_model(true);m.ops.truncate(1);
    for _ in 0..32{m.ops.push_back(op([0xa1,1,0,0,3,0,0,4],vec![0]));}
    let mut setup=Setup::new(interface(false));for _ in 0..32{assert_eq!(setup.advance(&mut m),Ok(None));}
    assert_eq!(setup.advance(&mut m),Err(Error::Timeout));assert_eq!(setup.advance(&mut m),Err(Error::Bounds));assert!(m.ops.is_empty());assert_eq!(m.calls,33);
}
#[test]fn every_control_error_or_short_out_fails_without_publishing_or_replay(){
    for cdc_mode in [false,true]{
        let count=if cdc_mode{3}else{8};
        for at in 0..count{for error in [Error::Stall,Error::Disconnected,Error::Timeout]{
            let mut m=if cdc_mode{cdc()}else{rndis_model(true)};m.ops[at].result=Err(error);let mut setup=Setup::new(interface(cdc_mode));
            for _ in 0..at{assert_eq!(setup.advance(&mut m),Ok(None));}
            assert_eq!(setup.advance(&mut m),Err(error));assert_eq!(setup.advance(&mut m),Err(Error::Bounds));assert_eq!(m.calls,at+1);
        }}
    }
    for at in [0,2,4,6]{let mut m=rndis_model(true);m.ops[at].result=Ok(1);let mut setup=Setup::new(interface(false));for _ in 0..at{setup.advance(&mut m).unwrap();}assert_eq!(setup.advance(&mut m),Err(Error::Completion));}
}
#[test]fn malformed_language_mac_and_rndis_responses_never_admit(){
    for bytes in [vec![],vec![4,3,0],vec![4,2,9,4],vec![4,3,0,0],vec![6,3,9,4]]{
        let mut m=cdc();m.ops[0]=op([0x80,6,0,3,0,0,255,0],bytes);assert!(Setup::new(interface(true)).advance(&mut m).is_err());
    }
    for at in [1,3,5,7]{
        let baseline=rndis_model(true).ops[at].bytes.clone();
        for length in 1..baseline.len(){
            let mut m=rndis_model(true);m.ops[at].bytes.truncate(length);m.ops[at].result=Ok(length);let mut setup=Setup::new(interface(false));
            for _ in 0..at{assert_eq!(setup.advance(&mut m),Ok(None));}assert!(setup.advance(&mut m).is_err(),"{at} {length}");
        }
        for (offset,value) in [(8,99),(12,1)]{let mut m=rndis_model(true);set(&mut m.ops[at].bytes,offset,value);let mut setup=Setup::new(interface(false));for _ in 0..at{setup.advance(&mut m).unwrap();}assert!(setup.advance(&mut m).is_err());}
    }
    let mut m=rndis_model(true);set(&mut m.ops[5].bytes,24,2);let mut setup=Setup::new(interface(false));for _ in 0..5{setup.advance(&mut m).unwrap();}assert_eq!(setup.advance(&mut m),Err(Error::Completion));
    let mut m=cdc();m.ops[1].bytes[4]=b'3';let mut setup=Setup::new(interface(true));setup.advance(&mut m).unwrap();assert!(setup.advance(&mut m).is_err());
}
