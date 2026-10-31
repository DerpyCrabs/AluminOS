use aluminos_derp::{
    local::{Body, Reply},
    native_backend::Library,
};
use aluminos_derp_desktop::web;
use aluminos_filesystem::{Filesystem, RamFilesystem};
use aluminos_http::{Header, client::Request};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
};
thread_local! {static FAIL_AT:Cell<usize>=const{Cell::new(0)};}
struct Allocator;
fn reject() -> bool {
    FAIL_AT
        .try_with(|flag| {
            let count = flag.get();
            if count == 0 {
                return false;
            }
            flag.set(count - 1);
            count == 1
        })
        .unwrap_or(false)
}
// SAFETY: System layout/pointer contracts are forwarded unchanged; only one
// deliberately selected test-thread allocation fails, without touching frees.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if reject() {
            core::ptr::null_mut()
        } else {
            unsafe { System.alloc(layout) }
        }
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if reject() {
            core::ptr::null_mut()
        } else {
            unsafe { System.realloc(p, layout, size) }
        }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: Allocator = Allocator;
fn library() -> Library<RamFilesystem> {
    let mut fs = RamFilesystem::new(1024 * 1024);
    fs.create_dir("/library").unwrap();
    for (path, data) in [
        ("notes with space.txt", b"original\n".as_slice()),
        ("photo.png", b"\x89PNG\r\n\x1a\n".as_slice()),
        ("binary.bin", b"\0binary".as_slice()),
    ] {
        let path = format!("/library/{path}");
        fs.create_file(&path).unwrap();
        fs.write(&path, 0, data).unwrap();
    }
    Library::new(fs, "/library", true).unwrap()
}
fn request(method: &str, path: &str, body: &[u8]) -> Request {
    Request {
        method: method.as_bytes().to_vec(),
        path: path.as_bytes().to_vec(),
        body: body.to_vec(),
        headers: vec![],
    }
}
fn bytes(reply: Reply) -> Vec<u8> {
    match reply.body {
        Body::Finite(bytes) => bytes,
        _ => panic!("finite"),
    }
}
fn json(reply: Reply) -> serde_json::Value {
    serde_json::from_slice(&bytes(reply)).unwrap()
}
#[test]
fn actual_frontend_text_read_edit_conflict_and_reopen_contract() {
    let mut lib = library();
    let before = json(
        web::dispatch(
            &mut lib,
            &request("GET", "/api/files/text?path=notes%20with%20space.txt", b""),
        )
        .unwrap(),
    );
    assert_eq!(before["content"], "original\n");
    assert_eq!(before["version"].as_str().unwrap().len(), 64);
    let body=serde_json::to_vec(&serde_json::json!({"path":"notes with space.txt","content":"replacement\n","expectedHash":before["version"]})).unwrap();
    let saved = web::dispatch(&mut lib, &request("POST", "/api/files/edit", &body)).unwrap();
    assert_eq!(saved.status, 200);
    let saved = json(saved);
    assert_eq!(saved["success"], true);
    let conflict = web::dispatch(&mut lib, &request("POST", "/api/files/edit", &body)).unwrap();
    assert_eq!(conflict.status, 409);
    let after = json(
        web::dispatch(
            &mut lib,
            &request("GET", "/api/files/text?path=notes+with+space.txt", b""),
        )
        .unwrap(),
    );
    assert_eq!(after["content"], "replacement\n");
    assert_eq!(after["version"], saved["version"]);
}
#[test]
fn listing_resolution_and_encoded_paths_use_real_native_library() {
    let mut lib = library();
    let listed = json(web::dispatch(&mut lib, &request("GET", "/api/files?dir=", b"")).unwrap());
    let files = listed["files"].as_array().unwrap();
    assert_eq!(files.len(), 3);
    let notes = files
        .iter()
        .find(|file| file["path"] == "notes with space.txt")
        .unwrap();
    assert_eq!(notes["type"], "text");
    assert_eq!(notes["size"], 9);
    assert_eq!(notes["isDirectory"], false);
    let target = json(
        web::dispatch(
            &mut lib,
            &request("POST", "/api/desktop/resolve", br#"{"path":"photo.png"}"#),
        )
        .unwrap(),
    );
    assert_eq!(target["mediaType"], "image");
    assert_eq!(target["isDirectory"], false);
    assert_eq!(target["editable"], true);
    for path in [
        "/api/files/text?path=%2e%2e%2fnotes.txt",
        "/api/files/text?path=%ZZ",
        "/api/files/text?path=notes.txt&path=photo.png",
    ] {
        assert_eq!(
            web::dispatch(&mut lib, &request("GET", path, b""))
                .unwrap()
                .status,
            400
        );
    }
    assert_eq!(
        web::dispatch(
            &mut lib,
            &request("GET", "/api/files/text?path=binary.bin", b"")
        )
        .unwrap()
        .status,
        400
    );
}
#[test]
fn malformed_or_unsupported_edits_do_not_mutate_native_storage() {
    let mut lib = library();
    let revision = lib.revision();
    for body in [
        br#"{"path":"notes with space.txt","content":12}"#.as_slice(),
        br#"{"path":"notes with space.txt","content":"lost","expectedHash":"bad"}"#,
        br#"{"path":"notes with space.txt","base64Content":"eA=="}"#,
        b"{invalid",
    ] {
        assert_eq!(
            web::dispatch(&mut lib, &request("POST", "/api/files/edit", body))
                .unwrap()
                .status,
            400
        );
        assert_eq!(lib.revision(), revision);
        assert_eq!(
            lib.read_text("notes with space.txt").unwrap().content,
            "original\n"
        );
    }
    assert_eq!(
        web::dispatch(&mut lib, &request("POST", "/api/files/delete", b"{}"))
            .unwrap()
            .status,
        501
    );
}
#[test]
fn media_ranges_and_unsatisfied_range_are_actual_bytes() {
    let mut lib = library();
    for (range, status, expected) in [
        ("bytes=1-4", 206, b"PNG\r".as_slice()),
        ("bytes=-2", 206, b"\x1a\n"),
        ("bytes=6-", 206, b"\x1a\n"),
        ("bytes=100-200", 416, b""),
        ("bytes=1-2,4-5", 416, b""),
    ] {
        let mut req = request("GET", "/api/media/photo.png", b"");
        req.headers.push(Header::new(b"Range", range.as_bytes()));
        let reply = web::dispatch(&mut lib, &req).unwrap();
        assert_eq!(reply.status, status);
        assert_eq!(bytes(reply), expected);
    }
}
#[test]
fn uppercase_media_suffix_preserves_mime_and_range_bytes(){
    let mut fs=RamFilesystem::new(1024);fs.create_dir("/library").unwrap();
    for path in ["/library/Photo.PNG","/library/Photo.JPG","/library/Photo.JPEG","/library/Sound.WAV"]{fs.create_file(path).unwrap();fs.write(path,0,b"range-data").unwrap();}
    let mut lib=Library::new(fs,"/library",false).unwrap();
    for (path,mime) in [("Photo.PNG","image/png"),("Photo.JPG","image/jpeg"),("Photo.JPEG","image/jpeg"),("Sound.WAV","audio/wav")]{
        let mut req=request("GET",&format!("/api/media/{path}"),b"");req.headers.push(Header::new(b"Range",b"bytes=1-4"));
        let reply=web::dispatch(&mut lib,&req).unwrap();assert_eq!(reply.status,206);assert!(reply.headers.iter().any(|header|header.name==b"content-type"&&header.value==mime.as_bytes()));assert_eq!(bytes(reply),b"ange");
    }
}
#[test]
fn event_stream_is_explicit_and_unknown_routes_never_proxy() {
    let mut lib = library();
    let reply = web::dispatch(&mut lib, &request("GET", "/api/events/stream", b"")).unwrap();
    assert_eq!(reply.status, 200);
    assert!(
        reply
            .headers
            .iter()
            .any(|header| header.value == b"text/event-stream")
    );
    let Body::Stream(bytes) = reply.body else {
        panic!("stream")
    };
    assert!(
        std::str::from_utf8(&bytes)
            .unwrap()
            .contains("\"type\":\"connected\"")
    );
    assert_eq!(
        web::dispatch(&mut lib, &request("GET", "/api/unknown", b""))
            .unwrap()
            .status,
        501
    );
}
#[test]
fn native_configuration_reports_actual_library_write_policy(){
    let mut lib=library();let response=web::dispatch(&mut lib,&request("GET","/api/config",b"")).unwrap();assert_eq!(response.status,200);let config=json(response);assert_eq!(config["writeAccess"],"editableFolders");assert_eq!(config["editableFolders"],serde_json::json!([""]));assert_eq!(config["mediaRoots"][0]["namespaced"],false);assert_eq!(config["trashAvailable"],false);
    let mut fs=RamFilesystem::new(32);fs.create_dir("/library").unwrap();let mut read_only=Library::new(fs,"/library",false).unwrap();let config=json(web::dispatch(&mut read_only,&request("GET","/api/config",b"")).unwrap());assert_eq!(config["editableFolders"],serde_json::json!([]));assert_eq!(config["mediaRoots"][0]["editableFolders"],serde_json::json!([]));
}
#[test]
fn every_save_allocation_rejection_preserves_file_and_mutation_revision() {
    let req = request(
        "POST",
        "/api/files/edit",
        br#"{"path":"notes with space.txt","content":"new replacement\n"}"#,
    );
    let mut rejections = 0;
    for allocation in 1..256 {
        let mut lib = library();
        let revision = lib.revision();
        FAIL_AT.with(|flag| flag.set(allocation));
        let result = web::dispatch(&mut lib, &req);
        let remaining = FAIL_AT.with(|flag| flag.replace(0));
        if remaining != 0 {
            assert_eq!(result.unwrap().status, 200);
            assert_eq!(
                lib.read_text("notes with space.txt").unwrap().content,
                "new replacement\n"
            );
            assert!(rejections > 10);
            return;
        }
        assert!(
            matches!(result, Err(web::WebError::Capacity)),
            "allocation {allocation} must reject fallibly"
        );
        assert_eq!(lib.revision(), revision);
        assert_eq!(
            lib.read_text("notes with space.txt").unwrap().content,
            "original\n"
        );
        rejections += 1;
    }
    panic!("save never exhausted the actual finite allocation sequence");
}
#[test]
fn every_listing_allocation_rejection_returns_capacity_without_losing_storage() {
    let req = request("GET", "/api/files?dir=", b"");
    let mut rejections = 0;
    for allocation in 1..256 {
        let mut lib = library();
        let revision = lib.revision();
        FAIL_AT.with(|flag| flag.set(allocation));
        let result = web::dispatch(&mut lib, &req);
        let remaining = FAIL_AT.with(|flag| flag.replace(0));
        if remaining != 0 {
            assert_eq!(json(result.unwrap())["files"].as_array().unwrap().len(), 3);
            assert!(rejections > 10);
            return;
        }
        assert!(
            matches!(result, Err(web::WebError::Capacity)),
            "allocation {allocation} must reject fallibly"
        );
        assert_eq!(lib.revision(), revision);
        assert_eq!(lib.list("").unwrap().len(), 3);
        rejections += 1;
    }
    panic!("listing never exhausted actual allocation sequence");
}
#[test]
fn every_resolve_allocation_rejection_returns_capacity_without_losing_storage() {
    let req = request("POST", "/api/desktop/resolve", br#"{"path":"notes with space.txt"}"#);
    let mut rejections = 0;
    for allocation in 1..256 {
        let mut lib = library();
        let revision = lib.revision();
        FAIL_AT.with(|flag| flag.set(allocation));
        let result = web::dispatch(&mut lib, &req);
        let remaining = FAIL_AT.with(|flag| flag.replace(0));
        if remaining != 0 {
            assert_eq!(json(result.unwrap())["path"], "notes with space.txt");
            assert!(rejections > 0);
            return;
        }
        assert!(matches!(result, Err(web::WebError::Capacity)),
            "resolve allocation {allocation} must reject as capacity");
        assert_eq!(lib.revision(), revision);
        assert_eq!(lib.read_text("notes with space.txt").unwrap().content, "original\n");
        assert_eq!(lib.resolve("notes with space.txt", false).unwrap().path, "notes with space.txt");
        rejections += 1;
    }
    panic!("resolve never exhausted actual allocation sequence");
}
#[test]
fn json_string_corpus_matches_reference_and_rejects_malformed_before_mutation() {
    let mut lib = library();
    for content in [
        "",
        "quote\"slash\\/",
        "\u{0}\u{8}\u{c}\n\r\t",
        "Привет 🌍",
        "line\u{2028}next",
    ] {
        let encoded = serde_json::to_vec(
            &serde_json::json!({"path":"notes with space.txt","content":content}),
        )
        .unwrap();
        let response =
            web::dispatch(&mut lib, &request("POST", "/api/files/edit", &encoded)).unwrap();
        assert_eq!(response.status, 200);
        let mut buffer = [0; 256];
        let count = lib
            .read_media("notes with space.txt", 0, &mut buffer)
            .unwrap();
        assert_eq!(&buffer[..count], content.as_bytes());
        if !content.contains('\0') {
            let read = json(
                web::dispatch(
                    &mut lib,
                    &request("GET", "/api/files/text?path=notes%20with%20space.txt", b""),
                )
                .unwrap(),
            );
            assert_eq!(read["content"], content);
        }
    }
    let escaped = br#"{"path":"notes with space.txt","content":"\uD83C\uDF0D\u0041"}"#;
    assert_eq!(
        web::dispatch(&mut lib, &request("POST", "/api/files/edit", escaped))
            .unwrap()
            .status,
        200
    );
    assert_eq!(
        lib.read_text("notes with space.txt").unwrap().content,
        "🌍A"
    );
    for malformed in [
        br#"{"path":"notes with space.txt","content":"\uD800"}"#.as_slice(),
        br#"{"path":"notes with space.txt","content":"\uDC00"}"#,
        br#"{"path":"notes with space.txt","content":"\x00"}"#,
        br#"{"path":"notes with space.txt","content":"a","content":"b"}"#,
        br#"{"path":"notes with space.txt","content":"ok"} garbage"#,
    ] {
        let revision = lib.revision();
        assert_eq!(
            web::dispatch(&mut lib, &request("POST", "/api/files/edit", malformed))
                .unwrap()
                .status,
            400
        );
        assert_eq!(lib.revision(), revision);
    }
}
