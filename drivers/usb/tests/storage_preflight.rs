use aluminos_block::{BlockDevice,Completion,Error,Geometry};
use aluminos_usb::storage_diagnostic::{InitialRead,initial};
struct Disk {sectors:u64,limit:u32,next:Option<u64>,requests:Vec<u64>,fault:Option<(u64,u8)>,pending:bool}
impl Default for Disk {fn default()->Self{Self{sectors:128,limit:8,next:None,requests:Vec::new(),fault:None,pending:false}}}
impl BlockDevice for Disk {
    fn geometry(&self)->Geometry{Geometry{sectors:self.sectors,read_only:true}}
    fn queue_depth(&self)->usize{1}
    fn max_transfer_sectors(&self)->u32{self.limit}
    fn supports_flush(&self)->bool{false}
    fn try_read(&mut self,sector:u64,count:u32)->Result<(),Error>{
        assert_eq!(count,8);assert!(self.next.is_none());self.next=Some(sector);self.requests.push(sector);Ok(())
    }
    fn try_write(&mut self,_:u64,_:&[u8])->Result<(),Error>{panic!("preflight wrote disk")}
    fn try_flush(&mut self)->Result<(),Error>{panic!("preflight flushed disk")}
    fn poll(&mut self)->Result<Option<Completion>,Error>{
        if self.pending{return Ok(None);}
        let Some(sector)=self.next.take() else{panic!("polled after completion")};
        let mut data:Vec<_>=(0..4096).map(|i|initial(sector+(i/512) as u64,i%512)).collect();
        let actual=if let Some((at,kind))=self.fault.filter(|(at,_)|*at==sector){
            match kind {
                0=>{data[4095]^=1;at},1=>{data.pop();at},2=>at+8,
                3=>return Ok(Some(Completion::Flush)),4=>return Err(Error::Device),5=>return Err(Error::Timeout),_=>unreachable!(),
            }
        }else{sector};
        Ok(Some(Completion::Read{sector:actual,data:data.into()}))
    }
}
#[test]fn preflight_reads_every_fixture_byte_once_and_never_writes(){
    let mut disk=Disk::default();let mut run=InitialRead::start(&mut disk).unwrap();
    for index in 0..16 {
        disk.pending=true;for _ in 0..3{assert!(!run.advance(&mut disk).unwrap());}
        disk.pending=false;assert_eq!(run.advance(&mut disk).unwrap(),index==15);
    }
    assert_eq!(disk.requests,(0..128).step_by(8).collect::<Vec<_>>());
    for _ in 0..3 {assert!(run.advance(&mut disk).unwrap());}
}
#[test]fn preflight_rejects_bad_data_receipts_and_transport_errors_at_every_chunk(){
    for sector in (0..128).step_by(8) {for kind in 0..6 {
        let mut disk=Disk{fault:Some((sector,kind)),..Disk::default()};let mut run=InitialRead::start(&mut disk).unwrap();
        for _ in 0..sector/8 {assert!(!run.advance(&mut disk).unwrap());}
        assert_eq!(run.advance(&mut disk),Err(if kind==5{Error::Timeout}else{Error::Device}));
        assert_eq!(disk.requests.last(),Some(&sector));assert!(disk.next.is_none());
    }}
}
#[test]fn preflight_rejects_wrong_geometry_before_issuing_io(){
    for (sectors,limit) in [(0,8),(127,8),(129,8),(128,7)] {
        let mut disk=Disk{sectors,limit,..Disk::default()};
        assert!(matches!(InitialRead::start(&mut disk),Err(Error::Unsupported)));assert!(disk.requests.is_empty());
    }
}
