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

#[cfg(test)]
mod origins {
    use aluminos_browser_services::*;
    #[test]
    fn dns_origin_and_target_are_canonical_and_owned() {
        let (origin, path) =
            origin_request_path(b"https://WWW.Google.COM:08443/search?q=hi#fragment").unwrap();
        assert_eq!(origin.server_name, "www.google.com");
        assert_eq!(origin.authority, b"www.google.com:8443");
        assert_eq!(origin.port, 8443);
        assert_eq!(path, b"/search?q=hi");
        let (origin, path) = origin_request_path(b"https://example.org?x=1").unwrap();
        assert_eq!(origin.port, 443);
        assert_eq!(origin.authority, b"example.org");
        assert_eq!(path, b"/?x=1");
        assert_eq!(
            origin_request_path(b"https://example.org#x").unwrap().1,
            b"/"
        );
        for port in [1, 65535] {
            assert_eq!(
                origin_request_path(format!("https://example.org:{port}").as_bytes())
                    .unwrap()
                    .0
                    .port,
                port
            );
        }
    }
    #[test]
    fn malformed_origins_do_not_select_endpoints() {
        for url in [
            "http://example.org",
            "https://",
            "https://u@example.org",
            "https://example.org:",
            "https://example.org:0",
            "https://example.org:65536",
            "https://example.org:-1",
            "https://example.org:44:3",
            "https://127.0.0.1",
            "https://[::1]",
            "https://2130706433",
            "https://0x7f000001",
            "https://0x7f.0.0.1",
            "https://-bad.example",
            "https://bad-.example",
            "https://bad..example",
            "https://example.org.",
            "https://bad_name.example",
            "https://example.org/a b",
            "https://example.org/#bad\\name",
            "https://example.org/#bad\n",
            "https://é.example",
        ] {
            assert!(origin_request_path(url.as_bytes()).is_err(), "{url:?}");
        }
        assert!(origin_request_path(format!("https://{}.org", "a".repeat(64)).as_bytes()).is_err());
        assert!(origin_request_path(&vec![b'a'; 8193]).is_err());
    }
    #[test]
    fn request_uses_origin_and_reuses_http_framing_policy() {
        let mut url = b"https://Example.org:8443/a?q#f".to_vec();
        let mut r = Request {
            id: 3,
            method: Bytes::from_slice(b"GET"),
            url: Bytes::from_slice(&url),
            body: Bytes::from_slice(b""),
            headers: core::ptr::null(),
            header_count: 0,
            cache_mode: 0,
        };
        let (origin, request) = unsafe { copy_request_with_origin(&r) }.unwrap();
        url.fill(b'x');
        assert_eq!(request.path, b"/a?q");
        assert_eq!(origin.authority, b"example.org:8443");
        let wire = aluminos_http::request(
            &request.method,
            &request.path,
            &origin.authority,
            &request.headers,
            &request.body,
        )
        .unwrap();
        assert!(
            String::from_utf8(wire)
                .unwrap()
                .contains("Host: example.org:8443\r\n")
        );
        r.url = Bytes::from_slice(b"https://example.org/");
        assert!(unsafe { copy_request(&r) }.is_err());
        for name in [b"Host".as_slice(), b"Content-Length", b"Transfer-Encoding"] {
            let field = Header {
                name: Bytes::from_slice(name),
                value: Bytes::from_slice(b"evil"),
            };
            r.headers = &field;
            r.header_count = 1;
            assert!(unsafe { copy_request_with_origin(&r) }.is_err());
        }
    }
}
#[path="../../../kernel/src/browser_route.rs"]
mod browser_route;

#[cfg(test)]
mod routing {
    use super::browser_route::destination;
    use aluminos_browser_services::origin_request_path;
    use aluminos_http::{client::Route, worker::Destination};
    use aluminos_network::Endpoint;

    #[test]
    fn every_public_origin_keeps_its_name_authority_and_port() {
        let fixture = Route { server_name: "aluminos.test".into(), authority: b"aluminos.test".to_vec(),
            endpoint: Endpoint { address: [10,0,2,2], port: 8443 } };
        for url in ["https://google.com/", "https://example.org/", "https://www.wikipedia.org/",
            "https://unrelated.example:8443/", "https://google.com.evil/",
            "https://aluminos.test.evil/", "https://aluminos.test:443/", "https://aluminos.test:8443/"] {
            let (origin, _) = origin_request_path(url.as_bytes()).unwrap();
            let expected = origin.clone();
            let (route, private_root) = destination(origin, &fixture);
            assert!(!private_root, "{url}");
            match route {
                Destination::Resolve { server_name, authority, port, dns_server } => {
                    assert_eq!(server_name, expected.server_name);
                    assert_eq!(authority, expected.authority);
                    assert_eq!(port, expected.port);
                    assert_eq!(dns_server, [10,0,2,3]);
                }
                _ => panic!("public origin selected fixture: {url}"),
            }
        }
        let (origin, _) = origin_request_path(b"https://aluminos.test/browser").unwrap();
        let (route, private_root) = destination(origin, &fixture);
        assert!(private_root);
        assert!(matches!(route, Destination::Resolved(route) if route.endpoint.address == fixture.endpoint.address && route.endpoint.port == fixture.endpoint.port
            && route.server_name == fixture.server_name && route.authority == fixture.authority));
    }
}
