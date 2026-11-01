use aluminos_desktop::presentation::{Slot, Submission};
use std::sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}};

struct Frame(Arc<AtomicUsize>);
impl Drop for Frame {
    fn drop(&mut self) { self.0.fetch_add(1, Ordering::SeqCst); }
}

#[test]
fn replacement_retirement_and_late_raster_never_release_under_publication_lock() {
    let dropped = Arc::new(AtomicUsize::new(0));
    let slot = Mutex::new(Slot::default());
    let frame = |sequence| Submission { sequence, frame: Frame(dropped.clone()) };
    assert!(slot.lock().unwrap().submit(frame(2)).ok().unwrap().is_none());
    let replaced = slot.lock().unwrap().submit(frame(4)).ok().unwrap().unwrap();
    assert_eq!(dropped.load(Ordering::SeqCst), 0);
    let old = slot.lock().unwrap().submit(frame(3)).err().unwrap();
    let duplicate = slot.lock().unwrap().submit(frame(4)).err().unwrap();
    assert_eq!(dropped.load(Ordering::SeqCst), 0);
    drop((replaced, old, duplicate));
    assert_eq!(dropped.load(Ordering::SeqCst), 3);
    let shown = slot.lock().unwrap().take().unwrap();
    assert_eq!(shown.sequence, 4);
    assert!(slot.lock().unwrap().take().is_none());
    assert!(slot.lock().unwrap().close().is_none());
    let late = slot.lock().unwrap().submit(frame(5)).err().unwrap();
    assert_eq!(dropped.load(Ordering::SeqCst), 3);
    drop((shown, late));
    assert_eq!(dropped.load(Ordering::SeqCst), 5);
}

#[test]
fn stalled_producer_does_not_block_peer_and_pending_storage_is_bounded() {
    let stalled = Slot::<usize>::default();
    let peer = Arc::new(Mutex::new(Slot::default()));
    let dropped = Arc::new(AtomicUsize::new(0));
    let ready = peer.clone();
    let count = dropped.clone();
    std::thread::spawn(move || {
        for sequence in 1..=10_000 {
            let previous = ready.lock().unwrap().submit(Submission {
                sequence, frame: Frame(count.clone()),
            }).ok().unwrap();
            drop(previous);
        }
    }).join().unwrap();
    assert_eq!(dropped.load(Ordering::SeqCst), 9_999);
    let shown = peer.lock().unwrap().take().unwrap();
    assert_eq!(shown.sequence, 10_000);
    drop(shown);
    assert_eq!(dropped.load(Ordering::SeqCst), 10_000);
    drop(stalled);
}
