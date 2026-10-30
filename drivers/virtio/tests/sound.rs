mod support;
use aluminos_virtio::{Width, sound::Driver};
use support::*;
fn sound_model() -> (Backend, std::rc::Rc<std::cell::RefCell<Model>>) {
    let (b, m) = model();
    {
        let mut model = m.borrow_mut();
        write(&mut model.cfg, 2, Width::U16, 0x1059);
        write(&mut model.cfg, 0x88 + 12, Width::U32, 12);
        write(&mut model.cfg, 0x58 + 12, Width::U32, 8);
        model.queues.push(Queue {
            size: 8,
            notify_off: 2,
            ..Queue::default()
        });
        model.queues.push(Queue {
            size: 8,
            notify_off: 3,
            ..Queue::default()
        });
    }
    (b, m)
}
#[test]
fn pcm_playback_checks_state_and_completes_original_samples() {
    let (b, m) = sound_model();
    let mut driver = Driver::initialize(b, 8).unwrap();
    driver.prepare(8).unwrap();
    driver.start(8).unwrap();
    let mut samples = [0; 960];
    samples[..4].copy_from_slice(&[0x1234, -0x1234, 0, 32767]);
    driver.write(&samples, 8).unwrap();
    driver.stop(8).unwrap();
    driver.release(8).unwrap();
    assert_eq!(
        m.borrow().sound_samples[..8],
        [0x34, 0x12, 0xcc, 0xed, 0, 0, 0xff, 0x7f]
    );
    assert!(driver.write(&[0, 0], 8).is_err());
}
#[test]
fn pcm_failure_quarantines_all_queue_memory() {
    let (b, m) = sound_model();
    let mut driver = Driver::initialize(b, 8).unwrap();
    driver.prepare(8).unwrap();
    driver.start(8).unwrap();
    m.borrow_mut().sound_fail = true;
    assert!(driver.write(&[1; 960], 8).is_err());
    assert!(driver.write(&[1; 960], 8).is_err());
    drop(driver);
    assert!(!m.borrow().backend_dropped);
    assert!(m.borrow().regions.iter().all(|(_, s)| !s.borrow().dropped));
}
#[test]
fn native_playback_contract_rejects_wrong_period_without_poisoning() {
    use aluminos_audio::{Error, Playback};
    let (b, m) = sound_model();
    let mut driver = Driver::initialize(b, 8).unwrap();
    assert_eq!(
        driver.format(),
        aluminos_audio::Format {
            sample_rate: 48000,
            channels: 2,
            period_frames: 480
        }
    );
    driver.begin().unwrap();
    assert_eq!(driver.write_period(&[0; 959]), Err(Error::InvalidPeriod));
    assert!(m.borrow().sound_samples.is_empty());
    driver.write_period(&[123; 960]).unwrap();
    driver.end().unwrap();
    driver.begin().unwrap();
    driver.write_period(&[-123; 960]).unwrap();
    driver.end().unwrap();
    assert_eq!(m.borrow().sound_samples.len(), 3840);
}

#[test]
fn short_info_and_error_status_are_not_completions() {
    for short in [false, true] {
        let (b, m) = sound_model();
        if short {
            m.borrow_mut().sound_short_info = true;
        } else {
            m.borrow_mut().sound_status = 0x8003;
        }
        assert!(Driver::initialize(b, 8).is_err());
        assert!(!m.borrow().backend_dropped);
        assert!(m.borrow().regions.iter().all(|(_, s)| !s.borrow().dropped));
    }
}

#[test]
fn queued_pcm_returns_immediately_and_preserves_period_until_completion() {
    use aluminos_audio::{QueuedPlayback,Error};
    let (b,m)=sound_model();let mut driver=Driver::initialize(b,8).unwrap();
    driver.prepare(8).unwrap();driver.start(8).unwrap();
    m.borrow_mut().sound_fail=true;
    driver.try_write_period(&[7;960]).unwrap();
    assert_eq!(driver.poll_period().unwrap(),None);
    assert_eq!(driver.try_write_period(&[8;960]),Err(Error::Busy));
    // A pending period is still DMA-owned. It cannot be reused or released.
    assert!(driver.release(8).is_err());
    assert!(!m.borrow().backend_dropped);
    assert!(m.borrow().regions.iter().all(|(_,s)|!s.borrow().dropped));
}

#[test]
fn queued_pcm_acquires_status_before_reusing_dma_storage() {
    use aluminos_audio::QueuedPlayback;
    let (b,m)=sound_model();let mut driver=Driver::initialize(b,8).unwrap();
    driver.prepare(8).unwrap();driver.start(8).unwrap();
    driver.try_write_period(&[37;960]).unwrap();
    assert_eq!(driver.poll_period().unwrap().unwrap().frames,480);
    assert_eq!(driver.poll_period().unwrap(),None);
    driver.try_write_period(&[-37;960]).unwrap();
    assert_eq!(driver.poll_period().unwrap().unwrap().latency_frames,0);
    driver.stop(8).unwrap();driver.release(8).unwrap();
    assert_eq!(m.borrow().sound_samples.len(),3840);
}

#[test]
fn ending_with_unpolled_pcm_is_retryable_after_completion() {
    use aluminos_audio::{Playback, QueuedPlayback, Error};
    let (backend, _) = sound_model();
    let mut driver = Driver::initialize(backend, 8).unwrap();
    driver.begin().unwrap();
    driver.try_write_period(&[17; 960]).unwrap();
    // Even if the device has finished, its used status must be acquired before
    // STOP/RELEASE can transition the compatibility lifecycle.
    assert_eq!(driver.end(), Err(Error::Busy));
    assert_eq!(driver.poll_period().unwrap().unwrap().frames, 480);
    driver.end().unwrap();
    driver.begin().unwrap();
    driver.write_period(&[-17; 960]).unwrap();
    driver.end().unwrap();
}

#[test]
fn stopped_pending_pcm_must_be_acquired_before_release_and_reopen() {
    use aluminos_audio::{Playback,QueuedPlayback};
    let (backend,_)=sound_model();let mut driver=Driver::initialize(backend,8).unwrap();
    for _ in 0..6 {
        driver.begin().unwrap();
        driver.try_write_period(&[17;960]).unwrap();
        driver.stop(8).unwrap();
        assert!(driver.release(8).is_err());
        assert_eq!(driver.poll_period().unwrap().unwrap().frames,480);
        driver.release(8).unwrap();
    }
    driver.begin().unwrap();driver.write_period(&[-17;960]).unwrap();driver.end().unwrap();
}

#[test]
fn discard_releases_device_held_tx_before_reusing_dma() {
    use aluminos_audio::{Playback,QueuedPlayback};
    for flushes in [true,false] {
        let (backend,model)=sound_model();let mut driver=Driver::initialize(backend,8).unwrap();
        driver.begin().unwrap();
        model.borrow_mut().sound_hold_tx=true;
        driver.try_write_period(&[17;960]).unwrap();
        assert_eq!(driver.poll_period().unwrap(),None);
        model.borrow_mut().sound_release_flushes=flushes;
        if flushes {
            assert_eq!(driver.discard(8).unwrap().unwrap().frames,480);
            assert_eq!(driver.poll_period().unwrap(),None);
            model.borrow_mut().sound_hold_tx=false;
            driver.begin().unwrap();driver.write_period(&[-17;960]).unwrap();driver.end().unwrap();
        } else {
            assert!(driver.discard(8).is_err());
            assert!(driver.begin().is_err());
            drop(driver);
            assert!(!model.borrow().backend_dropped);
            assert!(model.borrow().regions.iter().all(|(_,r)|!r.borrow().dropped));
        }
    }
}
