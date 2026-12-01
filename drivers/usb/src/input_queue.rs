//! Bounded complete-report handoff from the USB owner to an input consumer.
use alloc::{collections::VecDeque,vec::Vec};
use aluminos_input::{Axis,Event,InputSink};
pub const MAX_BATCHES:usize=64;
pub const MAX_EVENTS:usize=256;
pub enum Report {
    Resynchronize,
    Events(Vec<Event>, Option<u64>),
}
impl Report {
    pub fn deliver(self, sink: &mut dyn InputSink) {
        match self {
            Self::Resynchronize => sink.batch(&[Event::Resynchronize]),
            Self::Events(events, Some(ns)) => sink.batch_at(&events, ns),
            Self::Events(events, None) => sink.batch(&events),
        }
    }
}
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
        if last.try_reserve(merged_len.saturating_sub(last.len())).is_err() {return false;}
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
        let mut batch = Vec::new();
        if batch.try_reserve_exact(events.len()).is_err() || self.batches.try_reserve(1).is_err() {
            self.batches.clear();
            self.events = 0;
            self.lost = true;
            return;
        }
        batch.extend_from_slice(events);
        self.events += batch.len();
        self.batches.push_back((batch, observed_ns));
    }
    /// Budget counts complete reports; never split a key/pointer report.
    pub fn drain(&mut self,budget:usize,sink:&mut dyn InputSink)->usize {
        let mut count = 0;
        while count < budget {
            let Some(report) = self.pop() else { break };
            report.deliver(sink);
            count += 1;
        }
        count
    }
    pub fn pop(&mut self) -> Option<Report> {
        if core::mem::take(&mut self.lost) { return Some(Report::Resynchronize) }
        let (events, stamp) = self.batches.pop_front()?;
        self.events -= events.len();
        Some(Report::Events(events, stamp))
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
