use std::{collections::VecDeque,sync::Arc};
use aluminos_usb::{ethernet::{Interface,setup::Ready,session::Session,channel::{Notify,RX_CAPACITY},receive,transmit,rndis},configuration::Configuration,bot::TransferResult,Error,Result};
use aluminos_net::{MacAddress,NetworkDevice,FrameRef,FrameSink,Frame};
#[path="support/ethernet_config.rs"]mod ethernet_config;
struct Signals;impl Notify for Signals{fn request(&self){}fn completion(&self){}}
struct Model{next:u64,tx:Option<(u64,Vec<u8>)>,rx:Option<u64>,input:VecDeque<Vec<u8>>,sent:Vec<Vec<u8>>,tx_ready:bool,tx_error:Option<Error>,cancel_failure:Option<u64>,cancelled:Vec<u64>}
impl Model{
 fn new()->Self{Self{next:0,tx:None,rx:None,input:VecDeque::new(),sent:vec![],tx_ready:true,tx_error:None,cancel_failure:None,cancelled:vec![]}}
 fn token(&mut self)->u64{self.next+=1;self.next}
 fn cancel_token(&mut self,token:u64)->Result<()>{self.cancelled.push(token);if self.cancel_failure==Some(token){return Err(Error::Controller);}if self.rx==Some(token){self.rx=None;return Ok(());}if self.tx.as_ref().is_some_and(|(t,_)|*t==token){self.tx=None;return Ok(());}Err(Error::Bounds)}
}
impl transmit::Transport for Model{
 type Token=u64;
 fn submit(&mut self,endpoint:u8,bytes:&[u8])->Result<u64>{assert_eq!(endpoint,6);assert!(self.tx.is_none());let token=self.token();self.tx=Some((token,bytes.to_vec()));self.sent.push(bytes.to_vec());Ok(token)}
 fn poll(&mut self,token:u64)->Result<Option<TransferResult>>{assert_eq!(self.tx.as_ref().unwrap().0,token);if let Some(e)=self.tx_error.take(){return Err(e);}if !self.tx_ready{return Ok(None);}let (_,bytes)=self.tx.take().unwrap();Ok(Some(TransferResult{bytes:bytes.len(),stalled:false}))}
 fn cancel(&mut self,token:u64)->Result<()>{self.cancel_token(token)}
 fn deadline(&self,token:u64)->Result<u64>{assert_eq!(self.tx.as_ref().unwrap().0,token);Ok(1000)}
}
impl receive::Transport for Model{
 type Token=u64;
 fn receive(&mut self,endpoint:u8,length:usize)->Result<u64>{assert_eq!(endpoint,0x86);assert_eq!(length,4096);assert!(self.rx.is_none());let token=self.token();self.rx=Some(token);Ok(token)}
 fn poll(&mut self,token:u64,bytes:&mut[u8])->Result<Option<TransferResult>>{assert_eq!(self.rx,Some(token));let Some(frame)=self.input.pop_front() else{return Ok(None);};bytes[..frame.len()].copy_from_slice(&frame);self.rx=None;Ok(Some(TransferResult{bytes:frame.len(),stalled:false}))}
 fn cancel(&mut self,token:u64)->Result<()>{self.cancel_token(token)}
}
fn session(cdc:bool)->(Session<u64>,aluminos_usb::ethernet::channel::Client){let interface=Interface::parse(&Configuration::parse(&ethernet_config::config(cdc)).unwrap(),3).unwrap();Session::new(Ready{interface,mac:MacAddress([0x52,0x54,0,1,2,3]),connected:Some(true)},Arc::new(Signals))}
struct Sink{full:bool,frames:Vec<Frame>}
impl FrameSink for Sink{fn can_receive(&self)->bool{!self.full}fn receive(&mut self,frame:FrameRef<'_>){self.frames.push(Frame::copy_from(frame));}}
#[test]fn simultaneous_tx_rx_and_cdc_terminator_reach_real_network_client(){
 for cdc in [false,true]{let (mut s,mut client)=session(cdc);let mut m=Model::new();let bytes=[7;64];let frame=FrameRef::new(&bytes).unwrap();m.input.push_back(if cdc{bytes.to_vec()}else{rndis::encode(frame)});
  client.transmit(frame).unwrap();assert!(s.ready());assert_eq!(s.advance(&mut m),Ok(0));assert!(!s.ready());assert_eq!(s.deadline(&m),Ok(Some(1000)));
  assert_eq!(s.advance(&mut m),Ok(if cdc{1}else{2}));if cdc{assert_eq!(m.sent.len(),2);assert!(m.sent[1].is_empty());assert_eq!(s.advance(&mut m),Ok(1));}
  let mut sink=Sink{full:false,frames:vec![]};assert_eq!(client.poll(2,&mut sink),Ok(2));assert_eq!(sink.frames[0].as_ref().bytes(),bytes);assert_eq!(s.deadline(&m),Ok(None));s.close(&mut m).unwrap();assert!(s.closed());assert_eq!(client.prepare_wait(),Err(aluminos_net::Error::Device));
 }
}
#[test]fn full_rx_queue_does_not_block_tx_or_spin_owner(){
 let (mut s,mut client)=session(true);let mut m=Model::new();for _ in 0..RX_CAPACITY{m.input.push_back(vec![1;60]);}
 for _ in 0..RX_CAPACITY{assert_eq!(s.advance(&mut m),Ok(0));assert_eq!(s.advance(&mut m),Ok(1));}assert!(!s.ready());
 client.transmit(FrameRef::new(&[2;60]).unwrap()).unwrap();assert!(s.ready());assert_eq!(s.advance(&mut m),Ok(0));assert_eq!(s.advance(&mut m),Ok(1));assert!(!s.ready());
 let mut sink=Sink{full:true,frames:vec![]};assert_eq!(client.poll(1,&mut sink),Ok(1));assert!(!s.ready());sink.full=false;assert_eq!(client.poll(1,&mut sink),Ok(1));assert!(s.ready());s.close(&mut m).unwrap();
}
#[test]fn dropping_client_cancels_both_directions_and_failed_fence_is_retained(){
 let (mut s,mut client)=session(true);let mut m=Model::new();m.tx_ready=false;client.transmit(FrameRef::new(&[2;60]).unwrap()).unwrap();s.advance(&mut m).unwrap();let tx=m.tx.as_ref().unwrap().0;let rx=m.rx.unwrap();m.cancel_failure=Some(tx);drop(client);
 assert!(s.ready());assert_eq!(s.advance(&mut m),Err(Error::Controller));assert!(!s.closed());assert_eq!(m.cancelled,vec![tx,rx]);assert!(m.rx.is_none());assert!(m.tx.is_some());
 m.cancel_failure=None;assert_eq!(s.advance(&mut m),Ok(0));assert!(s.closed());assert!(!s.ready());assert_eq!(m.cancelled,vec![tx,rx,tx]);assert_eq!(s.advance(&mut m),Ok(0));assert_eq!(s.deadline(&m),Ok(None));
}
#[test]fn transport_error_revokes_client_and_fences_other_direction(){
 let (mut s,mut client)=session(false);let mut m=Model::new();client.transmit(FrameRef::new(&[2;60]).unwrap()).unwrap();s.advance(&mut m).unwrap();m.tx_error=Some(Error::Timeout);
 assert_eq!(s.advance(&mut m),Err(Error::Timeout));assert!(s.closed());assert!(m.tx.is_none());assert!(m.rx.is_none());assert_eq!(m.cancelled.len(),2);assert_eq!(client.prepare_wait(),Err(aluminos_net::Error::Device));assert_eq!(m.sent.len(),1);
}
#[test]fn malformed_rx_revokes_client_without_publishing_pending_tx_success(){
 let (mut s,mut client)=session(false);let mut m=Model::new();m.tx_ready=false;m.input.push_back(vec![0;64]);client.transmit(FrameRef::new(&[2;60]).unwrap()).unwrap();s.advance(&mut m).unwrap();assert!(s.advance(&mut m).is_err());assert!(s.closed());assert!(m.tx.is_none());assert!(m.rx.is_none());assert_eq!(client.poll(10,&mut Sink{full:false,frames:vec![]}),Err(aluminos_net::Error::Device));
}
