//! Bounded complete-report handoff from the USB owner to an input consumer.
use crate::usbp_ffi as ffi;
use alloc::vec::Vec;
use aluminos_input::{Event, InputSink};
pub const MAX_BATCHES: usize = 64;
pub const MAX_EVENTS: usize = 256;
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
pub struct Queue {
    state: ffi::UsbQueue,
    batches: Vec<ffi::UsbBatch>,
    events: Vec<ffi::UsbEvent>,
    scratch: Vec<ffi::UsbEvent>,
}
impl Queue {
    pub fn ready(&self) -> bool {
        self.state.lost || self.state.batches != 0
    }

    // Empty queues are frequently taken by the desktop. Allocate the fixed
    // backing storage only on first use and reuse the conversion buffer.
    fn prepare(&mut self, n: usize) -> bool {
        self.scratch.clear();
        if self.scratch.try_reserve_exact(n).is_err() {
            return false;
        }
        if self.batches.is_empty() {
            if self.batches.try_reserve_exact(MAX_BATCHES).is_err()
                || self.events.try_reserve_exact(MAX_EVENTS).is_err()
            {
                return false;
            }
            self.batches.resize(MAX_BATCHES, Default::default());
            self.events.resize(MAX_EVENTS, Default::default());
        }
        true
    }

    pub fn push(&mut self, events: &[Event]) {
        self.push_observed(events, None);
    }
    pub fn push_observed(&mut self, events: &[Event], observed_ns: Option<u64>) {
        if self.state.closed || events.is_empty() {
            return;
        }
        if !self.prepare(events.len()) {
            self.state = ffi::UsbQueue {
                lost: true,
                ..Default::default()
            };
            return;
        }
        self.scratch
            .extend(events.iter().copied().map(ffi::UsbEvent::encode));
        let stamp = ffi::UsbBatch {
            count: events.len(),
            timed: observed_ns.is_some(),
            ns: observed_ns.unwrap_or_default(),
        };
        self.state = ffi::usbp_push(
            self.state,
            &mut self.batches,
            &mut self.events,
            &self.scratch,
            stamp,
        );
        debug_assert_eq!(self.state.error, 0);
        if events.len() > MAX_EVENTS {
            self.scratch = Vec::new();
        }
    }
    /// Budget counts complete reports; never split a key/pointer report.
    pub fn drain(&mut self, budget: usize, sink: &mut dyn InputSink) -> usize {
        let mut count = 0;
        while count < budget {
            let Some(report) = self.pop() else { break };
            report.deliver(sink);
            count += 1;
        }
        count
    }
    pub fn pop(&mut self) -> Option<Report> {
        if !self.ready() {
            return None;
        }
        let lost = self.state.lost;
        let n = if lost {
            1
        } else {
            self.batches[self.state.head].count
        };
        if !self.prepare(n) {
            self.state = ffi::UsbQueue {
                closed: self.state.closed,
                ..Default::default()
            };
            return Some(Report::Resynchronize);
        }
        self.scratch.resize(n, Default::default());
        self.state = ffi::usbp_pop(self.state, &self.batches, &self.events, &mut self.scratch);
        debug_assert_eq!(self.state.error, 0);
        if !self.state.delivered {
            return None;
        }
        if lost {
            return Some(Report::Resynchronize);
        }
        let batch = self.state.batch;
        let mut events = Vec::new();
        if events.try_reserve_exact(batch.count).is_err() {
            return Some(Report::Resynchronize);
        }
        events.extend(
            self.scratch[..batch.count]
                .iter()
                .copied()
                .map(ffi::UsbEvent::decode),
        );
        Some(Report::Events(events, batch.timed.then_some(batch.ns)))
    }
    /// One final release/reset receipt, then no new input may be published.
    pub fn close(&mut self) {
        self.state = ffi::usbp_close(self.state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aluminos_input::{Axis, Button, Key, KeyState, MediaKey};
    #[derive(Default)]
    struct Sink(Vec<Vec<Event>>);
    impl InputSink for Sink {
        fn batch(&mut self, e: &[Event]) {
            self.0.push(e.to_vec());
        }
    }
    fn key(state: KeyState) -> Event {
        Event::Key {
            key: Key::Us('a'),
            state,
        }
    }
    #[test]
    fn complete_reports_budget_and_repeated_wraps() {
        let mut q = Queue::default();
        let mut sink = Sink::default();
        let pair = [key(KeyState::Pressed), key(KeyState::Released)];
        for _ in 0..256 {
            q.push(&pair);
            assert_eq!(q.drain(0, &mut sink), 0);
            assert!(q.ready());
            assert_eq!(q.drain(1, &mut sink), 1);
            assert!(!q.ready());
        }
        assert_eq!(sink.0, alloc::vec![pair.to_vec();256]);
    }
    #[test]
    fn stalled_consumer_preserves_mouse_distance_and_click_order() {
        let mut q = Queue::default();
        let mut sink = Sink::default();
        let motion = |delta| Event::Relative {
            axis: Axis::X,
            delta,
        };
        for _ in 0..1000 {
            q.push(&[motion(4)]);
        }
        q.push(&[motion(-9)]);
        q.push(&[key(KeyState::Pressed)]);
        for _ in 0..1000 {
            q.push(&[motion(3)]);
        }
        q.drain(64, &mut sink);
        assert_eq!(
            sink.0,
            alloc::vec![
                alloc::vec![motion(4000)],
                alloc::vec![motion(-9)],
                alloc::vec![key(KeyState::Pressed)],
                alloc::vec![motion(3000)]
            ]
        );
    }
    #[test]
    fn queued_motion_preserves_oldest_observation_across_budgeted_drains() {
        #[derive(Default)]
        struct Observations(Vec<(Vec<Event>, u64)>);
        impl InputSink for Observations {
            fn batch(&mut self, _: &[Event]) {
                panic!("lost USB observation");
            }
            fn batch_at(&mut self, events: &[Event], ns: u64) {
                self.0.push((events.to_vec(), ns));
            }
        }
        let mut queue = Queue::default();
        let mut sink = Observations::default();
        let motion = |delta| Event::Relative {
            axis: Axis::X,
            delta,
        };
        queue.push_observed(&[motion(2)], Some(10));
        queue.push_observed(&[motion(3)], Some(20));
        queue.push_observed(&[motion(-1)], Some(30));
        assert_eq!(queue.drain(1, &mut sink), 1);
        assert_eq!(queue.drain(1, &mut sink), 1);
        assert_eq!(
            sink.0,
            [(alloc::vec![motion(5)], 10), (alloc::vec![motion(-1)], 30)]
        );
    }
    #[test]
    fn overflow_releases_held_state_before_retaining_new_reports() {
        for large in [false, true] {
            let mut q = Queue::default();
            let mut sink = Sink::default();
            if large {
                q.push(&alloc::vec![key(KeyState::Pressed);MAX_EVENTS]);
            } else {
                for _ in 0..MAX_BATCHES {
                    q.push(&[key(KeyState::Pressed)]);
                }
            }
            q.push(&[key(KeyState::Released)]);
            assert_eq!(q.drain(1, &mut sink), 1);
            assert!(q.ready());
            assert_eq!(q.drain(1, &mut sink), 1);
            assert!(!q.ready());
            assert_eq!(
                sink.0,
                alloc::vec![
                    alloc::vec![Event::Resynchronize],
                    alloc::vec![key(KeyState::Released)]
                ]
            );
        }
    }
    #[test]
    fn merging_a_second_axis_respects_the_event_limit() {
        let mut q = Queue::default();
        let mut sink = Sink::default();
        q.push(&alloc::vec![key(KeyState::Pressed); MAX_EVENTS - 1]);
        q.push(&[Event::Relative {
            axis: Axis::X,
            delta: 1,
        }]);
        let vertical = Event::Relative {
            axis: Axis::Y,
            delta: 1,
        };
        q.push(&[vertical]);
        q.push(&[key(KeyState::Released)]);
        q.drain(MAX_BATCHES, &mut sink);
        assert_eq!(
            sink.0,
            alloc::vec![
                alloc::vec![Event::Resynchronize],
                alloc::vec![vertical],
                alloc::vec![key(KeyState::Released)]
            ]
        );
    }
    #[test]
    fn oversize_and_close_cannot_leak_old_or_late_keys() {
        let mut q = Queue::default();
        let mut sink = Sink::default();
        q.push(&alloc::vec![key(KeyState::Pressed);MAX_EVENTS+1]);
        q.drain(8, &mut sink);
        q.push(&[key(KeyState::Pressed)]);
        q.close();
        q.close();
        q.push(&[key(KeyState::Pressed)]);
        q.drain(8, &mut sink);
        assert_eq!(sink.0, alloc::vec![alloc::vec![Event::Resynchronize];2]);
        assert!(!q.ready());
    }

    #[test]
    fn non_motion_batches_round_trip_all_payloads() {
        let input = [
            Event::Key {
                key: Key::Us('界'),
                state: KeyState::Repeat,
            },
            Event::Key {
                key: Key::Function(255),
                state: KeyState::Released,
            },
            Event::Key {
                key: Key::Media(MediaKey::BrightnessDown),
                state: KeyState::Pressed,
            },
            Event::Button {
                button: Button::Contact,
                pressed: true,
            },
            Event::Absolute {
                axis: Axis::X,
                position: u16::MAX,
            },
            Event::Scroll {
                axis: Axis::Y,
                steps: i32::MIN,
            },
            Event::ScrollPrecise {
                axis: Axis::X,
                units: i32::MAX,
            },
            Event::Pen {
                pressure: u16::MAX,
                eraser: true,
            },
            Event::Resynchronize,
        ];
        let mut queue = Queue::default();
        queue.push_observed(&input, Some(0));
        let Some(Report::Events(output, Some(0))) = queue.pop() else {
            panic!()
        };
        assert_eq!(output, input);
    }
}
