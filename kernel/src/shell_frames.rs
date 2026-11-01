//! Retained layout/configure metadata carried by the actual display-list queue.
//! Metadata never pins a producer's old pixel buffers.
#![forbid(unsafe_code)]
use alloc::{collections::BTreeMap,sync::Arc,vec::Vec};
use aluminos_desktop::ShellFrame;
use aluminos_desktop::presentation::{Slot,Submission as ReadySubmission};
pub struct Ready {
    pub capture:Arc<Capture>,
    pub image:aluminos_scene::Image,
    pub revision:u64,
}
#[derive(Clone)]
pub struct Capture {
    pub view:u64,
    pub configure:u64,
    pub viewport:(u32,u32),
    pub layout:Option<(u64,Arc<ShellFrame>)>,
    pub regions:Vec<(u64,aluminos_scene::Rect)>,
}
struct Submission {capture:Arc<Capture>,readers:usize}
pub struct Frames {next:u64,layout:Option<(u64,Arc<ShellFrame>)>,entries:BTreeMap<u64,Submission>,ready:BTreeMap<u64,Slot<Ready>>}
impl Frames {
    pub const fn new()->Self {Self{next:0,layout:None,entries:BTreeMap::new(),ready:BTreeMap::new()}}
    fn identity(&mut self)->u64 {self.next=self.next.checked_add(1).expect("frame identity exhausted");self.next}
    pub fn invalidate_layout(&mut self) {self.layout=None;}
    pub fn submit(&mut self,frame:ShellFrame)->u64 {
        let id=self.identity();self.layout=Some((id,Arc::new(frame)));id
    }
    pub fn capture(&mut self,view:u64,configure:u64,viewport:(u32,u32))->u64 {
        self.capture_regions(view,configure,viewport,Vec::new())
    }
    pub fn capture_regions(&mut self,view:u64,configure:u64,viewport:(u32,u32),regions:Vec<(u64,aluminos_scene::Rect)>)->u64 {
        assert!(view!=0 && viewport.0!=0 && viewport.1!=0,"authenticated recording viewport");
        let id=self.identity();
        let layout=if view==2 {self.layout.clone()} else {None};
        self.ready.entry(view).or_default();
        self.entries.insert(id,Submission{capture:Arc::new(Capture{view,configure,viewport,layout,regions}),readers:1});id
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
    pub fn publish(&mut self,frame:Ready)->Option<Ready> {
        let sequence=self.identity();
        let Some(slot)=self.ready.get_mut(&frame.capture.view) else{return Some(frame);};
        match slot.submit(ReadySubmission{sequence,frame}) {
            Ok(old)=>old.map(|s|s.frame),Err(rejected)=>Some(rejected.frame),
        }
    }
    pub fn take_ready(&mut self)->Vec<Ready> {
        self.ready.values_mut().filter_map(|slot|slot.take().map(|s|s.frame)).collect()
    }
    pub fn retire(&mut self,live:impl Fn(u64)->bool)->Vec<Ready> {
        let mut retired=Vec::new();
        self.ready.retain(|view,slot| {
            if live(*view) {return true;}
            if let Some(frame)=slot.close() {retired.push(frame.frame);}
            false
        });
        retired
    }
}
