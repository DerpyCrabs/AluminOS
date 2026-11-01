//! Retained layout/configure metadata carried by the actual display-list queue.
//! Metadata never pins a producer's old pixel buffers.
#![forbid(unsafe_code)]
use alloc::{collections::BTreeMap,sync::Arc};
use aluminos_desktop::ShellFrame;
#[derive(Clone)]
pub struct Capture {
    pub view:u64,
    pub configure:u64,
    pub viewport:(u32,u32),
    pub layout:Option<(u64,Arc<ShellFrame>)>,
}
struct Submission {capture:Arc<Capture>,readers:usize}
pub struct Frames {next:u64,layout:Option<(u64,Arc<ShellFrame>)>,entries:BTreeMap<u64,Submission>}
impl Frames {
    pub const fn new()->Self {Self{next:0,layout:None,entries:BTreeMap::new()}}
    fn identity(&mut self)->u64 {self.next=self.next.checked_add(1).expect("frame identity exhausted");self.next}
    pub fn invalidate_layout(&mut self) {self.layout=None;}
    pub fn submit(&mut self,frame:ShellFrame)->u64 {
        let id=self.identity();self.layout=Some((id,Arc::new(frame)));id
    }
    pub fn capture(&mut self,view:u64,configure:u64,viewport:(u32,u32))->u64 {
        assert!(view!=0 && viewport.0!=0 && viewport.1!=0,"authenticated recording viewport");
        let id=self.identity();
        let layout=if view==2 {self.layout.clone()} else {None};
        self.entries.insert(id,Submission{capture:Arc::new(Capture{view,configure,viewport,layout}),readers:1});id
    }
    pub fn retain(&mut self,id:u64) {
        if id==0 {return;}
        let entry=self.entries.get_mut(&id).expect("live frame capture");
        entry.readers=entry.readers.checked_add(1).expect("frame reader overflow");
    }
    pub fn release(&mut self,id:u64) {
        if id==0 {return;}
        let entry=self.entries.get_mut(&id).expect("balanced frame release");
        entry.readers=entry.readers.checked_sub(1).expect("frame reader underflow");
        if entry.readers==0 {self.entries.remove(&id);}
    }
    pub fn get(&self,id:u64)->Option<Arc<Capture>> {self.entries.get(&id).map(|entry|entry.capture.clone())}
}
