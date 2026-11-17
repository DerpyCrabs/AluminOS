use aluminos_usb::{ethernet::{Interface,rndis,receive::{Receive,Transport,CAPACITY}},configuration::Configuration,bot::TransferResult,Error,Result};
use aluminos_net::{Frame,FrameRef,FrameSink};
#[path="support/ethernet_config.rs"] mod ethernet_config;
fn interface(cdc:bool)->Interface{Interface::parse(&Configuration::parse(&ethernet_config::config(cdc)).unwrap(),3).unwrap()}
struct Model{pending:bool,calls:usize,bytes:Vec<u8>,receipt:Option<Result<TransferResult>>,cancel_error:bool,cancels:usize}
impl Model{fn new(bytes:Vec<u8>)->Self{Self{pending:false,calls:0,receipt:Some(Ok(TransferResult{bytes:bytes.len(),stalled:false})),bytes,cancel_error:false,cancels:0}}}
impl Transport for Model{
    type Token=u64;
    fn receive(&mut self,endpoint:u8,length:usize)->Result<u64>{assert_eq!(endpoint,0x86);assert_eq!(length,CAPACITY);assert!(!self.pending);self.pending=true;self.calls+=1;Ok(17)}
    fn poll(&mut self,token:u64,bytes:&mut[u8])->Result<Option<TransferResult>>{
        assert_eq!(token,17);assert!(self.pending);self.calls+=1;
        let Some(result)=self.receipt.take() else{return Ok(None);};
        if result.is_ok(){self.pending=false;let n=self.bytes.len().min(bytes.len());bytes[..n].copy_from_slice(&self.bytes[..n]);}
        result.map(Some)
    }
    fn cancel(&mut self,token:u64)->Result<()>{assert_eq!(token,17);self.cancels+=1;if self.cancel_error{return Err(Error::Controller);}if !self.pending{return Err(Error::Bounds);}self.pending=false;Ok(())}
}
struct Sink{limit:usize,frames:Vec<Frame>}
impl Sink{fn new()->Self{Self{limit:100,frames:vec![]}}}
impl FrameSink for Sink{fn can_receive(&self)->bool{self.frames.len()<self.limit}fn receive(&mut self,frame:FrameRef<'_>){assert!(self.can_receive());self.frames.push(Frame::copy_from(frame));}}
#[test]fn cdc_and_rndis_receive_owned_frames_at_all_boundaries(){
    for cdc in [false,true]{for n in [14,20,60,63,64,65,128,512,1024,1514]{
        let frame=vec![0x42;n];let bytes=if cdc{frame.clone()}else{rndis::encode(FrameRef::new(&frame).unwrap())};let mut m=Model::new(bytes);let mut sink=Sink::new();let mut rx=Receive::new(interface(cdc));
        assert_eq!(rx.advance(&mut m,&mut sink),Ok(false));assert_eq!(rx.advance(&mut m,&mut sink),Ok(true));m.bytes.fill(0);
        assert_eq!(sink.frames[0].as_ref().bytes(),frame);assert_eq!(m.calls,2);assert_eq!(rx.buffered(),0);rx.cancel(&mut m).unwrap();assert_eq!(m.cancels,0);
    }}
}
#[test]fn backpressure_preserves_dma_receipt_and_buffered_messages(){
    let a=rndis::encode(FrameRef::new(&[1;64]).unwrap());let b=rndis::encode(FrameRef::new(&[2;1514]).unwrap());let mut m=Model::new([a,b].concat());let mut sink=Sink::new();sink.limit=0;let mut rx=Receive::new(interface(false));
    assert_eq!(rx.advance(&mut m,&mut sink),Ok(false));assert_eq!(m.calls,0);
    sink.limit=1;rx.advance(&mut m,&mut sink).unwrap();sink.limit=0;assert_eq!(rx.advance(&mut m,&mut sink),Ok(false));assert_eq!(m.calls,1);assert!(m.pending);
    sink.limit=1;assert_eq!(rx.advance(&mut m,&mut sink),Ok(true));assert_eq!(rx.buffered(),1);assert_eq!(m.calls,2);
    for _ in 0..5{assert_eq!(rx.advance(&mut m,&mut sink),Ok(false));}assert_eq!(m.calls,2);
    sink.limit=2;assert_eq!(rx.advance(&mut m,&mut sink),Ok(true));assert_eq!(m.calls,2);assert_eq!(sink.frames[0].as_ref().bytes(),[1;64]);assert_eq!(sink.frames[1].as_ref().bytes(),[2;1514]);
    assert_eq!(rx.advance(&mut m,&mut sink),Ok(false));assert_eq!(m.calls,2);
    sink.limit=3;assert_eq!(rx.advance(&mut m,&mut sink),Ok(false));assert_eq!(m.calls,3);rx.cancel(&mut m).unwrap();
}
#[test]fn malformed_batch_never_delivers_valid_prefix(){
    let first=rndis::encode(FrameRef::new(&[1;60]).unwrap());let second=rndis::encode(FrameRef::new(&[2;64]).unwrap());
    for n in 1..second.len(){let mut m=Model::new([first.clone(),second[..n].to_vec()].concat());let mut sink=Sink::new();let mut rx=Receive::new(interface(false));rx.advance(&mut m,&mut sink).unwrap();assert!(rx.advance(&mut m,&mut sink).is_err());assert!(sink.frames.is_empty());assert_eq!(rx.buffered(),0);assert_eq!(rx.advance(&mut m,&mut sink),Err(Error::Bounds));}
}
#[test]fn oversized_short_and_stalled_cdc_receipts_are_rejected(){
    for n in [1,13,1515,4096,4097]{let mut m=Model::new(vec![0;n]);let mut sink=Sink::new();let mut rx=Receive::new(interface(true));rx.advance(&mut m,&mut sink).unwrap();assert!(rx.advance(&mut m,&mut sink).is_err());assert!(sink.frames.is_empty());}
    let mut m=Model::new(vec![0;64]);m.receipt=Some(Ok(TransferResult{bytes:64,stalled:true}));let mut rx=Receive::new(interface(true));let mut sink=Sink::new();rx.advance(&mut m,&mut sink).unwrap();assert_eq!(rx.advance(&mut m,&mut sink),Err(Error::Stall));assert!(sink.frames.is_empty());
}
#[test]fn empty_and_idle_reception_do_not_create_frames_and_cancel_is_fenced(){
    for cdc in [false,true]{let mut m=Model::new(vec![]);let mut sink=Sink::new();let mut rx=Receive::new(interface(cdc));rx.advance(&mut m,&mut sink).unwrap();assert_eq!(rx.advance(&mut m,&mut sink),Ok(true));assert!(sink.frames.is_empty());rx.advance(&mut m,&mut sink).unwrap();
        for _ in 0..10{assert_eq!(rx.advance(&mut m,&mut sink),Ok(false));}assert!(m.pending);
        m.cancel_error=true;assert_eq!(rx.cancel(&mut m),Err(Error::Controller));assert!(m.pending);assert_eq!(rx.advance(&mut m,&mut sink),Err(Error::Bounds));m.cancel_error=false;rx.cancel(&mut m).unwrap();assert!(!m.pending);assert_eq!(m.cancels,2);
    }
}
#[test]fn errors_retain_token_for_fence_and_full_buffer_is_bounded(){
    for error in [Error::Timeout,Error::Disconnected,Error::Controller]{let mut m=Model::new(vec![]);m.receipt=Some(Err(error));let mut sink=Sink::new();let mut rx=Receive::new(interface(false));rx.advance(&mut m,&mut sink).unwrap();assert_eq!(rx.advance(&mut m,&mut sink),Err(error));rx.cancel(&mut m).unwrap();assert!(!m.pending);assert_eq!(m.cancels,1);}
    let frame=rndis::encode(FrameRef::new(&[1;14]).unwrap());let count=CAPACITY/frame.len();let mut m=Model::new(frame.repeat(count));let mut sink=Sink::new();let mut rx=Receive::new(interface(false));rx.advance(&mut m,&mut sink).unwrap();
    for _ in 0..count{assert_eq!(rx.advance(&mut m,&mut sink),Ok(true));}assert_eq!(sink.frames.len(),count);assert_eq!(m.calls,2);assert_eq!(rx.buffered(),0);
}
