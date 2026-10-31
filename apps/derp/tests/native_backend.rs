use aluminos_derp::{Kind,native_backend::{Library,BackendError}};
use aluminos_filesystem::{Filesystem,RamFilesystem,AtomicReplace};
fn library(editable:bool)->Library<RamFilesystem>{
    let mut fs=RamFilesystem::new(16*1024*1024);fs.create_dir("/library").unwrap();fs.create_dir("/library/Source").unwrap();
    for (path,bytes) in [("/library/notes.txt",b"original\n".as_slice()),("/library/photo.png",b"\x89PNG\r\n\x1a\n".as_slice()),("/library/Source/file.bin",b"\0binary".as_slice())]{fs.create_file(path).unwrap();fs.write(path,0,bytes).unwrap();}
    Library::new(fs,"/library",editable).unwrap()
}
#[test]
fn native_library_lists_resolves_and_reads_real_native_storage(){
    let mut lib=library(true);let entries=lib.list("").unwrap();assert_eq!(entries.iter().map(|e|e.path.as_str()).collect::<Vec<_>>(),["Source","notes.txt","photo.png"]);
    assert_eq!(entries[0].kind,Kind::Directory);assert_eq!(lib.resolve("photo.png",false).unwrap().kind,Kind::Image);
    assert_eq!(lib.resolve("notes.txt",false).unwrap().kind,Kind::Text);
    let mut bytes=[0;4];assert_eq!(lib.read_media("photo.png",1,&mut bytes).unwrap(),4);assert_eq!(&bytes,b"PNG\r");
    assert_eq!(lib.read_media("photo.png",999,&mut bytes).unwrap(),0);assert_eq!(lib.read_media("Source",0,&mut bytes),Err(BackendError::Directory));
    for path in ["../notes.txt","Source/../notes.txt","/notes.txt","Source//file.bin","Source\\file.bin"]{assert_eq!(lib.resolve(path,false),Err(BackendError::Path));}
}
#[test]
fn native_editor_hash_conflicts_and_failed_save_preserve_bytes_and_event_revision(){
    let mut lib=library(true);let first=lib.read_text("notes.txt").unwrap();assert_eq!(first.content,"original\n");
    let revision=lib.revision();let saved=lib.save_text("notes.txt","changed\n",Some(first.hash)).unwrap();assert_ne!(saved,first.hash);assert!(lib.revision()>revision);
    let revision=lib.revision();assert_eq!(lib.save_text("notes.txt","lost update",Some(first.hash)),Err(BackendError::Conflict));assert_eq!(lib.read_text("notes.txt").unwrap().content,"changed\n");assert_eq!(lib.revision(),revision);
    assert_eq!(lib.read_text("Source/file.bin"),Err(BackendError::Binary));
    let mut read_only=library(false);assert_eq!(read_only.save_text("notes.txt","bad",None),Err(BackendError::ReadOnly));assert_eq!(read_only.read_text("notes.txt").unwrap().content,"original\n");
}
#[test]
fn native_atomic_replace_keeps_old_file_and_returns_rejected_owned_payload(){
    let mut fs=RamFilesystem::new(4);fs.create_file("/file").unwrap();fs.write("/file",0,b"old").unwrap();
    let replacement=b"too big".to_vec();let failure=fs.replace_file("/file",replacement).unwrap_err();assert_eq!(failure.bytes,b"too big");let mut bytes=[0;3];fs.read("/file",0,&mut bytes).unwrap();assert_eq!(&bytes,b"old");
    fs.replace_file("/file",b"new!".to_vec()).unwrap();let mut bytes=[0;4];assert_eq!(fs.read("/file",0,&mut bytes).unwrap(),4);assert_eq!(&bytes,b"new!");
}
#[test]
fn native_text_limit_and_storage_failure_do_not_limit_media_or_publish_false_save(){
    use aluminos_derp::native_backend::MAX_TEXT_BYTES;
    let mut fs=RamFilesystem::new(MAX_TEXT_BYTES+1);fs.create_file("/large.bin").unwrap();let bytes=vec![b'x';MAX_TEXT_BYTES+1];fs.write("/large.bin",0,&bytes).unwrap();
    let mut lib=Library::new(fs,"/",true).unwrap();assert_eq!(lib.read_text("large.bin"),Err(BackendError::TooLarge));
    let mut end=[0];assert_eq!(lib.read_media("large.bin",MAX_TEXT_BYTES as u64,&mut end).unwrap(),1);assert_eq!(end,[b'x']);
    let revision=lib.revision();assert_eq!(lib.save_text("large.bin",std::str::from_utf8(&bytes).unwrap(),None),Err(BackendError::TooLarge));assert_eq!(lib.revision(),revision);
    let mut fs=RamFilesystem::new(4);fs.create_file("/file.txt").unwrap();fs.write("/file.txt",0,b"old\n").unwrap();
    let mut lib=Library::new(fs,"/",true).unwrap();let original=lib.read_text("file.txt").unwrap();let revision=lib.revision();
    assert_eq!(lib.save_text("file.txt","storage exceeds",Some(original.hash)),Err(BackendError::TooLarge));assert_eq!(lib.read_text("file.txt").unwrap(),original);assert_eq!(lib.revision(),revision);
}
