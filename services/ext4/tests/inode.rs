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

#[test]
fn all_metadata_zones_are_excluded_before_data_io() {
    use aluminos_ext4::InspectLayout;
    let (disk,trace)=setup(0);let mut op=InspectLayout::start(disk).unwrap();
    let ranges=loop {if let Some(ranges)=op.poll().unwrap() {break ranges;}};
    assert_eq!(trace.borrow().requests,vec![(2,2),(8,8)]);
    assert!(!ranges.permits_data(0,1));assert!(!ranges.permits_data(1,1));
    assert!(!ranges.permits_data(u64::MAX,2));assert!(!ranges.permits_data(32768,1));
    let mut file=File::open(std::env::var_os("ALUMINOS_EXT4_TEST_IMAGE").unwrap()).unwrap();
    file.seek(SeekFrom::Start(4096)).unwrap();let mut group=[0;64];file.read_exact(&mut group).unwrap();
    for offset in [0,4,8] {
        let block=u32::from_le_bytes(group[offset..offset+4].try_into().unwrap()) as u64;
        assert!(!ranges.permits_data(block,1));
        assert!(!ranges.permits_data(block-1,2));
    }
    assert!(ranges.permits_data(32767,1));
}

#[test]
fn flex_group_layout_includes_sparse_backup_superblocks() {
    let (mut disk,trace)=setup(0);
    disk.file=File::open(std::env::var_os("ALUMINOS_EXT4_LAYOUT_IMAGE").unwrap()).unwrap();
    let mut op=aluminos_ext4::InspectLayout::start(disk).unwrap();
    let ranges=loop {if let Some(ranges)=op.poll().unwrap(){break ranges;}};
    // Eight group descriptors share one page; each page is read only once.
    assert_eq!(trace.borrow().requests,vec![(2,2),(8,8)]);
    for group in [0,1,3,5,7] {
        assert!(!ranges.permits_data(group*32768,1));
        assert!(!ranges.permits_data(group*32768+1,1));
    }
    assert!(ranges.permits_data(2*32768,1));
    assert!(ranges.permits_data(4*32768,1));
}

#[test]
fn sparse_file_bytes_flow_through_native_io_without_repeated_metadata_reads() {
    use aluminos_ext4::{InspectFile,FileEvent};
    let (disk,trace)=setup(0);let mut op=InspectFile::start(disk,12).unwrap();
    let mut bytes=vec![];let mut ended=false;
    for _ in 0..100 {
        let polls=trace.borrow().polls;
        match op.poll().unwrap() {
            Some(FileEvent::Chunk{offset,bytes:chunk})=>{assert_eq!(offset,bytes.len() as u64);bytes.extend(chunk);},
            Some(FileEvent::End)=>{ended=true;break;},None=>{},
        }
        assert!(trace.borrow().polls<=polls+1);
    }
    assert!(ended);assert_eq!(bytes.len(),17*4096);
    for block in 0..17 {assert_eq!(&bytes[block*4096..(block+1)*4096],&vec![if block%2==0 {65+block as u8} else {0};4096]);}
    // layout(2), inode(4), one external leaf, nine data blocks; holes perform no I/O.
    assert_eq!(trace.borrow().requests.len(),16);
}

#[test]
fn corrupt_external_extent_never_reaches_data_reads() {
    use aluminos_ext4::{InspectFile,FileEvent};
    let (disk,trace)=setup(7);let mut op=InspectFile::start(disk,12).unwrap();
    for _ in 0..30 {
        match op.poll() {
            Ok(None)=>{},Err(Error::Corrupt)=>{
                assert_eq!(trace.borrow().requests.len(),7);
                let polls=trace.borrow().polls;
                assert!(matches!(op.poll(),Err(Error::State)));
                assert_eq!(trace.borrow().polls,polls);return;
            },Ok(Some(FileEvent::Chunk{..}))=>panic!("unverified tree exposed bytes"),other=>panic!("{other:?}"),
        }
    }
    panic!("operation did not terminate");
}
