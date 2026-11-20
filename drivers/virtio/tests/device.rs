mod support;
use aluminos_input::{Axis, Button, Event, InputSink, InputSource, Key, KeyState, Led};
use aluminos_virtio::{Error, Width, input::Driver, pci::Modern};
use support::*;
#[derive(Default)]
struct Sink(Vec<Vec<Event>>);
impl InputSink for Sink {
    fn batch(&mut self, e: &[Event]) {
        self.0.push(e.to_vec());
    }
}
#[test]
fn translated_queue_requires_platform_access_before_dma() {
    for translated in [false, true] {
        for offered in [false, true] {
            let (backend, state) = model();
            state.borrow_mut().translated = translated;
            state.borrow_mut().access_platform = offered;
            let result = Driver::<_, 8>::initialize(backend, 4);
            let state = state.borrow();
            if translated && !offered {
                assert_eq!(result.err(), Some(Error::Features));
                assert!(state.regions.is_empty());
            } else {
                assert!(result.is_ok());
                assert_eq!(read(&state.common, 12, Width::U32), 1 | (u64::from(translated) << 1));
            }
        }
    }
}

#[test]
fn initializes_and_services_real_ring_layout() {
    let (b, m) = model();
    let mut d = Driver::<_, 8>::initialize(b, 4).unwrap();
    let mut s = Sink::default();
    assert_eq!(m.borrow().status_log, vec![0, 1, 3, 11, 15]);
    assert_eq!(m.borrow().notifications, vec![0]);
    assert!(d.capabilities().keyboard && d.capabilities().absolute_pointer);
    {
        let mut m = m.borrow_mut();
        m.event(1, 30, 1);
        m.event(3, 0, -500);
        m.event(3, 1, 500);
        m.event(1, 272, 1);
        m.event(0, 0, 0);
    }
    assert_eq!(d.poll(2, &mut s).unwrap(), 2);
    assert!(s.0.is_empty());
    assert_eq!(d.poll(8, &mut s).unwrap(), 3);
    assert_eq!(
        s.0[0],
        vec![
            Event::Key {
                key: Key::Us('a'),
                state: KeyState::Pressed
            },
            Event::Absolute {
                axis: Axis::X,
                position: 0
            },
            Event::Absolute {
                axis: Axis::Y,
                position: 65535
            },
            Event::Button {
                button: Button::Primary,
                pressed: true
            }
        ]
    );
    {
        let mut m = m.borrow_mut();
        m.event(1, 30, 2);
        m.event(1, 30, 0);
        m.event(0, 0, 0);
    }
    d.poll(8, &mut s).unwrap();
    assert_eq!(
        s.0[1],
        vec![
            Event::Key {
                key: Key::Us('a'),
                state: KeyState::Repeat
            },
            Event::Key {
                key: Key::Us('a'),
                state: KeyState::Released
            }
        ]
    );
    d.set_led(Led::CapsLock, true).unwrap();
    assert_eq!(m.borrow().led_events, vec![(17, 1, 1)]);
    for _ in 0..12 {
        d.set_led(Led::CapsLock, false).unwrap();
    } // completion reuse
    drop(d);
    assert!(!m.borrow().backend_dropped);
    assert!(m.borrow().regions.iter().all(|(_, s)| !s.borrow().dropped));
}
#[test]
fn reset_features_and_partial_init_fail_closed() {
    for fault in 0..5 {
        let (b, m) = model();
        {
            let mut m = m.borrow_mut();
            match fault {
                0 => m.reset_stuck = true,
                1 => m.version = false,
                2 => m.reject_features = true,
                3 => m.fail_allocation = Some(1),
                _ => m.fail_notify = true,
            }
        }
        let error = Driver::<_, 8>::initialize(b, 3).err().unwrap();
        assert_eq!(
            error,
            match fault {
                0 => Error::ResetTimeout,
                1 | 2 => Error::Features,
                _ => Error::Backend,
            }
        );
        let m = m.borrow();
        assert!(!m.backend_dropped);
        assert!(m.regions.iter().all(|(_, s)| !s.borrow().dropped));
        assert_ne!(m.status & 128, 0);
    }
}
#[test]
fn capabilities_notify_bounds_and_config_are_checked() {
    for fault in 0..7 {
        let (b, m) = model();
        {
            let mut m = m.borrow_mut();
            match fault {
                0 => m.cfg[0x41] = 0x40,
                1 => write(&mut m.cfg, 0x40 + 8, Width::U32, 0x3fc),
                2 => m.cfg[0x58 + 2] = 16,
                3 => m.queues[1].notify_off = 2,
                4 => m.generation_unstable = true,
                5 => m.config.iter_mut().find(|(s, _, _)| *s == 0x12).unwrap().2[4..8]
                    .copy_from_slice(&(-100i32).to_le_bytes()),
                _ => m.queues[0].size = 0,
            }
        }
        assert!(Driver::<_, 8>::initialize(b, 4).is_err(), "fault {fault}");
        assert!(!m.borrow().backend_dropped);
    }
}
#[test]
fn malformed_completion_and_config_change_poison_service() {
    for fault in 0..4 {
        let (b, m) = model();
        let mut d = Driver::<_, 8>::initialize(b, 4).unwrap();
        let mut s = Sink::default();
        {
            let mut m = m.borrow_mut();
            match fault {
                0 => m.complete(0, 99, 8),
                1 => m.complete(0, 0, 7),
                2 => m.generation = 1,
                _ => m.status |= 64,
            }
        }
        assert!(d.poll(8, &mut s).is_err());
        assert_eq!(s.0, vec![vec![Event::Resynchronize]]);
        assert!(d.poll(8, &mut s).is_err());
        assert_eq!(s.0.len(), 1);
    }
}
#[test]
fn lost_and_overflow_batches_resynchronize_only_at_report() {
    let (b, m) = model();
    let mut d = Driver::<_, 8>::initialize(b, 4).unwrap();
    let mut s = Sink::default();
    {
        let mut m = m.borrow_mut();
        m.event(1, 30, 1);
        m.event(0, 3, 0);
        m.event(1, 30, 0);
    }
    d.poll(8, &mut s).unwrap();
    assert!(s.0.is_empty());
    m.borrow_mut().event(0, 0, 0);
    d.poll(8, &mut s).unwrap();
    assert_eq!(s.0, vec![vec![Event::Resynchronize]]);
    for _ in 0..65 {
        m.borrow_mut().event(3, 0, 0);
        d.poll(1, &mut s).unwrap();
    }
    assert_eq!(s.0.len(), 1);
    m.borrow_mut().event(0, 0, 0);
    d.poll(8, &mut s).unwrap();
    assert_eq!(s.0.len(), 2);
    assert_eq!(s.0[1], vec![Event::Resynchronize]);
}
#[test]
fn unknown_events_and_unadvertised_keys_are_ignored() {
    let (b, m) = model();
    let mut d = Driver::<_, 8>::initialize(b, 4).unwrap();
    let mut s = Sink::default();
    {
        let mut m = m.borrow_mut();
        m.event(1, 31, 1);
        m.event(1, 30, 2);
        m.event(1, 30, 99);
        m.event(8, 0, 0);
        m.event(0, 0, 0);
    }
    d.poll(8, &mut s).unwrap();
    assert!(s.0.is_empty());
}
#[test]
fn reset_proof_is_required_to_extract_owners() {
    let (b, m) = model();
    let d = Driver::<_, 8>::initialize(b, 4).unwrap();
    m.borrow_mut().reset_stuck = true;
    let (e, d) = d.shutdown(2).err().unwrap();
    assert_eq!(e, Error::ResetTimeout);
    assert!(!m.borrow().backend_dropped);
    m.borrow_mut().reset_stuck = false;
    let proof = d.shutdown(2).ok().unwrap();
    assert_eq!(m.borrow().status, 0);
    // Model reset guarantees no simulated device activity can survive.
    let (backend, event, status) = unsafe { proof.into_parts() };
    drop((event, status, backend));
    assert!(m.borrow().backend_dropped);
    assert!(m.borrow().regions.iter().all(|(_, s)| s.borrow().dropped));
}
#[test]
fn status_read_is_bounded_and_not_irq_registration() {
    let (b, m) = model();
    let mut t = Modern::discover(b).unwrap();
    m.borrow_mut().isr = 3;
    assert_eq!(t.read_isr().unwrap(), 3);
    assert_eq!(t.read_isr().unwrap(), 0);
}
#[test]
fn led_failure_reports_loss_on_next_poll() {
    let (b, m) = model();
    let mut d = Driver::<_, 8>::initialize(b, 4).unwrap();
    let mut s = Sink::default();
    {
        let mut m = m.borrow_mut();
        m.event(1, 30, 1);
        m.event(0, 0, 0);
    }
    d.poll(8, &mut s).unwrap();
    m.borrow_mut().fail_notify = true;
    assert!(d.set_led(Led::CapsLock, true).is_err());
    assert!(d.poll(1, &mut s).is_err());
    assert_eq!(s.0.last(), Some(&vec![Event::Resynchronize]));
    assert!(d.poll(1, &mut s).is_err());
    assert_eq!(s.0.len(), 2);
}

#[test]
fn independent_keyboard_and_tablet_configurations() {
    for keyboard in [true, false] {
        let (b, m) = model();
        {
            let mut m = m.borrow_mut();
            if keyboard {
                m.config
                    .retain(|(select, sub, _)| !(*select == 0x12 || *select == 0x11 && *sub == 3));
            } else {
                let keys = &mut m
                    .config
                    .iter_mut()
                    .find(|(s, sub, _)| *s == 0x11 && *sub == 1)
                    .unwrap()
                    .2;
                keys.fill(0);
                keys[272 / 8] = 1;
                m.config.retain(|(s, sub, _)| !(*s == 0x11 && *sub == 0x11));
            }
        }
        let mut d = Driver::<_, 8>::initialize(b, 4).unwrap();
        let mut sink = Sink::default();
        assert_eq!(d.capabilities().keyboard, keyboard);
        assert_eq!(d.capabilities().absolute_pointer, !keyboard);
        if keyboard {
            let mut m = m.borrow_mut();
            m.event(1, 42, 1);
            m.event(1, 30, 1);
            m.event(1, 30, 0);
            m.event(1, 42, 0);
            m.event(0, 0, 0);
        } else {
            assert_eq!(
                d.set_led(Led::CapsLock, true),
                Err(aluminos_input::Error::Unsupported)
            );
            let mut m = m.borrow_mut();
            m.event(3, 0, 0);
            m.event(3, 1, 100);
            m.event(0, 0, 0);
        }
        d.poll(8, &mut sink).unwrap();
        assert_eq!(sink.0.len(), 1);
        if keyboard {
            assert_eq!(
                sink.0[0][0],
                Event::Key {
                    key: Key::LeftShift,
                    state: KeyState::Pressed
                }
            );
            assert_eq!(
                sink.0[0][3],
                Event::Key {
                    key: Key::LeftShift,
                    state: KeyState::Released
                }
            );
        } else {
            assert_eq!(
                sink.0[0],
                vec![
                    Event::Absolute {
                        axis: Axis::X,
                        position: 32767
                    },
                    Event::Absolute {
                        axis: Axis::Y,
                        position: 65535
                    }
                ]
            );
        }
    }
}

#[test]
fn wheel_reports_require_advertisement_and_preserve_direction() {
    for advertised in [false, true] {
        let (b,m)=model();
        if advertised {m.borrow_mut().config.push((0x11,2,vec![1<<6,1|(1<<3)|(1<<4)]));}
        let mut d=Driver::<_,8>::initialize(b,4).unwrap();
        let mut sink=Sink::default();
        for (code,value) in [(8,-1),(6,2),(11,120),(12,-120),(8,0)] {
            m.borrow_mut().event(2,code,value);
            m.borrow_mut().event(0,0,0);
            d.poll(8,&mut sink).unwrap();
        }
        if advertised {assert_eq!(sink.0,vec![vec![Event::Scroll{axis:Axis::Y,steps:1}],vec![Event::Scroll{axis:Axis::X,steps:2}]]);}
        else {assert!(sink.0.is_empty());}
    }
}

impl aluminos_virtio::InterruptSetup for Backend {
    type Route=();
    fn prepare_interrupts(&mut self,_:&())->Result<u16,Error> {
        let mut m=self.0.borrow_mut();
        m.cfg[0x89]=0xa0;m.cfg[0xa0]=0x11;
        write(&mut m.cfg,0xa2,Width::U16,0xc000);
        m.vector_writes.clear();m.log.borrow_mut().push("msix-prepare");Ok(0)
    }
    fn activate_interrupts(&mut self)->Result<(),Error> {
        let mut m=self.0.borrow_mut();
        assert_eq!(m.vector_writes,[(0,0),(1,0),(u16::MAX,0)]);
        if m.fail_msix_activate {return Err(Error::Backend);}
        m.log.borrow_mut().push("msix-activate");
        write(&mut m.cfg,0xa2,Width::U16,0x8000);Ok(())
    }
}
#[test]
fn input_msix_setup_is_transactional_and_failure_retains_queues() {
    for rejected in [None,Some(0),Some(1),Some(u16::MAX)] {
        let (b,m)=model();let mut d=Driver::<_,8>::initialize(b,4).unwrap();
        m.borrow_mut().reject_vector=rejected;
        assert_eq!(d.enable_interrupts(&()).is_ok(),rejected.is_none());
        assert_eq!(m.borrow().log.borrow().contains(&"msix-activate"),rejected.is_none());
        let attempts=m.borrow().log.borrow().iter().filter(|&&s|s=="msix-prepare").count();
        assert!(d.enable_interrupts(&()).is_err());
        assert_eq!(m.borrow().log.borrow().iter().filter(|&&s|s=="msix-prepare").count(),attempts);
        drop(d);assert!(!m.borrow().backend_dropped);
    }
}
#[test]
fn input_msix_arms_and_rechecks_without_consuming_events() {
    let (b,m)=model();let mut d=Driver::<_,8>::initialize(b,4).unwrap();
    assert!(!d.prepare_wait(true).unwrap());
    d.enable_interrupts(&()).unwrap();assert!(!d.prepare_wait(true).unwrap());
    m.borrow_mut().event(1,30,1);m.borrow_mut().event(0,0,0);
    assert!(d.prepare_wait(true).unwrap());assert!(d.prepare_wait(true).unwrap());
    assert!(!d.prepare_wait(false).unwrap());
    for (layout,storage) in &m.borrow().regions {
        assert_eq!(read(&storage.borrow().bytes,layout.available,Width::U16),1);
    }
    let mut sink=Sink::default();assert_eq!(d.poll(8,&mut sink).unwrap(),2);
    assert_eq!(sink.0,vec![vec![Event::Key{key:Key::Us('a'),state:KeyState::Pressed}]]);
    assert!(!d.prepare_wait(true).unwrap());
    // MSI-X does not use the legacy ISR, but configuration generation is checked.
    m.borrow_mut().isr=2;assert!(d.poll(8,&mut sink).is_ok());assert_eq!(m.borrow().isr,2);
    m.borrow_mut().generation=1;assert!(d.prepare_wait(true).is_err());
    assert!(d.poll(8,&mut sink).is_err());assert_eq!(sink.0.last(),Some(&vec![Event::Resynchronize]));
}

#[test]
fn input_msix_activation_failure_is_sticky_and_resynchronizes_once() {
    let (b,m)=model();let mut d=Driver::<_,8>::initialize(b,4).unwrap();
    m.borrow_mut().fail_msix_activate=true;
    assert_eq!(d.enable_interrupts(&()),Err(Error::Backend));
    assert_ne!(m.borrow().status&128,0);
    let mut sink=Sink::default();assert!(d.poll(8,&mut sink).is_err());
    assert!(d.poll(8,&mut sink).is_err());
    assert_eq!(sink.0,vec![vec![Event::Resynchronize]]);
    drop(d);assert!(!m.borrow().backend_dropped);
    assert!(m.borrow().regions.iter().all(|(_,storage)|!storage.borrow().dropped));
}

#[test]
fn relative_only_mouse_is_admitted_and_reports_signed_unbounded_motion() {
    let (b,m)=model();
    {let mut m=m.borrow_mut();m.config.retain(|(s,_,_)|*s!=0x12 && *s!=0x11);
     m.config.push((0x11,2,vec![3]));}
    let mut d=Driver::<_,8>::initialize(b,4).unwrap();
    assert!(d.capabilities().relative_pointer);
    assert!(!d.capabilities().keyboard && !d.capabilities().absolute_pointer);
    let mut sink=Sink::default();
    for delta in [4000,4000,-9000,i32::MIN,i32::MAX] {
        m.borrow_mut().event(2,0,delta);m.borrow_mut().event(2,1,-7);m.borrow_mut().event(0,0,0);
        d.poll(8,&mut sink).unwrap();
        assert_eq!(sink.0.last().unwrap(),&vec![Event::Relative{axis:Axis::X,delta},Event::Relative{axis:Axis::Y,delta:-7}]);
    }
}
