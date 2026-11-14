use aluminos_block::{BlockDevice,Completion,Error as IoError,Geometry};
use aluminos_ext4::{Probe,Error};
use std::{cell::RefCell,rc::Rc};
struct Device { bytes: Vec<u8>, calls: Rc<RefCell<Vec<&'static str>>>, submitted: bool, delayed: bool, fault: u8 }
impl BlockDevice for Device {
    fn geometry(&self)->Geometry { Geometry {sectors:128*1024*1024/512,read_only:false} }
    fn queue_depth(&self)->usize { 4 }
    fn max_transfer_sectors(&self)->u32 { 128 }
    fn try_read(&mut self,sector:u64,count:u32)->Result<(),IoError> {
        assert_eq!((sector,count),(2,2)); assert!(!self.submitted);
        self.submitted=true; self.calls.borrow_mut().push("submit"); Ok(())
    }
    fn try_write(&mut self,_:u64,_:&[u8])->Result<(),IoError> { panic!("admission must not write") }
    fn supports_flush(&self)->bool { true }
    fn try_flush(&mut self)->Result<(),IoError> { panic!("admission must not flush") }
    fn poll(&mut self)->Result<Option<Completion>,IoError> {
        assert!(self.submitted); self.calls.borrow_mut().push("poll");
        if !self.delayed { self.delayed=true; return Ok(None); }
        if self.fault==1 { return Err(IoError::Device); }
        let mut data=self.bytes.clone();
        if self.fault==2 { data.pop(); }
        if self.fault==4 { data[100]^=1; }
        Ok(Some(Completion::Read {sector:if self.fault==3 {3} else {2},data:data.into()}))
    }
}
fn fixture()->Vec<u8> {
    use std::io::{Read,Seek,SeekFrom};
    let mut file=std::fs::File::open(std::env::var_os("ALUMINOS_EXT4_TEST_IMAGE").expect("ext4-check fixture required")).unwrap();
    file.seek(SeekFrom::Start(1024)).unwrap(); let mut data=vec![0;1024];file.read_exact(&mut data).unwrap();data
}
#[test]
fn actual_ext4_superblock_uses_nonblocking_native_block_contract() {
    let calls=Rc::new(RefCell::new(vec![]));
    let mut probe=Probe::start(Device {bytes:fixture(),calls:calls.clone(),submitted:false,delayed:false,fault:0}).unwrap();
    assert_eq!(&*calls.borrow(), &["submit"]);
    assert_eq!(probe.poll(),Ok(None));
    assert_eq!(&*calls.borrow(), &["submit","poll"]);
    let result=probe.poll().unwrap().unwrap(); assert_eq!(result.blocks,32768);
    assert_eq!(probe.poll(),Err(Error::State));
    assert_eq!(&*calls.borrow(), &["submit","poll","poll"]);
}
#[test]
fn io_identity_length_and_checksum_errors_are_terminal() {
    for fault in 1..=4 {
        let calls=Rc::new(RefCell::new(vec![]));
        let mut probe=Probe::start(Device {bytes:fixture(),calls:calls.clone(),submitted:false,delayed:false,fault}).unwrap();
        assert_eq!(probe.poll(),Ok(None));
        assert!(probe.poll().is_err());
        assert_eq!(probe.poll(),Err(Error::State));
        assert_eq!(calls.borrow().len(),3);
    }
}
