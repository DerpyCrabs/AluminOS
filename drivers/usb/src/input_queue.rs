//! Bounded complete-report handoff from the USB owner to an input consumer.
use alloc::{collections::VecDeque,vec::Vec};
use aluminos_input::{Axis,Event,InputSink};
pub const MAX_BATCHES:usize=64;
pub const MAX_EVENTS:usize=256;
#[derive(Default)]
pub struct Queue {batches:VecDeque<(Vec<Event>, Option<u64>)>,events:usize,lost:bool,closed:bool}
impl Queue {
    pub fn ready(&self)->bool {self.lost || !self.batches.is_empty()}
    // Motion on one axis may be added before clamping only while its direction
    // stays the same. Never fold a reversal, wheel step or button transition.
    fn merge_motion(&mut self,incoming:&[Event],observed_ns:Option<u64>)->bool {
        let Some((last,first_ns))=self.batches.back_mut() else{return false;};
        let mut axes=[0i32;2];
        for event in last.iter().chain(incoming) {
            let Event::Relative{axis,delta}=*event else{return false;};
            let i=match axis {Axis::X=>0,Axis::Y=>1};
            if axes[i]!=0 && delta!=0 && axes[i].signum()!=delta.signum(){return false;}
            let Some(sum)=axes[i].checked_add(delta) else{return false;};
            axes[i]=sum;
        }
        let retained = self.events - last.len();
        let merged_len = axes.iter().filter(|&&delta| delta != 0).count();
        if merged_len > MAX_EVENTS - retained {return false;}
        if let Some(ns) = observed_ns {
            *first_ns = Some(first_ns.map_or(ns, |first| first.min(ns)));
        }
        self.events = retained;
        last.clear();
        for (axis,delta) in [Axis::X,Axis::Y].into_iter().zip(axes) {
            if delta!=0 {last.push(Event::Relative{axis,delta});}
        }
        self.events+=last.len();
        true
    }
    pub fn push(&mut self,events:&[Event]) {
        self.push_observed(events, None);
    }
    pub fn push_observed(&mut self, events: &[Event], observed_ns: Option<u64>) {
        if self.closed || events.is_empty(){return;}
        if self.merge_motion(events, observed_ns){return;}
        if self.batches.len()==MAX_BATCHES || events.len()>MAX_EVENTS-self.events {
            self.batches.clear();self.events=0;self.lost=true;
        }
        if events.len()>MAX_EVENTS {return;}
        self.events+=events.len();self.batches.push_back((events.to_vec(),observed_ns));
    }
    /// Budget counts complete reports; never split a key/pointer report.
    pub fn drain(&mut self,budget:usize,sink:&mut dyn InputSink)->usize {
        if budget==0{return 0;}
        let mut count=0;
        if self.lost {sink.batch(&[Event::Resynchronize]);self.lost=false;count+=1;}
        while count<budget {
            let Some((batch,stamp))=self.batches.pop_front() else{break;};
            self.events-=batch.len();
            if let Some(ns)=stamp {sink.batch_at(&batch,ns);} else {sink.batch(&batch);}
            count+=1;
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
    #[test]fn stalled_consumer_preserves_mouse_distance_and_click_order(){
        let mut q=Queue::default();let mut sink=Sink::default();
        let motion=|delta| Event::Relative{axis:Axis::X,delta};
        for _ in 0..1000 {q.push(&[motion(4)]);}
        q.push(&[motion(-9)]);q.push(&[key(KeyState::Pressed)]);
        for _ in 0..1000 {q.push(&[motion(3)]);}
        q.drain(64,&mut sink);
        assert_eq!(sink.0,alloc::vec![alloc::vec![motion(4000)],alloc::vec![motion(-9)],alloc::vec![key(KeyState::Pressed)],alloc::vec![motion(3000)]]);
    }
    #[test]
    fn queued_motion_preserves_oldest_observation_across_budgeted_drains() {
        #[derive(Default)]
        struct Observations(Vec<(Vec<Event>,u64)>);
        impl InputSink for Observations {
            fn batch(&mut self,_:&[Event]) { panic!("lost USB observation"); }
            fn batch_at(&mut self, events:&[Event], ns:u64) { self.0.push((events.to_vec(),ns)); }
        }
        let mut queue=Queue::default();
        let mut sink=Observations::default();
        let motion=|delta| Event::Relative{axis:Axis::X,delta};
        queue.push_observed(&[motion(2)],Some(10));
        queue.push_observed(&[motion(3)],Some(20));
        queue.push_observed(&[motion(-1)],Some(30));
        assert_eq!(queue.drain(1,&mut sink),1);
        assert_eq!(queue.drain(1,&mut sink),1);
        assert_eq!(sink.0,[(alloc::vec![motion(5)],10),(alloc::vec![motion(-1)],30)]);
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
    #[test]
    fn merging_a_second_axis_respects_the_event_limit() {
        let mut q = Queue::default();
        let mut sink = Sink::default();
        q.push(&alloc::vec![key(KeyState::Pressed); MAX_EVENTS - 1]);
        q.push(&[Event::Relative { axis: Axis::X, delta: 1 }]);
        let vertical = Event::Relative { axis: Axis::Y, delta: 1 };
        q.push(&[vertical]);
        q.push(&[key(KeyState::Released)]);
        q.drain(MAX_BATCHES, &mut sink);
        assert_eq!(sink.0, alloc::vec![
            alloc::vec![Event::Resynchronize], alloc::vec![vertical], alloc::vec![key(KeyState::Released)]
        ]);
    }
    #[test]fn oversize_and_close_cannot_leak_old_or_late_keys(){
        let mut q=Queue::default();let mut sink=Sink::default();
        q.push(&alloc::vec![key(KeyState::Pressed);MAX_EVENTS+1]);q.drain(8,&mut sink);
        q.push(&[key(KeyState::Pressed)]);q.close();q.close();q.push(&[key(KeyState::Pressed)]);q.drain(8,&mut sink);
        assert_eq!(sink.0,alloc::vec![alloc::vec![Event::Resynchronize];2]);assert!(!q.ready());
    }
}
