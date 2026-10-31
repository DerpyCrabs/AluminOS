use aluminos_filesystem::{AtomicReplace,Error,Filesystem,NodeKind,RamFilesystem};
#[test]
fn allocation_free_empty_root_has_the_same_directory_and_path_invariants(){
    let mut empty=RamFilesystem::empty(32);let mut original=RamFilesystem::new(32);
    for fs in [&mut empty,&mut original]{
        assert_eq!(fs.metadata("/").unwrap().kind,NodeKind::Directory);assert!(fs.read_dir("/").unwrap().is_empty());
        assert_eq!(fs.create_dir("/"),Err(Error::AlreadyExists));assert_eq!(fs.create_file("/"),Err(Error::AlreadyExists));assert_eq!(fs.remove("/"),Err(Error::RootRemoval));
        assert_eq!(fs.read("/",0,&mut[0]),Err(Error::IsDirectory));assert_eq!(fs.write("/",0,b""),Err(Error::IsDirectory));assert_eq!(fs.truncate("/",0),Err(Error::IsDirectory));assert_eq!(fs.replace_file("/",vec![]).unwrap_err().error,Error::IsDirectory);
        for path in ["relative","/missing/file","/a/../b"]{assert!(fs.create_file(path).is_err());}
        fs.create_dir("/docs").unwrap();fs.create_file("/docs/file").unwrap();fs.write("/docs/file",0,b"native").unwrap();assert_eq!(fs.read_dir("/").unwrap()[0].name,"docs");assert_eq!(fs.remove("/docs"),Err(Error::DirectoryNotEmpty));fs.remove("/docs/file").unwrap();fs.remove("/docs").unwrap();assert!(fs.read_dir("/").unwrap().is_empty());
    }
}
