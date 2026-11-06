use aluminos_block::{BlockDevice,Completion,Error as IoError,Geometry};
use aluminos_ext4::{ReadInode,Error};
use std::{cell::RefCell,rc::Rc,fs::File,io::{Read,Seek,SeekFrom}};
#[derive(Default)]
struct Trace { requests:Vec<(u64,u32)>, polls:usize }
struct Disk {file:File,trace:Rc<RefCell<Trace>>,pending:Option<(u64,u32)>,delay:bool,corrupt_request:usize}
impl BlockDevice for Disk {
    fn geometry(&self)->Geometry {Geometry {sectors:self.file.metadata().unwrap().len()/512,read_only:true}}
    fn queue_depth(&self)->usize {4}
    fn max_transfer_sectors(&self)->u32 {128}
    fn supports_flush(&self)->bool {true}
    fn try_read(&mut self,sector:u64,count:u32)->Result<(),IoError> {
        assert!(self.pending.is_none());self.pending=Some((sector,count));self.delay=true;
        self.trace.borrow_mut().requests.push((sector,count));Ok(())
    }
    fn try_write(&mut self,_:u64,_:&[u8])->Result<(),IoError> {panic!("read-only admission wrote")}
    fn try_flush(&mut self)->Result<(),IoError> {panic!("read-only admission flushed")}
    fn poll(&mut self)->Result<Option<Completion>,IoError> {
        self.trace.borrow_mut().polls+=1;
        if self.delay {self.delay=false;return Ok(None);}
        let (sector,count)=self.pending.take().unwrap();
        let mut data=vec![0;count as usize*512];
        self.file.seek(SeekFrom::Start(sector*512)).unwrap();self.file.read_exact(&mut data).unwrap();
        if self.trace.borrow().requests.len()==self.corrupt_request {data.fill(0);}
        Ok(Some(Completion::Read {sector,data}))
    }
}
fn setup(corrupt_request:usize)->(Disk,Rc<RefCell<Trace>>) {
    let file=File::open(std::env::var_os("ALUMINOS_EXT4_TEST_IMAGE").unwrap()).unwrap();
    let trace=Rc::new(RefCell::new(Trace::default()));
    (Disk {file,trace:trace.clone(),pending:None,delay:false,corrupt_request},trace)
}
#[test]
fn real_allocated_inode_is_read_through_four_asynchronous_stages() {
    // Fresh e2fsprogs fixture creates extent-probe as inode 12; no production
    // code relies on this fixture identity.
    for (number,kind,size) in [(2,0x4000,4096),(12,0x8000,69632)] {
        let (disk,trace)=setup(0);let mut op=ReadInode::start(disk,number).unwrap();
        let mut result=None;
        for _ in 0..8 {
            let before=trace.borrow().polls;
            result=op.poll().unwrap();
            assert_eq!(trace.borrow().polls,before+1);
            if result.is_some() {break;}
        }
        let inode=result.unwrap();assert_eq!(inode.number,number);assert_eq!(inode.mode&0xf000,kind);assert_eq!(inode.size,size);
        assert_eq!(trace.borrow().requests.len(),4);
        assert!(matches!(op.poll(),Err(Error::State)));
        assert_eq!(trace.borrow().polls,8);
    }
}
#[test]
fn corruption_at_each_stage_prevents_later_io_and_handle_publication() {
    for bad in 1..=4 {
        let (disk,trace)=setup(bad);let mut op=ReadInode::start(disk,12).unwrap();
        loop {
            match op.poll() {Ok(None)=>{},Ok(Some(_))=>panic!("corrupt inode accepted"),Err(Error::Corrupt)=>break,other=>panic!("{other:?}")}
        }
        assert_eq!(trace.borrow().requests.len(),bad);
        let polls=trace.borrow().polls;assert!(matches!(op.poll(),Err(Error::State)));assert_eq!(trace.borrow().polls,polls);
    }
}
#[test]
fn unallocated_inode_is_rejected_before_reading_its_table_entry() {
    let (disk,trace)=setup(0);let mut op=ReadInode::start(disk,13).unwrap();
    loop {match op.poll() {Ok(None)=>{},Err(Error::NotFound)=>break,other=>panic!("{other:?}")}}
    assert_eq!(trace.borrow().requests.len(),3);
}
