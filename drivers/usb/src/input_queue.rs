//! Bounded complete-report handoff from the USB owner to an input consumer.
use alloc::{collections::VecDeque,vec::Vec};
use aluminos_input::{Event,InputSink};
pub const MAX_BATCHES:usize=64;
pub const MAX_EVENTS:usize=256;
#[derive(Default)]
pub struct Queue {batches:VecDeque<Vec<Event>>,events:usize,lost:bool,closed:bool}
impl Queue {
    pub fn ready(&self)->bool {self.lost || !self.batches.is_empty()}
    pub fn push(&mut self,events:&[Event]) {
        if self.closed || events.is_empty(){return;}
        if self.batches.len()==MAX_BATCHES || events.len()>MAX_EVENTS-self.events {
            self.batches.clear();self.events=0;self.lost=true;
        }
        if events.len()>MAX_EVENTS {return;}
        self.events+=events.len();self.batches.push_back(events.to_vec());
    }
    /// Budget counts complete reports; never split a key/pointer report.
    pub fn drain(&mut self,budget:usize,sink:&mut dyn InputSink)->usize {
        if budget==0{return 0;}
        let mut count=0;
        if self.lost {sink.batch(&[Event::Resynchronize]);self.lost=false;count+=1;}
        while count<budget {
            let Some(batch)=self.batches.pop_front() else{break;};
            self.events-=batch.len();sink.batch(&batch);count+=1;
        }count
    }
    /// One final release/reset receipt, then no new input may be published.
    pub fn close(&mut self){if !self.closed {self.batches.clear();self.events=0;self.lost=true;self.closed=true;}}
}
#[cfg(test)]mod tests {
    use super::*;use aluminos_input::{Key,KeyState};
    #[derive(Default)]struct Sink(Vec<Vec<Event>>);
    impl InputSink for Sink {fn batch(&mut self,e:&[Event]){self.0.push(e.to_vec());}}
    fn key(state:KeyState)->Event {Event::Key{key:Key::Us('a'),state}}
    #[test]fn complete_reports_budget_and_repeated_wraps(){
        let mut q=Queue::default();let mut sink=Sink::default();let pair=[key(KeyState::Pressed),key(KeyState::Released)];
        for _ in 0..256 {q.push(&pair);assert_eq!(q.drain(0,&mut sink),0);assert!(q.ready());assert_eq!(q.drain(1,&mut sink),1);assert!(!q.ready());}
        assert_eq!(sink.0,alloc::vec![pair.to_vec();256]);
    }
    #[test]fn overflow_releases_held_state_before_retaining_new_reports(){
        for large in [false,true] {
            let mut q=Queue::default();let mut sink=Sink::default();
            if large {q.push(&alloc::vec![key(KeyState::Pressed);MAX_EVENTS]);}else{for _ in 0..MAX_BATCHES {q.push(&[key(KeyState::Pressed)]);}}
            q.push(&[key(KeyState::Released)]);assert_eq!(q.drain(1,&mut sink),1);assert!(q.ready());
            assert_eq!(q.drain(1,&mut sink),1);assert!(!q.ready());
            assert_eq!(sink.0,alloc::vec![alloc::vec![Event::Resynchronize],alloc::vec![key(KeyState::Released)]]);
        }
    }
    #[test]fn oversize_and_close_cannot_leak_old_or_late_keys(){
        let mut q=Queue::default();let mut sink=Sink::default();
        q.push(&alloc::vec![key(KeyState::Pressed);MAX_EVENTS+1]);q.drain(8,&mut sink);
        q.push(&[key(KeyState::Pressed)]);q.close();q.close();q.push(&[key(KeyState::Pressed)]);q.drain(8,&mut sink);
        assert_eq!(sink.0,alloc::vec![alloc::vec![Event::Resynchronize];2]);assert!(!q.ready());
    }
}
