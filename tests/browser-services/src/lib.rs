#[cfg(test)]
mod tests {
    use aluminos_browser_services::*;
    use core::mem::{offset_of, size_of};
    #[test]
    fn exact_abi() {
        assert_eq!(size_of::<Bytes>(), 16);
        assert_eq!(size_of::<Header>(), 32);
        assert_eq!(size_of::<Request>(), 80);
        assert_eq!(offset_of!(Request, cache_mode), 72);
        assert_eq!(size_of::<Frame>(), 56);
        assert_eq!(offset_of!(Frame, release), 48);
    }
    #[test]
    fn finite_identity() {
        assert_eq!(
            origin_path(b"https://aluminos.test/a?q=1#secret").unwrap(),
            b"/a?q=1"
        );
        assert_eq!(origin_path(b"https://aluminos.test?x#f").unwrap(), b"/?x");
        for url in [
            b"http://aluminos.test/".as_slice(),
            b"https://aluminos.test.evil/",
            b"https://u@aluminos.test/",
            b"https://aluminos.test:8443/",
            b"https://10.0.2.2/",
            b"https://aluminos.test/\r\n",
        ] {
            assert!(origin_path(url).is_err());
        }
    }
    #[test]
    fn pixels_are_owned_and_premultiplied() {
        let mut pixels = [3, 2, 1, 4, 0, 0, 0, 0, 99, 99, 99, 99];
        let mut f = Frame {
            view_id: 1,
            pixels: pixels.as_ptr(),
            width: 2,
            height: 1,
            stride: 12,
            format: 1,
            alpha_type: 1,
            owner: core::ptr::null_mut(),
            release: None,
        };
        let image = unsafe { copy_image(&f) }.unwrap();
        pixels[0] = 255;
        assert_eq!(image.bytes(), &[1, 2, 3, 4, 0, 0, 0, 0]);
        assert!(unsafe { copy_image(&f) }.is_err());
        f.stride = 7;
        assert!(unsafe { copy_image(&f) }.is_err());
        f.width = u32::MAX;
        assert!(unsafe { copy_image(&f) }.is_err());
    }
    #[test]
    fn bounded_request_and_monotonic_mapping() {
        let r = Request {
            id: 1,
            method: Bytes::from_slice(b"GET"),
            url: Bytes::from_slice(b"https://aluminos.test/#f"),
            body: Bytes::from_slice(b""),
            headers: core::ptr::null(),
            header_count: 0,
            cache_mode: 0,
        };
        let copy = unsafe { copy_request(&r) }.unwrap();
        assert_eq!(copy.path, b"/");
        let mut r = r;
        r.cache_mode = 5;
        assert!(unsafe { copy_request(&r) }.is_err());
        r.cache_mode = 0;
        r.body = Bytes {
            data: core::ptr::null(),
            size: usize::MAX,
        };
        assert!(unsafe { copy_request(&r) }.is_err());
    }
}

#[cfg(test)]
mod ownership {
    use aluminos_browser_runtime::queue::Queue;
    use aluminos_browser_services::*;
    use std::sync::Mutex;
    static EVENTS: Mutex<Vec<(u64, u32, Vec<u8>)>> = Mutex::new(Vec::new());
    unsafe extern "C" fn headers(id: u64, status: u32, headers: *const Header, n: usize) {
        assert_eq!(n, 1);
        let h = unsafe { &*headers };
        let value = unsafe { core::slice::from_raw_parts(h.value.data, h.value.size) };
        EVENTS.lock().unwrap().push((id, status, value.to_vec()));
    }
    unsafe extern "C" fn chunk(id: u64, b: Bytes) {
        EVENTS.lock().unwrap().push((
            id,
            0,
            unsafe { core::slice::from_raw_parts(b.data, b.size) }.to_vec(),
        ));
    }
    unsafe extern "C" fn finish(id: u64, error: u32) {
        EVENTS.lock().unwrap().push((id, error, vec![]));
    }
    #[test]
    fn owned_completions_wait_for_queue_and_keep_order() {
        EVENTS.lock().unwrap().clear();
        let mut q: Queue<Completion, 8> = Queue::default();
        let fields = vec![aluminos_http::Header::new(b"X-test", b"owned")];
        let items = [
            Completion::headers(1, 200, fields),
            Completion::Body {
                cpp: 1,
                bytes: b"data".to_vec(),
            },
            Completion::Finish { cpp: 1, error: 0 },
        ];
        for item in items {
            assert!(q.enqueue(item, 0).is_ok());
        }
        assert!(EVENTS.lock().unwrap().is_empty());
        let c = Callbacks {
            headers,
            chunk,
            finish,
        };
        while let Some(e) = q.take(0) {
            assert!(e.run);
            unsafe { e.task.deliver(c) };
        }
        assert_eq!(
            *EVENTS.lock().unwrap(),
            vec![
                (1, 200, b"owned".to_vec()),
                (1, 0, b"data".to_vec()),
                (1, 0, vec![])
            ]
        );
        let terminal = Completion::Finish { cpp: 2, error: 6 };
        assert!(q.enqueue(terminal, 0).is_ok());
        q.quit();
        let e = q.take(0).unwrap();
        assert!(!e.run);
        drop(e);
        assert_eq!(EVENTS.lock().unwrap().len(), 3); // quit destroys without delivery
    }
    #[test]
    fn cpp_identity_is_not_native_identity() {
        let mut ids = IdMap::default();
        assert!(ids.admit(0).is_err());
        ids.admit(1).unwrap();
        ids.insert(1, 41u64).unwrap();
        ids.admit(5).unwrap();
        ids.insert(5, 42).unwrap(); // skipped deferred/cancelled IDs
        assert_eq!(ids.cpp(41, false), Some(1));
        assert_eq!(ids.cpp(41, true), Some(1));
        assert_eq!(ids.cpp(41, true), None);
        assert_eq!(ids.native(1), None);
        assert!(ids.admit(1).is_err());
        assert!(ids.admit(5).is_err());
        assert_eq!(ids.native(5), Some(42));
        ids.admit(6).unwrap(); // rejected start consumes ID
        assert!(ids.admit(6).is_err());
    }
}

#[cfg(test)]
mod frames_and_wait {
    use aluminos_browser_services::*;
    use std::cell::Cell;
    struct Owner {
        released: Cell<usize>,
        borrowed: Cell<bool>,
    }
    unsafe extern "C" fn release(p: *mut core::ffi::c_void) {
        let owner = unsafe { &*p.cast::<Owner>() };
        assert!(!owner.borrowed.get());
        owner.released.set(owner.released.get() + 1);
    }
    #[test]
    fn release_once_outside_processor_on_success_and_rejection() {
        let owner = Owner {
            released: Cell::new(0),
            borrowed: Cell::new(false),
        };
        for success in [true, false] {
            let f = Frame {
                view_id: 1,
                pixels: core::ptr::null(),
                width: 0,
                height: 0,
                stride: 0,
                format: 1,
                alpha_type: 1,
                owner: core::ptr::from_ref(&owner).cast_mut().cast(),
                release: Some(release),
            };
            let r = unsafe {
                consume_frame(f, |_| {
                    owner.borrowed.set(true);
                    let r = if success { Ok(()) } else { Err(()) };
                    owner.borrowed.set(false);
                    r
                })
            };
            assert_eq!(r.is_ok(), success);
        }
        assert_eq!(owner.released.get(), 2);
    }
    #[test]
    fn idle_wait_has_finite_poll_deadline() {
        assert_eq!(poll_deadline_ns(100, None), Some(110_000_000));
        assert_eq!(poll_deadline_ns(100, Some(105)), Some(105_000_000));
        assert_eq!(poll_deadline_ns(100, Some(200)), Some(110_000_000));
        assert_eq!(poll_deadline_ns(u64::MAX, None), None);
    }
}
