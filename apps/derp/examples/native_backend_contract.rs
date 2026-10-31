//! Remote-only artifact receipt from the actual native backend and RAM store.
//! JSON emission is test tooling; native services exchange typed Rust values.
use aluminos_derp::{Kind,native_backend::Library};
use aluminos_filesystem::{Filesystem,RamFilesystem};
fn hash(value:[u8;32])->String{value.iter().map(|byte|format!("{byte:02x}")).collect()}
fn quote(value:&str)->String{
    use std::fmt::Write;let mut result=String::from("\"");
    for c in value.chars(){match c{'"'=>result.push_str("\\\""),'\\'=>result.push_str("\\\\"),'\n'=>result.push_str("\\n"),'\r'=>result.push_str("\\r"),'\t'=>result.push_str("\\t"),c if c<'\u{20}'=>write!(result,"\\u{:04x}",c as u32).unwrap(),c=>result.push(c)}}result.push('"');result
}
fn kind(value:Kind)->&'static str{match value{Kind::Directory=>"folder",Kind::Image=>"image",Kind::Text=>"text",Kind::Audio=>"audio",Kind::Video=>"video",Kind::Pdf=>"pdf",Kind::Document=>"document",Kind::Reader=>"book",Kind::Other=>"other"}}
fn main(){
    let mut fs=RamFilesystem::new(16*1024*1024);fs.create_dir("/library").unwrap();fs.create_dir("/library/Source").unwrap();
    for(path,data)in[("/library/notes.txt",b"original\n".as_slice()),("/library/photo.png",b"\x89PNG\r\n\x1a\n".as_slice()),("/library/Source/file.bin",b"\0binary".as_slice())]{fs.create_file(path).unwrap();fs.write(path,0,data).unwrap();}
    let mut library=Library::new(fs,"/library",true).unwrap();
    let listed=library.list("").unwrap().into_iter().map(|entry|format!("{{\"path\":{},\"name\":{},\"mediaType\":{},\"isDirectory\":{},\"size\":{}}}",quote(&entry.path),quote(&entry.name),quote(kind(entry.kind)),entry.kind==Kind::Directory,entry.size)).collect::<Vec<_>>().join(",");
    let target=library.resolve("photo.png",false).unwrap();let first=library.read_text("notes.txt").unwrap();
    let version=library.save_text("notes.txt","changed\n",Some(first.hash)).unwrap();
    let before_conflict=library.revision();let conflict=library.save_text("notes.txt","lost update",Some(first.hash)).unwrap_err();
    let after=library.read_text("notes.txt").unwrap();let mut range=[0;4];library.read_media("photo.png",1,&mut range).unwrap();
    println!("{{\"listed\":[{listed}],\"resolved\":{{\"path\":{},\"isDirectory\":{},\"mediaType\":{}}},\"before\":{{\"content\":{},\"version\":{}}},\"savedVersion\":{},\"after\":{{\"content\":{},\"version\":{}}},\"conflictPreservesRevision\":{},\"conflict\":{},\"binary\":{},\"mediaRange\":{:?}}}",quote(&target.path),target.kind==Kind::Directory,quote(kind(target.kind)),quote(&first.content),quote(&hash(first.hash)),quote(&hash(version)),quote(&after.content),quote(&hash(after.hash)),library.revision()==before_conflict,quote(&format!("{conflict:?}")),quote(&format!("{:?}",library.read_text("Source/file.bin").unwrap_err())),range);
}
