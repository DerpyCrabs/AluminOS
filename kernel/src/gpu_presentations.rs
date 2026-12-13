//! Display receipts for changes spanning independently scheduled outputs.
//! A slow output delays acknowledgements, never another output's submissions.
#![forbid(unsafe_code)]
extern crate alloc;
use alloc::{collections::VecDeque,vec::Vec};
pub struct Pending<T> {pub outputs:Vec<(usize,u64)>,pub value:T}
pub struct Queue<T> {completed:Vec<u64>,pending:VecDeque<Pending<T>>}
impl<T> Queue<T> {
    pub fn new(outputs:usize)->Self {Self {completed:alloc::vec![0;outputs],pending:VecDeque::new()}}
    pub fn push(&mut self,outputs:Vec<(usize,u64)>,value:T)->Result<(),()> {
        for (i,&(output,frame)) in outputs.iter().enumerate() {
            if output>=self.completed.len() || frame==0 || outputs[..i].iter().any(|&(other,_)|other==output) {return Err(());}
        }
        self.pending.push_back(Pending {outputs,value});Ok(())
    }
    pub fn complete(&mut self,output:usize,frame:u64)->Result<(),()> {
        let previous=self.completed.get_mut(output).ok_or(())?;
        if previous.checked_add(1)!=Some(frame) {return Err(());}
        *previous=frame;Ok(())
    }
    /// WSI timelines are independent. The input stream still uses FIFO below.
    pub fn take_independent(&mut self) -> Option<Pending<T>> {
        let index = self.pending.iter().position(|p|
            p.outputs.iter().all(|&(i, n)| self.completed[i] >= n))?;
        self.pending.remove(index)
    }
    pub fn take_ready(&mut self)->Option<Pending<T>> {
        let first=self.pending.front()?;
        first.outputs.iter().all(|&(output,frame)|self.completed[output]>=frame).then(||self.pending.pop_front().unwrap())
    }
}
