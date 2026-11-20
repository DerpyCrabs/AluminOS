//! Host-only model invokes actual C exports over the production FileStore helpers.
//! It never constructs a fake hardware Host/Frames/Scheduler authority.
use super::*;
use std::rc::Rc;
use aluminos_libc_native_runtime::{activation::*,browser::BrowserConfig};
use std::{cell::RefCell,ffi::{c_char,c_void,CStr},ptr::{self,NonNull},sync::atomic::AtomicI32};
struct Pages{pointer:NonNull<u8>,size:usize}
unsafe impl PageLease for Pages{fn base(&self)->NonNull<u8>{self.pointer}fn bytes(&self)->usize{self.size}}
impl Drop for Pages{fn drop(&mut self){unsafe{std::alloc::dealloc(self.pointer.as_ptr(),std::alloc::Layout::from_size_align(self.size,4096).unwrap())}}}
struct View{pages:std::mem::ManuallyDrop<Pages>,mode:MappingAccess}
unsafe impl MappingLease for View{fn base(&self)->NonNull<u8>{self.pages.base()}fn bytes(&self)->usize{self.pages.bytes()}fn access(&self)->MappingAccess{self.mode}}
struct Cap{store:Rc<RefCell<FileStore>>,index:usize,access:Access}
struct Model{released:std::cell::Cell<usize>,fail_protect:std::cell::Cell<bool>,park_view:std::cell::Cell<usize>,store:Rc<RefCell<FileStore>>,relative_calls:std::cell::Cell<usize>,waits:std::cell::Cell<usize>}
impl Model{fn validate(&self,cap:&Cap)->Result<()>{if Rc::ptr_eq(&self.store,&cap.store){Ok(())}else{Err(Error::BadHandle)}}}
unsafe impl NativeServices for Model{
    type Mask<'a>=();fn mask(&self){}fn is_current_context(&self)->bool{true}
    type Mapping=View;
    fn map_zeroed(&self,n:usize,mode:MappingAccess)->Result<View>{Ok(View{pages:std::mem::ManuallyDrop::new(self.allocate_pages(n)?),mode})}
    fn map_file(&self,cap:&Cap,offset:u64,length:usize,mode:MappingAccess,view:FileView)->Result<View>{
        self.validate(cap)?;if !cap.access.readable(){return Err(Error::Denied);}
        let (count,copy)=file_view_plan(self.metadata(cap)?,offset,length,mode,view,7168)?;
        let pages=self.allocate_pages(count)?;
        let bytes=unsafe{std::slice::from_raw_parts_mut(pages.base().as_ptr(),pages.bytes())};
        populate_view(bytes,copy,offset,|at,out|{let n=out.len().min(3);self.read_at(cap,at,&mut out[..n])})?;
        Ok(View{pages:std::mem::ManuallyDrop::new(pages),mode})
    }
    fn protect_mapping(&self,view:&mut View,mode:MappingAccess)->Result<()>{if self.fail_protect.get(){return Err(Error::Io);}view.mode=mode;Ok(())}
    fn release_mapping(&self,view:View)->Result<()>{self.released.set(self.released.get()+1);drop(std::mem::ManuallyDrop::into_inner(view.pages));Ok(())}
    type Pages=Pages;type OwnedFile=Cap;type Directory=DirectoryData;
    type Reservation=NoReservation;
    fn allocate_pages(&self,n:usize)->Result<Pages>{let size=n.checked_mul(4096).ok_or(Error::Overflow)?;let layout=std::alloc::Layout::from_size_align(size,4096).map_err(|_|Error::Invalid)?;let pointer=NonNull::new(unsafe{std::alloc::alloc_zeroed(layout)}).ok_or(Error::Exhausted)?;Ok(Pages{pointer,size})}
    fn open(&self,path:&[u8],o:OpenOptions)->Result<Cap>{let p=self.store.borrow().resolve("/",path)?;let index=self.store.borrow_mut().open(&p,o,now(3))?;Ok(Cap{store:Rc::clone(&self.store),index,access:o.access})}
    fn relative_open(&self,cap:&Cap,path:&[u8],o:OpenOptions)->Result<Cap>{self.validate(cap)?;self.relative_calls.set(self.relative_calls.get()+1);let index=self.store.borrow_mut().relative_open(cap.index,path,o,now(3))?;Ok(Cap{store:Rc::clone(&self.store),index,access:o.access})}
    fn snapshot_directory(&self,cap:&Cap)->Result<DirectoryData>{self.validate(cap)?;self.store.borrow_mut().snapshot(cap.index)}
    fn read_at(&self,cap:&Cap,off:u64,out:&mut[u8])->Result<usize>{self.validate(cap)?;if !cap.access.readable(){return Err(Error::Denied);}self.store.borrow_mut().read(cap.index,off,out,now(4))}
    fn write(&self,cap:&Cap,pos:WritePosition,input:&[u8])->Result<WriteResult>{self.validate(cap)?;if !cap.access.writable(){return Err(Error::Denied);}self.store.borrow_mut().write(cap.index,pos,input,now(4))}
    fn metadata(&self,cap:&Cap)->Result<Metadata>{self.validate(cap)?;self.store.borrow_mut().metadata(cap.index)}
    fn path_metadata(&self,path:&[u8],_:bool)->Result<Metadata>{let mut s=self.store.borrow_mut();let p=s.resolve("/",path)?;let i=s.index(&p)?;s.metadata(i)}
    fn relative_metadata(&self,cap:&Cap,path:&[u8],_:bool)->Result<Metadata>{self.validate(cap)?;self.store.borrow_mut().relative(cap.index,path)}
    fn file_path(&self,cap:&Cap,out:&mut[u8])->Result<usize>{self.validate(cap)?;copy_output(self.store.borrow().objects[cap.index].path.as_bytes(),out)}
    fn is_terminal(&self,cap:&Cap)->Result<bool>{self.validate(cap)?;Ok(false)}
    fn clock(&self,_:Clock)->Result<Timestamp>{Ok(now(5))}
    fn entropy(&self,_:&mut[u8])->Result<()>{Err(Error::Unsupported)}
    fn component_id(&self)->ComponentId{ComponentId::assigned(29).unwrap()}fn task_id(&self)->TaskId{TaskId::assigned(31).unwrap()}
    fn task_name(&self,_:TaskId,_:&mut[u8])->Result<usize>{Err(Error::Missing)}
    fn diagnostic(&self,_:&[u8]){}fn fatal(&self)->!{std::process::abort()}
    fn compare_park(&self,_:&AtomicI32,_:i32,time:Option<Duration>)->Result<()>{assert!(time.is_some());if self.park_view.get()!=0{unsafe{
        let p=self.park_view.get() as *mut c_void;
        assert_eq!(aluminos_libc_v1_VmProtect(p,4096,1),16);
        assert_eq!(aluminos_libc_v1_VmUnmap(p,4096),16);
    }}self.waits.set(self.waits.get()+1);Err(Error::TimedOut)}
    fn wake(&self,_:&AtomicI32,_:Wake)->Result<usize>{Err(Error::Unsupported)}fn yield_now(&self){}fn exit_task(&self)->!{std::process::abort()}
}
extern "C" fn fatal()->!{std::process::abort()}
unsafe extern "C" fn allocate(_:usize)->*mut c_void{ptr::null_mut()}
unsafe extern "C" fn free(_: *mut c_void){std::process::abort()}
aluminos_libc_native_runtime::export_runtime!(BROWSER,Model,16,8,8,fatal);
fn records(bytes:&[u8])->Vec<(u64,u64,u8,Vec<u8>)>{
    let mut result=Vec::new();let mut at=0;
    while at<bytes.len(){let len=u16::from_le_bytes(bytes[at+16..at+18].try_into().unwrap()) as usize;assert!(len>=24&&len%8==0);let name=&bytes[at+19..at+len];let n=name.iter().position(|b|*b==0).unwrap();result.push((u64::from_le_bytes(bytes[at..at+8].try_into().unwrap()),u64::from_le_bytes(bytes[at+8..at+16].try_into().unwrap()),bytes[at+18],name[..n].to_vec()));at+=len;}assert_eq!(at,bytes.len());result
}
#[test]
fn browser_export_calls_real_resources_dirents_and_partial_pread(){unsafe{
    let mut store=store();store.install_resources(&[ResourceFile{path:b"/res/fonts/a.ttf",data:b"font bytes"},ResourceFile{path:b"/res/fonts/b.ttf",data:b"other"},ResourceFile{path:b"/res/fonts.conf",data:b"config"}],now(2)).unwrap();
    let model=Box::leak(Box::new(Model{released:std::cell::Cell::new(0),fail_protect:std::cell::Cell::new(false),park_view:std::cell::Cell::new(0),store:Rc::new(RefCell::new(store)),relative_calls:std::cell::Cell::new(0),waits:std::cell::Cell::new(0)}));
    let arg=*b"browser\0";let arg=Box::leak(Box::new(arg));let argv=Box::leak(Box::new([arg.as_mut_ptr().cast::<c_char>(),ptr::null_mut()]));let env=Box::leak(Box::new([ptr::null_mut::<c_char>()]));
    let runtime=Box::leak(Box::new(Runtime::<_,16,8,8>::new(model,Config{startup:Startup{argc:1,argv:argv.as_mut_ptr(),envc:0,envp:env.as_mut_ptr()},cwd:b"/res/fonts/..",fini:&[],allocator:Allocator{allocate,free},stat:StatPolicy{volumes: &[aluminos_libc_native_runtime::activation::StorageDevice { storage: 0, device: 17 }],principal:Principal{uid:1000,gid:2000},block_size:4096,read_mode:0o400,write_mode:0o200,execute_mode:0o100,diagnostic_device:18}},[None,None,None]).unwrap()));
    runtime.configure_browser(BrowserConfig{executable_path:b"/components/browser",hostname:b"actual-fixture-host",clock_ticks_per_second:1_000_000_000,physical_pages:16384}).unwrap();BROWSER.install(runtime).unwrap();
    let mut initial_cwd=[0x44u8;128];assert_eq!(aluminos_libc_v1_GetCwd(initial_cwd.as_mut_ptr().cast(),128),0);assert_eq!(CStr::from_ptr(initial_cwd.as_ptr().cast()).to_bytes(),b"/res");
    assert_eq!(aluminos_libc_v1_GetUid(),1000);assert_eq!(aluminos_libc_v1_GetEuid(),1000);assert_eq!(aluminos_libc_v1_GetGid(),2000);assert_eq!(aluminos_libc_v1_GetEgid(),2000);
    let mut text=[0u8;128];assert_eq!(aluminos_libc_executable_path(text.as_mut_ptr().cast(),text.len()),0);assert_eq!(CStr::from_ptr(text.as_ptr().cast()).to_bytes(),b"/components/browser");text.fill(0x44);assert_eq!(aluminos_libc_executable_path(text.as_mut_ptr().cast(),2),36);assert_eq!(text,[0x44;128]);
    let mut value=-77;assert_eq!(aluminos_libc_v1_Sysconf(30,&mut value),0);assert_eq!(value,4096);assert_eq!(aluminos_libc_v1_Sysconf(85,&mut value),0);assert_eq!(value,16384);assert_eq!(aluminos_libc_v1_Sysconf(4,&mut value),0);assert_eq!(value,16);assert_eq!(aluminos_libc_v1_Sysconf(16,&mut value),95);assert_eq!(value,16);
    let mut dir=-1;assert_eq!(aluminos_libc_v1_OpenDir(c"/res/fonts".as_ptr(),&mut dir),0);
    let mut buffer=[0x44u8;2048];let mut count=999;assert_eq!(aluminos_libc_v1_ReadEntries(dir,buffer.as_mut_ptr().cast(),8,&mut count),22);assert_eq!(count,999);assert_eq!(buffer,[0x44;2048]);
    assert_eq!(aluminos_libc_v1_ReadEntries(dir,buffer.as_mut_ptr().cast(),24,&mut count),0);let first=records(&buffer[..count]);assert_eq!(first.len(),1);assert_eq!(first[0].3,b".");assert_eq!(first[0].1,1);
    let mut duplicate=-1;assert_eq!(aluminos_libc_v1_Dup(dir,0,&mut duplicate),0);assert_eq!(aluminos_libc_v1_ReadEntries(duplicate,buffer.as_mut_ptr().cast(),2048,&mut count),0);
    let rest=records(&buffer[..count]);assert_eq!(rest.iter().map(|e|e.3.clone()).collect::<Vec<_>>(),[b"..".to_vec(),b"a.ttf".to_vec(),b"b.ttf".to_vec()]);assert_eq!(rest[1].2,8);
    assert_eq!(aluminos_libc_v1_ReadEntries(dir,buffer.as_mut_ptr().cast(),2048,&mut count),0);assert_eq!(count,0);
    let mut offset=-1;assert_eq!(aluminos_libc_v1_Seek(dir,0,0,&mut offset),0);assert_eq!(aluminos_libc_v1_ReadEntries(dir,buffer.as_mut_ptr().cast(),2048,&mut count),0);assert_eq!(records(&buffer[..count]).len(),4);
    let mut file=-1;assert_eq!(aluminos_libc_v1_Openat(dir,c"a.ttf".as_ptr(),0,0,&mut file),0);assert_eq!(model.relative_calls.get(),1);
    let mut length=-1;let mut data=[0x44u8;20];assert_eq!(aluminos_libc_v1_Pread(file,data.as_mut_ptr().cast(),20,5,&mut length),0);assert_eq!(length,5);assert_eq!(&data[..5],b"bytes");assert_eq!(&data[5..],[0x44;15]);
    assert_eq!(aluminos_libc_v1_Seek(file,0,1,&mut offset),0);assert_eq!(offset,0);
    assert_eq!(aluminos_libc_v1_Read(file,data.as_mut_ptr().cast(),4,&mut length),0);assert_eq!(&data[..4],b"font");assert_eq!(aluminos_libc_v1_Pread(file,data.as_mut_ptr().cast(),20,100,&mut length),0);assert_eq!(length,0);
    assert_eq!(aluminos_libc_v1_Access(c"/res/fonts/a.ttf".as_ptr(),4),0);assert_eq!(aluminos_libc_v1_Faccessat(dir,c"a.ttf".as_ptr(),2,0),13);assert_eq!(aluminos_libc_v1_Faccessat(dir,c"a.ttf".as_ptr(),4,0x200),0);
    let mut rejected=777;assert_eq!(aluminos_libc_v1_Openat(dir,c"a.ttf".as_ptr(),1,0,&mut rejected),13);assert_eq!(rejected,777);
    assert_eq!(aluminos_libc_v1_Chdir(c"/res/fonts".as_ptr()),0);assert_eq!(aluminos_libc_v1_GetCwd(text.as_mut_ptr().cast(),128),0);assert_eq!(CStr::from_ptr(text.as_ptr().cast()).to_bytes(),b"/res/fonts");
    let mut relative=-1;assert_eq!(aluminos_libc_v1_Open(c"b.ttf".as_ptr(),0,0,&mut relative),0);assert_eq!(aluminos_libc_v1_Chdir(c"..".as_ptr()),0);assert_eq!(aluminos_libc_v1_Access(c"fonts.conf".as_ptr(),4),0);
    assert_eq!(aluminos_libc_v1_Fcntl(file,1030,10,&mut rejected),0);assert_eq!(rejected,10);let mut flags=-1;assert_eq!(aluminos_libc_v1_Fcntl(10,1,0,&mut flags),0);assert_eq!(flags,1);assert_eq!(aluminos_libc_v1_Fcntl(10,2,0,&mut flags),0);assert_eq!(aluminos_libc_v1_Fcntl(10,1,0,&mut flags),0);assert_eq!(flags,0);
    assert_eq!(aluminos_libc_v1_Fcntl(file,4,0o2000,&mut flags),0);assert_eq!(aluminos_libc_v1_Fcntl(10,3,0,&mut flags),0);assert_eq!(flags,0o2000);
    flags=811;assert_eq!(aluminos_libc_v1_Fcntl(file,999,0,&mut flags),22);assert_eq!(flags,811);
    let mut pending=-9;assert_eq!(aluminos_libc_v1_Socket(2,1,0,&mut pending),95);assert_eq!(pending,-9);assert_eq!(aluminos_libc_v1_Rename(c"/res/fonts/a.ttf".as_ptr(),c"/res/fonts/c.ttf".as_ptr()),95);assert_eq!(aluminos_libc_v1_Access(c"/res/fonts/a.ttf".as_ptr(),4),0);

    let mut sentinel=[0x55u64;32];
    assert_eq!(aluminos_libc_v1_Accept(0,sentinel.as_mut_ptr().cast(),sentinel.as_mut_ptr().cast(),sentinel.as_mut_ptr().cast(),0),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Bind(0,sentinel.as_mut_ptr().cast(),0),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Connect(0,sentinel.as_mut_ptr().cast(),0),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Chmod(c"/unsupported".as_ptr(),0),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Fchmod(0,0),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Fchownat(0,c"/unsupported".as_ptr(),0,0,0),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Fdatasync(0),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Fsync(0),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Ftruncate(0,0),9);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_GetRlimit(0,sentinel.as_mut_ptr().cast()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_SetRlimit(0,sentinel.as_mut_ptr().cast()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_GetRusage(0,sentinel.as_mut_ptr().cast()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_GetSockopt(0,0,0,sentinel.as_mut_ptr().cast(),sentinel.as_mut_ptr().cast()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_SetSockopt(0,0,0,sentinel.as_mut_ptr().cast(),0),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Ioctl(0,0,sentinel.as_mut_ptr().cast(),sentinel.as_mut_ptr().cast()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Link(c"/unsupported".as_ptr(),c"/unsupported".as_ptr()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Listen(0,0),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Mkdir(c"/unsupported".as_ptr(),0),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_MsgRecv(0,sentinel.as_mut_ptr().cast(),0,sentinel.as_mut_ptr().cast()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_MsgSend(0,sentinel.as_mut_ptr().cast(),0,sentinel.as_mut_ptr().cast()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Peername(0,sentinel.as_mut_ptr().cast(),0,sentinel.as_mut_ptr().cast()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Sockname(0,sentinel.as_mut_ptr().cast(),0,sentinel.as_mut_ptr().cast()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Pipe(sentinel.as_mut_ptr().cast(),0),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Poll(sentinel.as_mut_ptr().cast(),0,0,sentinel.as_mut_ptr().cast()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Ppoll(sentinel.as_mut_ptr().cast(),0,sentinel.as_mut_ptr().cast(),sentinel.as_mut_ptr().cast(),sentinel.as_mut_ptr().cast()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Readlink(c"/unsupported".as_ptr(),sentinel.as_mut_ptr().cast(),0,sentinel.as_mut_ptr().cast()),22);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Recvfrom(0,sentinel.as_mut_ptr().cast(),0,0,sentinel.as_mut_ptr().cast(),sentinel.as_mut_ptr().cast(),sentinel.as_mut_ptr().cast()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Rename(c"/unsupported".as_ptr(),c"/unsupported".as_ptr()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Renameat(-100,c"/unsupported".as_ptr(),-100,c"/unsupported".as_ptr()),95);
    assert_eq!(aluminos_libc_v1_Flock(0,2),95);
    assert_eq!(aluminos_libc_v1_Statvfs(c"/unsupported".as_ptr(),sentinel.as_mut_ptr().cast()),95);
    assert_eq!(aluminos_libc_v1_Fstatvfs(0,sentinel.as_mut_ptr().cast()),95);
    assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Rmdir(c"/unsupported".as_ptr()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Sendto(0,sentinel.as_mut_ptr().cast(),0,0,sentinel.as_mut_ptr().cast(),0,sentinel.as_mut_ptr().cast()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Shutdown(0,0),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Socket(0,0,0,sentinel.as_mut_ptr().cast()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Socketpair(0,0,0,sentinel.as_mut_ptr().cast()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Symlink(c"/unsupported".as_ptr(),c"/unsupported".as_ptr()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Tcgetattr(0,sentinel.as_mut_ptr().cast()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_ThreadSetname(sentinel.as_mut_ptr().cast(),sentinel.as_mut_ptr().cast()),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Unlinkat(0,c"/unsupported".as_ptr(),0),95);assert_eq!(sentinel,[0x55;32]);
    assert_eq!(aluminos_libc_v1_Utimensat(0,c"/unsupported".as_ptr(),sentinel.as_mut_ptr().cast(),0),95);assert_eq!(sentinel,[0x55;32]);
    let mut seconds=0;let mut nanos=1000;assert_eq!(aluminos_libc_v1_Sleep(&mut seconds,&mut nanos),0);assert_eq!((seconds,nanos),(0,0));assert_eq!(model.waits.get(),1);
    let mut ipv4=true;let mut ipv6=true;assert_eq!(aluminos_libc_v1_InetConfigured(&mut ipv4,&mut ipv6),0);assert_eq!((ipv4,ipv6),(false,false));
    // VM calls exercise real FileStore capabilities and production population
    // helpers. Host model checks ownership, not hardware PTE/fault behavior.
    let mut view=0x1234usize as *mut c_void;
    assert_eq!(aluminos_libc_v1_VmMap(ptr::null_mut(),8192,3,0x22,-1,0,&mut view),0);
    assert!(std::slice::from_raw_parts(view.cast::<u8>(),8192).iter().all(|v|*v==0));
    assert_eq!(aluminos_libc_v1_VmUnmap(view,4096),22);
    assert_eq!(aluminos_libc_v1_VmProtect(view,8192,0),95);
    assert_eq!(aluminos_libc_v1_VmProtect(view,8192,5),95);
    assert_eq!(aluminos_libc_v1_VmProtect(view,8192,1),0);
    assert_eq!(aluminos_libc_v1_VmProtect(view,8192,3),0);
    assert_eq!(aluminos_libc_v1_VmUnmap(view,8192),0);
    assert_eq!(aluminos_libc_v1_VmUnmap(view,8192),22);assert_eq!(model.released.get(),1);
    for (size,prot,flags,fd,off,error) in [(0,3,0x22,-1,0,22),(4096,0,0x22,-1,0,95),(4096,7,0x22,-1,0,95),(4096,3,0x32,-1,0,95),(4096,1,2,file,1,22),(8192,1,2,file,0,95),(4096,3,1,file,0,95),(4096,1,2,-1,0,9)]{
        let mut untouched=0x1234usize as *mut c_void;
        assert_eq!(aluminos_libc_v1_VmMap(ptr::null_mut(),size,prot,flags,fd,off,&mut untouched),error);
        assert_eq!(untouched as usize,0x1234);
    }
    assert_eq!(aluminos_libc_v1_VmMap(ptr::null_mut(),10,1,1,file,0,&mut view),0);
    assert_eq!(&std::slice::from_raw_parts(view.cast::<u8>(),4096)[..10],b"font bytes");
    assert!(std::slice::from_raw_parts(view.cast::<u8>().add(10),4086).iter().all(|b|*b==0));
    assert_eq!(aluminos_libc_v1_VmProtect(view,10,3),13);
    assert_eq!(aluminos_libc_v1_VmUnmap(view,10),0);
    assert_eq!(aluminos_libc_v1_VmMap(ptr::null_mut(),10,3,2,file,0,&mut view),0);
    view.cast::<u8>().write(b'X');let mut original=[0u8;10];let mut n=0;
    assert_eq!(aluminos_libc_v1_Pread(file,original.as_mut_ptr().cast(),10,0,&mut n),0);assert_eq!(&original,b"font bytes");
    assert_eq!(aluminos_libc_v1_VmUnmap(view,10),0);
    assert_eq!(aluminos_libc_v1_VmMap(ptr::null_mut(),4096,3,0x22,-1,0,&mut view),0);
    model.park_view.set(view as usize);let timeout=aluminos_libc_native_runtime::abi::Timespec{seconds:0,nanos:1};
    assert_eq!(aluminos_libc_v1_FutexWait(view.cast(),0,&timeout),110);model.park_view.set(0);
    assert_eq!(aluminos_libc_v1_VmUnmap(view,4096),0);
    assert_eq!(aluminos_libc_v1_VmMap(ptr::null_mut(),4096,3,0x22,-1,0,&mut view),0);
    let mut large=ptr::null_mut();let large_bytes=32*1024*1024;
    assert_eq!(aluminos_libc_v1_VmMap(ptr::null_mut(),large_bytes,3,0x22,-1,0,&mut large),0);
    large.cast::<u8>().write(0x57);large.cast::<u8>().add(large_bytes-1).write(0x91);
    assert_eq!(aluminos_libc_v1_VmProtect(large,large_bytes,1),0);
    assert_eq!((large.cast::<u8>().read(),large.cast::<u8>().add(large_bytes-1).read()),(0x57,0x91));
    assert_eq!(aluminos_libc_v1_VmProtect(large,large_bytes,3),0);
    assert_eq!(aluminos_libc_v1_VmUnmap(large,large_bytes),0);
    let mut untouched=0x1234usize as *mut c_void;
    assert_eq!(aluminos_libc_v1_VmMap(ptr::null_mut(),isize::MAX as usize,3,0x22,-1,0,&mut untouched),12);
    assert_eq!(untouched as usize,0x1234);
    model.fail_protect.set(true);let released=model.released.get();
    assert_eq!(aluminos_libc_v1_VmProtect(view,4096,1),5);
    assert_eq!(aluminos_libc_v1_VmUnmap(view,4096),5);assert_eq!(model.released.get(),released);
    assert_eq!(aluminos_libc_v1_Close(file),0);assert_eq!(aluminos_libc_v1_Close(10),0);assert_eq!(aluminos_libc_v1_Close(dir),0);assert_eq!(aluminos_libc_v1_Close(duplicate),0);
}}
