use aluminos_usb::{ethernet::{Interface,rndis,transmit::{Transmit,Transport}},configuration::Configuration,bot::TransferResult,Error,Result};
use aluminos_net::FrameRef;
#[path="support/ethernet_config.rs"] mod ethernet_config;
struct Model {sent:Vec<Vec<u8>>,pending:Option<u64>,polls:usize,ready:bool,receipt:Option<Result<TransferResult>>,submit_error:Option<Error>,cancel_error:Option<Error>,cancelled:Vec<u64>}
impl Model {fn new()->Self{Self{sent:vec![],pending:None,polls:0,ready:true,receipt:None,submit_error:None,cancel_error:None,cancelled:vec![]}}}
impl Transport for Model {
    type Token=u64;
    fn submit(&mut self,endpoint:u8,bytes:&[u8])->Result<u64>{
        assert_eq!(endpoint,6);if let Some(e)=self.submit_error.take(){return Err(e);}assert!(self.pending.is_none());
        self.sent.push(bytes.to_vec());let token=self.sent.len() as u64;self.pending=Some(token);Ok(token)
    }
    fn poll(&mut self,token:u64)->Result<Option<TransferResult>>{
        assert_eq!(self.pending,Some(token));self.polls+=1;if !self.ready{return Ok(None);}
        let receipt=self.receipt.take().unwrap_or(Ok(TransferResult{bytes:self.sent[token as usize-1].len(),stalled:false}));
        if receipt.is_ok(){self.pending=None;}receipt.map(Some)
    }
    fn cancel(&mut self,token:u64)->Result<()>{
        self.cancelled.push(token);if let Some(e)=self.cancel_error.take(){return Err(e);}
        if self.pending!=Some(token){return Err(Error::Bounds);}self.pending=None;Ok(())
    }
    fn deadline(&self,token:u64)->Result<u64>{assert_eq!(self.pending,Some(token));Ok(token*1000)}
}
fn interface(cdc:bool)->Interface{Interface::parse(&Configuration::parse(&ethernet_config::config(cdc)).unwrap(),3).unwrap()}
#[test]fn packet_boundaries_require_cdc_zlp_but_never_rndis_zlp(){
    for cdc in [false,true]{for n in [14,20,60,63,64,65,128,512,1024,1514]{
        let mut model=Model::new();let mut bytes=vec![0xa5;n];
        let mut tx=Transmit::start(&mut model,interface(cdc),FrameRef::new(&bytes).unwrap()).unwrap();bytes.fill(0);
        let expected=vec![0xa5;n];assert_eq!(model.sent[0],if cdc{expected.clone()}else{rndis::encode(FrameRef::new(&expected).unwrap())});
        assert_eq!(tx.deadline(&model),Ok(Some(1000)));let zlp=cdc && n%64==0;
        assert_eq!(tx.advance(&mut model),Ok(!zlp));assert_eq!(model.polls,1);
        if zlp{assert_eq!(model.sent,vec![expected,vec![]]);assert_eq!(tx.deadline(&model),Ok(Some(2000)));assert_eq!(tx.advance(&mut model),Ok(true));}
        assert_eq!(tx.deadline(&model),Ok(None));assert_eq!(tx.advance(&mut model),Err(Error::Bounds));assert!(model.pending.is_none());
    }}
}
#[test]fn pending_payload_and_terminator_do_not_acknowledge_or_resubmit(){
    let mut m=Model::new();m.ready=false;let mut tx=Transmit::start(&mut m,interface(true),FrameRef::new(&[7;64]).unwrap()).unwrap();
    for _ in 0..5{assert_eq!(tx.advance(&mut m),Ok(false));}assert_eq!(m.sent.len(),1);assert_eq!(m.polls,5);
    m.ready=true;assert_eq!(tx.advance(&mut m),Ok(false));m.ready=false;
    for _ in 0..5{assert_eq!(tx.advance(&mut m),Ok(false));}assert_eq!(m.sent.len(),2);
    m.ready=true;assert_eq!(tx.advance(&mut m),Ok(true));
}
#[test]fn short_stalled_and_failed_receipts_never_publish_success_or_replay(){
    for zlp in [false,true]{for result in [Ok(TransferResult{bytes:1,stalled:false}),Ok(TransferResult{bytes:0,stalled:true}),Err(Error::Timeout),Err(Error::Disconnected),Err(Error::Controller)]{
        let mut m=Model::new();let mut tx=Transmit::start(&mut m,interface(true),FrameRef::new(&[3;64]).unwrap()).unwrap();
        if zlp{assert_eq!(tx.advance(&mut m),Ok(false));}m.receipt=Some(result);
        assert!(tx.advance(&mut m).is_err());let count=m.sent.len();assert_eq!(tx.advance(&mut m),Err(Error::Bounds));
        tx.cancel(&mut m).unwrap();assert!(m.pending.is_none());assert_eq!(m.sent.len(),count);
    }}
}
#[test]fn failed_zlp_submission_is_unknown_delivery_and_never_replays_payload(){
    for error in [Error::Busy,Error::Disconnected,Error::Backend]{let mut m=Model::new();let mut tx=Transmit::start(&mut m,interface(true),FrameRef::new(&[3;64]).unwrap()).unwrap();
        m.submit_error=Some(error);assert_eq!(tx.advance(&mut m),Err(error));assert_eq!(tx.advance(&mut m),Err(Error::Bounds));tx.cancel(&mut m).unwrap();assert_eq!(m.sent.len(),1);assert!(m.pending.is_none());
    }
}
#[test]fn cancellation_retains_failed_fence_and_covers_both_phases(){
    for zlp in [false,true]{let mut m=Model::new();let mut tx=Transmit::start(&mut m,interface(true),FrameRef::new(&[3;64]).unwrap()).unwrap();
        if zlp{tx.advance(&mut m).unwrap();}let token=m.pending.unwrap();m.cancel_error=Some(Error::Controller);
        assert_eq!(tx.cancel(&mut m),Err(Error::Controller));assert_eq!(m.pending,Some(token));assert_eq!(tx.advance(&mut m),Err(Error::Bounds));
        assert_eq!(tx.cancel(&mut m),Ok(()));assert_eq!(m.cancelled,vec![token,token]);assert_eq!(tx.deadline(&m),Ok(None));tx.cancel(&mut m).unwrap();assert_eq!(m.cancelled.len(),2);
    }
}
