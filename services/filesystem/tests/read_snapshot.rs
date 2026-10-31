use aluminos_filesystem::{Filesystem,AtomicReplace,ReadSnapshot,FileReader,RamFilesystem,Error};
use std::{alloc::{GlobalAlloc,Layout,System},cell::Cell};
thread_local!{static FAIL_AT:Cell<usize>=const{Cell::new(0)};}
struct Allocator;
fn reject()->bool{FAIL_AT.try_with(|flag|{let count=flag.get();if count==0{return false;}flag.set(count-1);count==1}).unwrap_or(false)}
// SAFETY: exact System layout/pointer forwarding with one armed rejection.
unsafe impl GlobalAlloc for Allocator{
    unsafe fn alloc(&self,layout:Layout)->*mut u8{if reject(){core::ptr::null_mut()}else{unsafe{System.alloc(layout)}}}
    unsafe fn realloc(&self,p:*mut u8,layout:Layout,size:usize)->*mut u8{if reject(){core::ptr::null_mut()}else{unsafe{System.realloc(p,layout,size)}}}
    unsafe fn dealloc(&self,p:*mut u8,layout:Layout){unsafe{System.dealloc(p,layout)}}
}
#[global_allocator]static ALLOCATOR:Allocator=Allocator;
fn fs()->RamFilesystem{let mut fs=RamFilesystem::new(1024);fs.create_file("/file").unwrap();fs.write("/file",0,b"original").unwrap();fs}
fn read(reader:&impl FileReader)->Vec<u8>{let mut result=vec![0;reader.len()as usize];let count=reader.read(0,&mut result).unwrap();assert_eq!(count,result.len());result}
#[test]
fn read_snapshot_survives_atomic_replace_write_truncate_remove_and_store_drop(){
    let mut fs=fs();let original=fs.read_snapshot("/file").unwrap();fs.replace_file("/file",b"replacement".to_vec()).unwrap();assert_eq!(read(&original),b"original");let replacement=fs.read_snapshot("/file").unwrap();
    fs.write("/file",0,b"NEW").unwrap();let changed=fs.read_snapshot("/file").unwrap();fs.truncate("/file",2).unwrap();fs.remove("/file").unwrap();drop(fs);
    assert_eq!(read(&original),b"original");assert_eq!(read(&replacement),b"replacement");assert_eq!(read(&changed),b"NEWlacement");let mut tail=[0;4];assert_eq!(changed.read(9,&mut tail).unwrap(),2);assert_eq!(&tail[..2],b"nt");assert_eq!(changed.read(u64::MAX,&mut tail).unwrap(),0);
}
#[test]
fn acquiring_reader_reuses_owned_payload_without_allocation_or_whole_file_copy(){
    let mut fs=fs();let payload=b"owned without copy".to_vec();let pointer=payload.as_ptr();fs.replace_file("/file",payload).unwrap();FAIL_AT.with(|flag|flag.set(1));let reader=fs.read_snapshot("/file");let remaining=FAIL_AT.with(|flag|flag.replace(0));assert_eq!(remaining,1);let reader=reader.unwrap();assert_eq!(reader.bytes().as_ptr(),pointer);assert_eq!(reader.bytes(),b"owned without copy");
}
#[test]
fn rejected_replacement_returns_exact_owned_payload_and_preserves_both_versions(){
    let mut fs=fs();let old=fs.read_snapshot("/file").unwrap();let replacement=b"new owned".to_vec();let pointer=replacement.as_ptr();FAIL_AT.with(|flag|flag.set(1));let rejected=fs.replace_file("/file",replacement);let remaining=FAIL_AT.with(|flag|flag.replace(0));assert_eq!(remaining,0);let rejected=rejected.unwrap_err();assert_eq!(rejected.error,Error::NoSpace);assert_eq!(rejected.bytes.as_ptr(),pointer);assert_eq!(read(&old),b"original");assert_eq!(read(&fs.read_snapshot("/file").unwrap()),b"original");fs.replace_file("/file",rejected.bytes).unwrap();assert_eq!(read(&old),b"original");assert_eq!(read(&fs.read_snapshot("/file").unwrap()),b"new owned");
}
#[test]
fn each_shared_write_and_truncate_allocation_failure_preserves_reader_and_file(){
    for truncate in [false,true]{let mut reached=false;for allocation in 1..32{
        let mut fs=fs();let reader=fs.read_snapshot("/file").unwrap();FAIL_AT.with(|flag|flag.set(allocation));let result=if truncate{fs.truncate("/file",16)}else{fs.write("/file",7,b"extended").map(|_|())};let remaining=FAIL_AT.with(|flag|flag.replace(0));
        assert_eq!(read(&reader),b"original");if remaining!=0{result.unwrap();reached=true;break;}
        assert_eq!(result,Err(Error::NoSpace));let current=fs.read_snapshot("/file").unwrap();assert_eq!(read(&current),b"original");assert_eq!(current.bytes().as_ptr(),reader.bytes().as_ptr(),"failed mutation must not detach the current store");
    }assert!(reached);}
}
#[test]
fn no_op_and_invalid_mutations_do_not_allocate_while_a_reader_retains_bytes(){
    let mut fs=fs();let reader=fs.read_snapshot("/file").unwrap();FAIL_AT.with(|flag|flag.set(1));
    let empty=fs.write("/file",u64::MAX,b"");let same=fs.truncate("/file",8);let overflow=fs.write("/file",u64::MAX,b"x");let duplicate=fs.create_file("/file");let invalid=fs.create_file("relative");
    let remaining=FAIL_AT.with(|flag|flag.replace(0));assert_eq!(remaining,1);assert_eq!(empty,Ok(0));assert_eq!(same,Ok(()));assert_eq!(overflow,Err(Error::FileTooLarge));assert_eq!(duplicate,Err(Error::AlreadyExists));assert_eq!(invalid,Err(Error::InvalidPath));assert_eq!(read(&reader),b"original");
}
#[test]
fn empty_root_initialization_and_queries_allocate_nothing(){
    FAIL_AT.with(|flag|flag.set(1));let mut fs=RamFilesystem::empty(usize::MAX);let metadata=fs.metadata("/");let entries=fs.read_dir("/");let invalid=fs.create_file("/");let remaining=FAIL_AT.with(|flag|flag.replace(0));
    assert_eq!(remaining,1);assert_eq!(metadata.unwrap().kind,aluminos_filesystem::NodeKind::Directory);assert!(entries.unwrap().is_empty());assert_eq!(invalid,Err(Error::AlreadyExists));
}
