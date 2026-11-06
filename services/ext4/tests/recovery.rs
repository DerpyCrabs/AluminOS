use aluminos_block::{BlockDevice,Completion,Error as Io,Geometry};
use aluminos_ext4::{InspectJournal,JournalImage,Error};
use std::{cell::RefCell,rc::Rc,collections::BTreeMap,fs::File,io::{Read,Seek,SeekFrom}};
#[derive(Default)]
struct State {volatile:BTreeMap<u64,Vec<u8>>,stable:BTreeMap<u64,Vec<u8>>,writes:usize,flushes:usize,polls:usize,fail_write:bool,fail_flush:bool,wrong_identity:bool,self_target:bool,two_blocks:bool,completed:Vec<u64>,header:Option<(u64,u32)>}
enum Request {Read(u64,u32),Write(u64,Vec<u8>),Flush}
struct Disk {file:File,state:Rc<RefCell<State>>,queue:Vec<Request>,delay:bool,reads:usize,readonly:bool,flush:bool}
fn crc(mut c:u32,bytes:&[u8])->u32 {for &b in bytes {c^=u32::from(b);for _ in 0..8 {c=(c>>1)^if c&1!=0 {0x82f63b78}else{0};}}c}
impl BlockDevice for Disk {
    fn geometry(&self)->Geometry {Geometry{sectors:self.file.metadata().unwrap().len()/512,read_only:self.readonly}}
    fn queue_depth(&self)->usize {4}
    fn max_transfer_sectors(&self)->u32 {128}
    fn supports_flush(&self)->bool {self.flush}
    fn try_read(&mut self,sector:u64,count:u32)->Result<(),Io> {self.reads+=1;self.queue.push(Request::Read(sector,count));self.delay=true;Ok(())}
    fn try_write(&mut self,sector:u64,bytes:&[u8])->Result<(),Io> {
        assert!(!self.readonly);assert!(self.queue.len()<4);assert_eq!(bytes.len(),4096);
        self.state.borrow_mut().writes+=1;self.queue.push(Request::Write(sector,bytes.to_vec()));self.delay=true;Ok(())
    }
    fn try_flush(&mut self)->Result<(),Io> {assert!(self.flush);assert!(self.queue.is_empty());self.state.borrow_mut().flushes+=1;self.queue.push(Request::Flush);self.delay=true;Ok(())}
    fn poll(&mut self)->Result<Option<Completion>,Io> {
        self.state.borrow_mut().polls+=1;
        if self.delay {self.delay=false;return Ok(None);}
        let Some(request)=self.queue.pop() else {return Ok(None);};
        match request {
            Request::Read(sector,count)=>{
                let mut bytes=vec![0;count as usize*512];self.file.seek(SeekFrom::Start(sector*512)).unwrap();self.file.read_exact(&mut bytes).unwrap();
                let mut state=self.state.borrow_mut();
                if self.reads==7 {state.header=Some((sector/8,crc(!0,&bytes[48..64])));}
                if state.two_blocks {if let Some((header,seed))=state.header {
                    let descriptor=(header+1)*8;
                    if sector<=descriptor&&descriptor+32<=sector+u64::from(count) {
                        let start=((descriptor-sector)*512) as usize;
                        // Extend this model transaction to two payload blocks.
                        // It is never written to a host image or real filesystem.
                        bytes.copy_within(start+8192..start+12288,start+12288);
                        bytes.copy_within(start+4096..start+8192,start+8192);
                        let data=&mut bytes[start..start+4096];
                        let target=u32::from_be_bytes(data[12..16].try_into().unwrap());
                        let checksum=u32::from_be_bytes(data[24..28].try_into().unwrap());
                        data[16..20].copy_from_slice(&0u32.to_be_bytes());
                        data[44..48].copy_from_slice(&(target+1).to_be_bytes());
                        data[48..52].copy_from_slice(&10u32.to_be_bytes());
                        data[52..56].fill(0);data[56..60].copy_from_slice(&checksum.to_be_bytes());
                        data[4092..4096].fill(0);let sum=crc(seed,data);data[4092..4096].copy_from_slice(&sum.to_be_bytes());
                    }
                }}
                if state.self_target {if let Some((header,seed))=state.header {
                    let descriptor=(header+1)*8;
                    if sector<=descriptor&&descriptor+8<=sector+u64::from(count) {
                        let start=((descriptor-sector)*512) as usize;let data=&mut bytes[start..start+4096];
                        data[12..16].copy_from_slice(&(header as u32).to_be_bytes());data[4092..4096].fill(0);
                        let checksum=crc(seed,data);data[4092..4096].copy_from_slice(&checksum.to_be_bytes());
                    }
                }}
                Ok(Some(Completion::Read{sector,data:bytes}))
            },
            Request::Write(sector,bytes)=>{
                let mut state=self.state.borrow_mut();if state.fail_write {return Err(Io::Device);}
                state.completed.push(sector);state.volatile.insert(sector,bytes);
                Ok(Some(Completion::Write{sector:sector+if state.wrong_identity{8}else{0},sectors:8}))
            },
            Request::Flush=>{
                let mut state=self.state.borrow_mut();if state.fail_flush {return Err(Io::Device);}
                let pending=std::mem::take(&mut state.volatile);state.stable.extend(pending);Ok(Some(Completion::Flush))
            },
        }
    }
}
fn setup()->(Disk,Rc<RefCell<State>>) {
    let state=Rc::new(RefCell::new(State::default()));
    let file=File::open(std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap()).unwrap();
    (Disk{file,state:state.clone(),queue:Vec::new(),delay:false,reads:0,readonly:false,flush:true},state)
}
fn capture(disk:Disk)->JournalImage<Disk> {
    let mut op=InspectJournal::start(disk).unwrap();
    for _ in 0..10000 {if let Some(image)=op.poll().unwrap(){return image;}}
    panic!("capture did not terminate")
}
#[test]
fn replay_durability_requires_flush_completion_and_preserves_dirty_marker() {
    let (disk,state)=setup();let image=capture(disk);let plan=image.plan(8).unwrap();
    assert_eq!(plan.block_count(),1);assert_eq!(state.borrow().writes,0);
    let mut writer=plan.apply().unwrap();let mut done=false;
    for _ in 0..100 {
        let before=state.borrow().polls;let result=writer.poll().unwrap();assert!(state.borrow().polls<=before+1);
        if let Some(durable)=result {
            assert_eq!(durable.replayed_blocks(),1);assert_ne!(u32::from_le_bytes(durable.original_superblock()[96..100].try_into().unwrap())&4,0);done=true;break;
        }
        assert!(state.borrow().stable.is_empty(),"not durable before flush completion");
    }
    assert!(done);assert_eq!(state.borrow().flushes,1);
    assert_eq!(state.borrow().stable.len(),1);assert!(state.borrow().stable.values().all(|bytes|bytes==&vec![b'R';4096]));
    assert!(matches!(writer.poll(),Err(Error::State)));
}
#[test]
fn replay_io_errors_never_publish_durability_or_clear_recovery_marker() {
    for stage in 0..3 {
        let (disk,state)=setup();let plan=capture(disk).plan(8).unwrap();
        {let mut s=state.borrow_mut();s.fail_write=stage==0;s.fail_flush=stage==1;s.wrong_identity=stage==2;}
        let mut writer=plan.apply().unwrap();let mut failed=false;
        for _ in 0..100 {match writer.poll(){Ok(None)=>{},Err(_)=>{failed=true;break;},Ok(Some(_))=>panic!("failed IO acknowledged")}}
        assert!(failed);assert!(state.borrow().stable.is_empty());assert_eq!(state.borrow().flushes,usize::from(stage==1));
        let polls=state.borrow().polls;assert!(matches!(writer.poll(),Err(Error::State)));assert_eq!(state.borrow().polls,polls);
    }
}
#[test]
fn readonly_missing_flush_and_journal_self_targets_are_rejected_before_writes() {
    for mode in 0..3 {
        let (mut disk,state)=setup();disk.readonly=mode==0;disk.flush=mode!=1;state.borrow_mut().self_target=mode==2;
        let plan=capture(disk).plan(8);
        if mode==2 {assert!(matches!(plan,Err(Error::Corrupt)));}
        else {assert!(plan.unwrap().apply().is_err());}
        assert_eq!(state.borrow().writes,0);assert_eq!(state.borrow().flushes,0);
    }
}

#[test]
fn replay_acquires_reversed_completions_before_submitting_the_barrier() {
    let (disk,state)=setup();state.borrow_mut().two_blocks=true;
    let plan=capture(disk).plan(8).unwrap();assert_eq!(plan.block_count(),2);
    let mut writer=plan.apply().unwrap();let mut done=false;
    for _ in 0..100 {
        if let Some(result)=writer.poll().unwrap(){assert_eq!(result.replayed_blocks(),2);done=true;break;}
        if state.borrow().completed.len()<2 {assert_eq!(state.borrow().flushes,0);}
    }
    assert!(done);let state=state.borrow();
    assert_eq!(state.completed.len(),2);assert!(state.completed[0]>state.completed[1]);
    assert_eq!(state.stable.len(),2);assert_eq!(state.flushes,1);
}
