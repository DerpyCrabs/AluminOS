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
            b"https://derpbird-pane.test.evil/", b"https://derpbird-pane.test:8443/",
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
        assert_eq!(image.bytes(), &[3, 2, 1, 4, 0, 0, 0, 0]);
        assert!(unsafe { copy_image(&f) }.is_err());
        f.stride = 7;
        assert!(unsafe { copy_image(&f) }.is_err());
        f.width = u32::MAX;
        assert!(unsafe { copy_image(&f) }.is_err());
    }
    #[test]
    fn large_desktop_resize_snapshot_preserves_owned_pixels_and_bounds() {
        let mut pixels=vec![255;64*1024*1024+32768];
        pixels[..4].copy_from_slice(&[3,2,1,255]);
        let mut f=Frame {view_id:2,pixels:pixels.as_ptr(),width:4042,height:2309,
            stride:4042*4,format:1,alpha_type:1,owner:core::ptr::null_mut(),release:None};
        // SAFETY: every descriptor below fits this live owned buffer; invalid
        // geometry must be rejected before access and no foreign callback runs.
        unsafe {
            let image=copy_image(&f).unwrap();
            assert_eq!((image.width(),image.height()),(4042,2309));
            assert_eq!(&image.bytes()[..4],&[3,2,1,255]);
            pixels[0]=99;
            assert_eq!(&image.bytes()[..4],&[3,2,1,255]);
            drop(image);
            f.width=8192;f.height=2049;f.stride=32768;
            let image=copy_image(&f).expect("a real buffer above64MiB is valid, not a fixture limit");
            assert_eq!((image.width(),image.height()),(8192,2049));
            drop(image);
            f.width=8193;f.height=1;f.stride=8193*4;
            assert!(copy_image(&f).is_ok(),"valid wide images are not limited to8192 pixels");
            f.stride=usize::MAX;
            f.height=2;
            assert!(copy_image(&f).is_err(),"stride multiplication overflow must reject");
        }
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
    #[test]
    fn request_storage_admits_real_paths_headers_and_body_above_old_policy_caps() {
        let method=vec![b'X';40];let mut url=b"https://example.org/".to_vec();url.extend(vec![b'a';9000]);
        let mut body=vec![0xaa;8*1024*1024+1];
        let fields=(0..140).map(|i|(format!("X-Field-{i}").into_bytes(),vec![b'v';200])).collect::<Vec<_>>();
        let mut headers=fields.iter().map(|(name,value)|Header{name:Bytes::from_slice(name),value:Bytes::from_slice(value)}).collect::<Vec<_>>();
        let large=vec![b'z';17000];headers.push(Header{name:Bytes::from_slice(b"X-Large"),value:Bytes::from_slice(&large)});
        let input=Request{id:1,method:Bytes::from_slice(&method),url:Bytes::from_slice(&url),body:Bytes::from_slice(&body),headers:headers.as_ptr(),header_count:headers.len(),cache_mode:0};
        // SAFETY: every descriptor borrows the live allocations above. The
        // adapter must return owned storage before those allocations mutate.
        let (_,copied)=unsafe{copy_request_with_origin(&input)}.unwrap();
        url.fill(b'x');body[0]=0;
        assert_eq!(copied.method,method);assert_eq!(copied.path.len(),9001);
        assert_eq!(copied.body.len(),8*1024*1024+1);assert_eq!(copied.body[0],0xaa);
        assert_eq!(copied.headers.len(),141);assert_eq!(copied.headers.last().unwrap().value,large);
    }
    #[test]
    fn legal_dns_authority_with_port_is_not_capped_at_255_bytes() {
        let host=format!("{}.{}.{}.{}","a".repeat(63),"b".repeat(63),"c".repeat(63),"d".repeat(61));
        let (origin,path)=origin_request_path(format!("https://{host}:65535/ok").as_bytes()).unwrap();
        assert_eq!(origin.server_name.len(),253);assert_eq!(origin.authority.len(),259);assert_eq!(path,b"/ok");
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
    fn http_origins_support_dns_and_ipv4_literals_for_lan_services() {
        let (origin, path) = origin_request_path(
            b"http://192.168.8.150:8000/desktop?mode=viewer&viewing=book.epub#p1",
        )
        .unwrap();
        assert!(!origin.secure);
        assert_eq!(origin.server_name, "192.168.8.150");
        assert_eq!(origin.authority, b"192.168.8.150:8000");
        assert_eq!(origin.port, 8000);
        assert_eq!(path, b"/desktop?mode=viewer&viewing=book.epub");
        let (origin, path) = origin_request_path(b"http://Media.LAN/api/files").unwrap();
        assert!(!origin.secure);
        assert_eq!(origin.server_name, "media.lan");
        assert_eq!(origin.authority, b"media.lan");
        assert_eq!(origin.port, 80);
        assert_eq!(path, b"/api/files");
    }
    #[test]
    fn malformed_origins_do_not_select_endpoints() {
        for url in [
            "ftp://example.org",
            "http://",
            "http://192.168.8.150:0",
            "http://0x7f000001",
            "http://2130706433",
            "http://[::1]",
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
mod browser_http {
    pub(crate) fn active_dns_server() -> [u8; 4] {
        [10, 0, 2, 3]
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
    fn boot_fixture_accepts_a_lan_peer_and_rejects_an_empty_transport() {
        let mut fixture = Route { server_name: "aluminos.test".into(), authority: b"aluminos.test".to_vec(),
            endpoint: Endpoint { address: [192,0,2,10], port: 18443 } };
        assert!(super::browser_route::valid_fixture(&fixture));
        fixture.endpoint.port = 0;
        assert!(!super::browser_route::valid_fixture(&fixture));
        fixture.endpoint.port = 443;
        fixture.endpoint.address = [0;4];
        assert!(!super::browser_route::valid_fixture(&fixture));
    }
    #[test]
    fn every_public_origin_keeps_its_name_authority_and_port() {
        let fixture = Route { server_name: "aluminos.test".into(), authority: b"aluminos.test".to_vec(),
            endpoint: Endpoint { address: [10,0,2,2], port: 8443 } };
        for url in ["https://google.com/", "https://example.org/", "https://www.wikipedia.org/",
            "https://unrelated.example:8443/", "https://google.com.evil/",
            "https://derpbird-pane.test.evil/", "https://derpbird-pane.test:8443/",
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
        let (pane, _) = origin_request_path(b"https://derpbird-pane.test/system-runner-pane-left").unwrap();
        let (route, private_root) = destination(pane, &fixture);
        assert!(private_root);
        assert!(matches!(route, Destination::Resolved(route) if route.endpoint.address == fixture.endpoint.address && route.endpoint.port == fixture.endpoint.port
            && route.server_name == "derpbird-pane.test" && route.authority == b"derpbird-pane.test"));
        let (origin, _) = origin_request_path(b"https://aluminos.test/browser").unwrap();
        let (route, private_root) = destination(origin, &fixture);
        assert!(private_root);
        assert!(matches!(route, Destination::Resolved(route) if route.endpoint.address == fixture.endpoint.address && route.endpoint.port == fixture.endpoint.port
            && route.server_name == fixture.server_name && route.authority == fixture.authority));
        let (plain, _) = origin_request_path(b"http://192.168.8.150:8000/desktop?mode=viewer").unwrap();
        let (route, private_root) = destination(plain, &fixture);
        assert!(!private_root);
        assert!(matches!(route, Destination::ResolvePlain { server_name, authority, port, .. }
            if server_name == "192.168.8.150" && authority == b"192.168.8.150:8000" && port == 8000));
        let (plain_fixture, _) = origin_request_path(b"http://aluminos.test/browser").unwrap();
        let (route, private_root) = destination(plain_fixture, &fixture);
        assert!(!private_root);
        assert!(matches!(route, Destination::ResolvePlain { server_name, port, .. }
            if server_name == "aluminos.test" && port == 80));
    }
}

#[cfg(test)]
mod fetch_framing {
    use aluminos_browser_services::{Bytes,Header,Request,copy_request_with_origin};
    fn copy(fields:&[(&[u8],&[u8])],body:&[u8])->Result<aluminos_http::client::Request,aluminos_browser_services::Error> {
        let headers:Vec<_>=fields.iter().map(|(name,value)|Header{name:Bytes::from_slice(name),value:Bytes::from_slice(value)}).collect();
        let request=Request{id:1,method:Bytes::from_slice(b"POST"),url:Bytes::from_slice(b"https://aluminos.test/api/desktop/resolve"),body:Bytes::from_slice(body),headers:headers.as_ptr(),header_count:headers.len(),cache_mode:0};
        // SAFETY: immutable descriptors and every borrowed byte outlive this call.
        unsafe{copy_request_with_origin(&request)}.map(|(_,request)|request)
    }
    #[test]
    fn actual_fetch_length_is_checked_then_native_http_owns_one_wire_length() {
        let mut body="{\"path\":\"café✓.txt\",\"absolute\":false}".as_bytes().to_vec();
        let expected=body.clone();let length=body.len().to_string();
        let request=copy(&[(b"Content-Type",b"application/json"),(b"cOnTeNt-LeNgTh",length.as_bytes())],&body).unwrap();
        body.fill(0);assert_eq!(request.body,expected);
        assert_eq!(request.headers.len(),1);assert_eq!(request.headers[0].name,b"Content-Type");
        let wire=aluminos_http::request(&request.method,&request.path,b"aluminos.test",&request.headers,&request.body).unwrap();
        let head=String::from_utf8_lossy(&wire[..wire.windows(4).position(|w|w==b"\r\n\r\n").unwrap()]);
        assert_eq!(head.matches("Content-Length:").count(),1);assert!(head.contains(&format!("Content-Length: {length}")));
        assert_eq!(copy(&[(b"Content-Length",b"0")],b"").unwrap().body,b"");
        assert_eq!(copy(&[(b"Content-Length",b"0003")],b"abc").unwrap().body,b"abc");
        assert_eq!(copy(&[],b"abc").unwrap().body,b"abc");
    }
    #[test]
    fn duplicate_invalid_or_conflicting_browser_framing_never_reaches_transport() {
        for value in [b"".as_slice(),b"0",b"2",b"4",b"+3",b"-3",b" 3",b"3 ",b"3,3",b"3\r\n",b"184467440737095516160"] {
            assert!(copy(&[(b"Content-Length",value)],b"abc").is_err(),"{value:?}");
        }
        for length in [b"3".as_slice(),b"4"] {
            assert!(copy(&[(b"Content-Length",b"3"),(b"CONTENT-LENGTH",length)],b"abc").is_err());
        }
        for name in [b"Host".as_slice(),b"Connection",b"Transfer-Encoding",b"TE",b"Trailer",b"Upgrade",b"Accept-Encoding"] {
            assert!(copy(&[(b"Content-Length",b"3"),(name,b"identity")],b"abc").is_err(),"{name:?}");
        }
        // Native callers still cannot supply their own framing to the HTTP layer.
        assert!(aluminos_http::request(b"POST",b"/",b"aluminos.test",&[aluminos_http::Header::new(b"Content-Length",b"3")],b"abc").is_err());
    }
}

#[cfg(test)]
mod origin_conformance {
    use aluminos_http::origin::HttpsOrigin;
    use aluminos_browser_services::origin_request_path;
    #[test]
    fn native_and_browser_consumers_share_dns_authority_contract() {
        let mut accepted=vec!["Media.Example".to_string(),"localhost".into(),"media.example:0443".into(),"media.example:8443".into(),"a-b.example:65535".into(),"xn--fiqs8s.example".into()];
        accepted.push(format!("{}.example","a".repeat(63)));
        let rejected=["", "127.0.0.1", "2130706433", "0177.1", "0x7f.1", "[::1]", "user@host", "user:pass@host", "host:", "host:0", "host:65536", "host:-1", "host:1:2", "host.", ".host", "a..host", "-host", "host-", "host_name", "host\\evil", "host\n", " host", "host ", "例子.test", "ho\u{7f}st"];
        for authority in &accepted {
            let native=HttpsOrigin::parse_authority(authority).unwrap();
            for suffix in ["", "/", "/file?x=1#fragment", "?x=1", "#fragment"] {
                let url=format!("https://{authority}{suffix}");
                let (browser,_)=origin_request_path(url.as_bytes()).unwrap();
                assert_eq!(browser.server_name,native.host());assert_eq!(browser.port,native.port());
                let canonical=native.canonical().unwrap();let(normalized,_)=origin_request_path(canonical.as_bytes()).unwrap();
                assert_eq!(normalized.server_name,browser.server_name);assert_eq!(normalized.port,browser.port);
            }
        }
        for authority in rejected.iter().map(|s|s.to_string()).chain([format!("{}.example","a".repeat(64)),"a".repeat(254)]) {
            assert!(HttpsOrigin::parse_authority(&authority).is_err(),"{authority:?}");
            assert!(origin_request_path(format!("https://{authority}").as_bytes()).is_err(),"{authority:?}");
        }
        // Native selection accepts an origin, whereas browser requests also
        // carry path/query/fragment. Selection never silently discards those.
        for value in ["https://host/path","https://host?x","https://host#x","https://host//","http://host","ftp://host"] {assert!(HttpsOrigin::parse(value).is_err(),"{value:?}");}
        assert_eq!(HttpsOrigin::parse("HTTPS://Media.Example:0443/").unwrap().canonical().unwrap(),"https://media.example");
        assert!(origin_request_path(b"HTTPS://Media.Example/").is_err(),"browser input remains an already serialized HTTPS URL");
    }
}
