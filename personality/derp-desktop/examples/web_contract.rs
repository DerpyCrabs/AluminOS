//! Host receipt from the actual local web boundary; no host filesystem backend.
use aluminos_derp::{local::Body, native_backend::Library};
use aluminos_derp_desktop::web;
use aluminos_filesystem::{Filesystem, resource::ResourceVolume};
use aluminos_http::{Header, client::Request};
use serde_json::{Value, json};
fn request(method: &str, path: &str, body: Value) -> Request {
    Request {
        method: method.as_bytes().to_vec(),
        path: path.as_bytes().to_vec(),
        headers: vec![],
        body: if body.is_null() {
            vec![]
        } else {
            serde_json::to_vec(&body).unwrap()
        },
    }
}
fn get(library: &mut Library<ResourceVolume>, request: Request, status: u16) -> Value {
    let reply = web::dispatch(library, &request).unwrap();
    assert_eq!(reply.status, status);
    let Body::Finite(body) = reply.body else {
        panic!("finite")
    };
    serde_json::from_slice(&body).unwrap()
}
fn route_json(route:&mut aluminos_derp_desktop::web_route::Route<ResourceVolume>,request:Request,status:u16)->Value{
    route.start(aluminos_derp::connection::ConnectionGeneration(1),&request).unwrap();let mut bytes=Vec::new();while let Some(delivery)=route.take().unwrap(){match delivery.output(){aluminos_derp::local::Output::Headers{status:actual,..}=>assert_eq!(*actual,status),aluminos_derp::local::Output::Body(body)=>bytes.extend_from_slice(body),aluminos_derp::local::Output::Finish=>assert!(delivery.failure().is_none())};route.complete(delivery).unwrap();}serde_json::from_slice(&bytes).unwrap()
}
fn main() {
    let mut fs = ResourceVolume::empty(16 * 1024 * 1024);
    fs.create_dir("/library").unwrap();
    fs.create_dir("/library/Source").unwrap();
    for (path, bytes) in [
        ("notes.txt", b"original\n".as_slice()),
        ("photo.png", b"\x89PNG\r\n\x1a\n".as_slice()),
        ("Source/file.bin", b"\0binary".as_slice()),
    ] {
        let path = format!("/library/{path}");
        fs.create_file(&path).unwrap();
        fs.write(&path, 0, bytes).unwrap();
    }
    let mut library = Library::new(fs, "/library", true).unwrap();
    let wire_config=get(&mut library,request("GET","/api/config",Value::Null),200);
    let wire_listed = get(
        &mut library,
        request("GET", "/api/files?dir=", Value::Null),
        200,
    );
    let listed=wire_listed["files"].as_array().unwrap().iter().map(|entry|json!({"path":entry["path"],"name":entry["name"],"mediaType":entry["type"],"isDirectory":entry["isDirectory"],"size":entry["size"]})).collect::<Vec<_>>();
    let resolved = get(
        &mut library,
        request("POST", "/api/desktop/resolve", json!({"path":"photo.png"})),
        200,
    );
    let resolved = json!({"path":resolved["path"],"isDirectory":resolved["isDirectory"],"mediaType":resolved["mediaType"]});
    let before = get(
        &mut library,
        request("GET", "/api/files/text?path=notes.txt", Value::Null),
        200,
    );
    let save = json!({"path":"notes.txt","content":"changed\n","expectedHash":before["version"]});
    let saved = get(
        &mut library,
        request("POST", "/api/files/edit", save.clone()),
        200,
    );
    let revision = library.revision();
    get(&mut library, request("POST", "/api/files/edit", save), 409);
    let after = get(
        &mut library,
        request("GET", "/api/files/text?path=notes.txt", Value::Null),
        200,
    );
    get(
        &mut library,
        request("GET", "/api/files/text?path=Source%2Ffile.bin", Value::Null),
        400,
    );
    let mut range = request("GET", "/api/media/photo.png", Value::Null);
    range.headers.push(Header::new(b"Range", b"bytes=1-4"));
    let reply = web::dispatch(&mut library, &range).unwrap();
    assert_eq!(reply.status, 206);
    let Body::Finite(range) = reply.body else {
        panic!("finite")
    };
    let conflict_preserves_revision = library.revision() == revision;
    let mut corpus = Vec::new();
    for content in [
        "",
        "quote\"slash\\/",
        "\u{8}\u{c}\n\r\t",
        "Привет 🌍",
        "line\u{2028}next",
    ] {
        let input = json!({"path":"notes.txt","content":content});
        let saved = get(
            &mut library,
            request("POST", "/api/files/edit", input.clone()),
            200,
        );
        let read = get(
            &mut library,
            request("GET", "/api/files/text?path=notes.txt", Value::Null),
            200,
        );
        corpus.push(json!({"input":input,"saved":saved,"read":read}));
    }
    // Exercise the real local ownership route, not just its buffered wire helper.
    static ASSETS:&[(&str,&str,&[u8])]=&[("/index.html","text/html",b"contract fixture")];
    let mut route=aluminos_derp_desktop::web_route::Route::new(library,ASSETS).unwrap().with_file_creation();let generation=aluminos_derp::connection::ConnectionGeneration(1);route.activate(generation).unwrap();
    let mut input=request("GET","/api/media/photo.png",Value::Null);input.headers.push(Header::new(b"Range",b"bytes=1-4"));route.start(generation,&input).unwrap();let mut streamed=Vec::new();
    while let Some(delivery)=route.take().unwrap(){match delivery.output(){aluminos_derp::local::Output::Headers{status,..}=>assert_eq!(*status,206),aluminos_derp::local::Output::Body(bytes)=>streamed.extend_from_slice(bytes),aluminos_derp::local::Output::Finish=>assert!(delivery.failure().is_none())};route.complete(delivery).unwrap();}assert_eq!(streamed,range);assert_eq!(route.active(),0);
    let settings_before=route_json(&mut route,request("GET","/api/settings",Value::Null),200);let mut settings_cases=Vec::new();
    for(path,body)in[("/api/settings/viewMode",json!({"path":"","viewMode":"list"})),("/api/settings/sortOrder",json!({"path":"","field":"size","direction":"desc"})),("/api/settings/fileColumns",json!({"scope":"media","createdDate":true,"size":false,"favorite":true,"views":false})),("/api/settings/autoSave",json!({"filePath":"notes.txt","enabled":true,"readOnly":false})),("/api/settings/autoSave",json!({"filePath":"notes.txt","enabled":false})),("/api/settings/workspaceTransition",json!({"value":"instant"}))]{let result=route_json(&mut route,request("POST",path,body.clone()),200);settings_cases.push(json!({"path":path,"body":body,"response":result}));}
    let settings_after=route_json(&mut route,request("GET","/api/settings",Value::Null),200);
    let mut file_cases=Vec::new();
    for(method,path,body)in[
        ("POST","/api/files/create",json!({"type":"folder","path":"Created"})),
        ("POST","/api/files/create",json!({"path":"Created/雪.txt","content":"created 🌍"})),
        ("GET","/api/files/text?path=Created%2F%E9%9B%AA.txt",Value::Null),
        ("POST","/api/files/edit",json!({"path":"Created/雪.txt","content":"replacement"})),
        ("GET","/api/files/text?path=Created%2F%E9%9B%AA.txt",Value::Null),
        ("POST","/api/files/delete",json!({"path":"Created/雪.txt"})),
        ("POST","/api/files/delete",json!({"path":"Created"})),
        ("POST","/api/files/create",json!({"type":"file","path":"empty.txt","content":""})),
        ("POST","/api/files/delete",json!({"path":"empty.txt"})),
    ]{let result=route_json(&mut route,request(method,path,body.clone()),200);file_cases.push(json!({"method":method,"path":path,"body":body,"response":result}));}
    println!(
        "{}",
        json!({"fileCases":file_cases,"listed":listed,"wireSettingsBefore":settings_before,"wireSettingsAfter":settings_after,"settingsCases":settings_cases,"wireConfig":wire_config,"wireListed":wire_listed,"resolved":resolved,"before":before,"savedVersion":saved["version"],"after":after,"conflict":"Conflict","conflictPreservesRevision":conflict_preserves_revision,"binary":"Binary","mediaRange":streamed,"textCorpus":corpus,"receiptSource":"actual-local-web-route","guestHosting":false})
    );
}
