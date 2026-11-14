use aluminos_block::{BlockDevice,Completion,Error as Io,Geometry};
use aluminos_ext4::{InspectOrphans,OrphanChain,Error};
use std::{cell::RefCell,rc::Rc,fs::File,io::{Read,Seek,SeekFrom},collections::BTreeMap};
#[derive(Default)]
struct Trace {reads:usize,polls:usize,fail:bool,wrong:bool}
struct Disk {file:File,trace:Rc<RefCell<Trace>>,pending:Option<(u64,u32)>,delay:bool,corrupt:usize,patches:BTreeMap<u64,Vec<u8>>}
impl Disk {
    fn bytes(&mut self,offset:u64,length:usize)->Vec<u8>{let mut data=vec![0;length];self.file.seek(SeekFrom::Start(offset)).unwrap();self.file.read_exact(&mut data).unwrap();data}
    fn inode(&mut self,number:u32,edit:impl FnOnce(&mut [u8])){
        let s=self.bytes(1024,1024);let per=u32::from_le_bytes(s[40..44].try_into().unwrap());let group=(number-1)/per;
        let gd=self.bytes(4096+u64::from(group)*64,64);let table=u64::from(u32::from_le_bytes(gd[8..12].try_into().unwrap()))|(u64::from(u32::from_le_bytes(gd[40..44].try_into().unwrap()))<<32);
        let address=table*4096+u64::from((number-1)%per)*256;let mut raw=self.bytes(address,256);edit(&mut raw);
        raw[124..126].fill(0);raw[130..132].fill(0);let seed=crc(crc(crc(!0,&s[104..120]),&number.to_le_bytes()),&raw[100..104]);let sum=crc(seed,&raw);
        raw[124..126].copy_from_slice(&(sum as u16).to_le_bytes());raw[130..132].copy_from_slice(&((sum>>16)as u16).to_le_bytes());self.patches.insert(address,raw);
    }
}
fn crc(mut c:u32,data:&[u8])->u32{for &b in data{c^=u32::from(b);for _ in 0..8{c=(c>>1)^if c&1!=0{0x82f63b78}else{0}}}c}
impl BlockDevice for Disk {
    fn geometry(&self)->Geometry{Geometry{sectors:self.file.metadata().unwrap().len()/512,read_only:true}}
    fn queue_depth(&self)->usize{4}
    fn max_transfer_sectors(&self)->u32{128}
    fn supports_flush(&self)->bool{false}
    fn try_read(&mut self,sector:u64,count:u32)->Result<(),Io>{assert!(self.pending.is_none());self.pending=Some((sector,count));self.delay=true;self.trace.borrow_mut().reads+=1;Ok(())}
    fn try_write(&mut self,_:u64,_:&[u8])->Result<(),Io>{panic!("orphan inspection wrote")}
    fn try_flush(&mut self)->Result<(),Io>{panic!("orphan inspection flushed")}
    fn poll(&mut self)->Result<Option<Completion>,Io>{
        self.trace.borrow_mut().polls+=1;if self.trace.borrow().fail{return Err(Io::Device)}
        if self.delay{self.delay=false;return Ok(None)}
        let (sector,count)=self.pending.take().expect("poll without request");let begin=sector*512;let end=begin+u64::from(count)*512;
        let mut data=self.bytes(begin,count as usize*512);
        for (&address,patch) in &self.patches {let a=begin.max(address);let b=end.min(address+patch.len()as u64);if a<b{data[(a-begin)as usize..(b-begin)as usize].copy_from_slice(&patch[(a-address)as usize..(b-address)as usize]);}}
        if self.trace.borrow().reads==self.corrupt{data.fill(0)}
        Ok(Some(Completion::Read{sector:if self.trace.borrow().wrong{sector+1}else{sector},data:data.into()}))
    }
}
fn setup(clean:bool)->(Disk,Rc<RefCell<Trace>>){
    let file=File::open(std::env::var_os(if clean{"ALUMINOS_EXT4_TEST_IMAGE"}else{"ALUMINOS_EXT4_ORPHAN_IMAGE"}).unwrap()).unwrap();let trace=Rc::new(RefCell::new(Trace::default()));
    (Disk{file,trace:trace.clone(),pending:None,delay:false,corrupt:0,patches:BTreeMap::new()},trace)
}
fn scan(mut op:InspectOrphans<Disk>,trace:&Rc<RefCell<Trace>>)->Result<OrphanChain<Disk>,Error>{
    for _ in 0..1000{let before=trace.borrow().polls;let result=op.poll();assert!(trace.borrow().polls<=before+1);match result{Ok(None)=>{},Ok(Some(chain))=>{assert!(matches!(op.poll(),Err(Error::State)));return Ok(chain)},Err(e)=>{assert!(matches!(op.poll(),Err(Error::State)));return Err(e)}}}panic!("orphan scan timeout")
}
#[test]
fn async_chain_admits_real_unlinked_inodes_without_cleaning_or_writing(){
    let (disk,trace)=setup(false);let chain=scan(InspectOrphans::start(disk,64).unwrap(),&trace).unwrap();
    assert_eq!(chain.inodes().iter().map(|i|(i.number,i.size)).collect::<Vec<_>>(),vec![(14,32768),(13,69632),(12,69632)]);
    assert!(chain.inodes().iter().all(|i|i.mode&0xf000==0x8000));assert_ne!(chain.superblock()[96]&4,0);
    assert_eq!(u32::from_le_bytes(chain.superblock()[232..236].try_into().unwrap()),14);assert_eq!(trace.borrow().reads,10);
    let disk=chain.into_device();let mut ordinary=aluminos_ext4::Probe::start(disk).unwrap();let mut rejected=false;
    for _ in 0..10{match ordinary.poll(){Ok(None)=>{},Err(Error::Unsupported)=>{rejected=true;break},_=>panic!("inspection authorized ordinary mount")}}assert!(rejected);
}
#[test]
fn empty_clean_chain_and_explicit_limits(){
    let (disk,trace)=setup(true);let chain=scan(InspectOrphans::start(disk,1).unwrap(),&trace).unwrap();assert!(chain.inodes().is_empty());assert_eq!(trace.borrow().reads,1);
    for limit in [0,4097]{let (disk,trace)=setup(false);assert!(matches!(InspectOrphans::start(disk,limit),Err(Error::Unsupported)));assert_eq!(trace.borrow().reads,0);}
    let (disk,trace)=setup(false);assert!(matches!(scan(InspectOrphans::start(disk,2).unwrap(),&trace),Err(Error::Unsupported)));
}
#[test]
fn corrupt_completions_and_transport_failures_never_publish_a_chain(){
    for corrupt in 1..=10{let (mut disk,trace)=setup(false);disk.corrupt=corrupt;assert!(scan(InspectOrphans::start(disk,64).unwrap(),&trace).is_err(),"accepted corruption at read {corrupt}");}
    for wrong in [false,true]{let (disk,trace)=setup(false);trace.borrow_mut().wrong=wrong;trace.borrow_mut().fail=!wrong;assert!(matches!(scan(InspectOrphans::start(disk,64).unwrap(),&trace),Err(Error::Corrupt|Error::Io(_))));}
}
#[test]
fn valid_checksum_cannot_hide_cycles_or_linked_inodes(){
    for (number,next) in [(14u32,14u32),(12,14),(13,14),(13,8),(13,0xffffffff),(13,17)] {
        let (mut disk,trace)=setup(false);disk.inode(number,|raw|raw[20..24].copy_from_slice(&next.to_le_bytes()));
        assert!(matches!(scan(InspectOrphans::start(disk,64).unwrap(),&trace),Err(Error::Corrupt)),"accepted orphan pointer {number}->{next}");
    }
    let (mut disk,trace)=setup(false);disk.inode(13,|raw|raw[26..28].copy_from_slice(&1u16.to_le_bytes()));assert!(matches!(scan(InspectOrphans::start(disk,64).unwrap(),&trace),Err(Error::Corrupt)));
}
