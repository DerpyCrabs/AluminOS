//! Only the libc worker calls Mesa. DerpL owns the graph across ioctl and scene callbacks.
use alloc::{boxed::Box, collections::VecDeque, ffi::CString, sync::Arc, vec::Vec};
use aluminos_linux::{abi::{EINVAL,EIO,ENOTTY,O_CLOEXEC}, derpl_ffi::{fd_io::*,vulkan::*}};
use aluminos_scheduler::{Thread as _, WaitToken};
use core::{ffi::{CStr,c_void}, ptr, sync::atomic::{AtomicBool,AtomicUsize,Ordering}};
use crate::{linux_runtime::{read_user_pod as read, write_user_pod as write, read_user_cstr, notify_io},
    mesa_gpu::PublishedGpuImage, native_application::{active_vulkan_proc,VulkanProc}, native_window::Proc};

pub(crate) const INFO:u64=0x80205601;
pub(crate) const CALL:u64=0xc0805602;
pub(crate) const HAS_PROC:u64=0xc0205603;
pub(crate) const XR:u32=u32::from_le_bytes(*b"XR24");
pub(crate) const AR:u32=u32::from_le_bytes(*b"AR24");
pub(crate) const YUV:u32=u32::from_le_bytes(*b"NV12");
const API:u32=0x00403000;
const BAD_HANDLE:i64=-1000072003;
const NV12:u32=1000156003;
type P=*mut c_void;
type Job=Box<dyn FnOnce(&mut Option<Native>)+Send>;
struct Worker { work:WaitToken, queue:spin::Mutex<VecDeque<Job>>, stop:AtomicBool, thread:AtomicUsize }
static WORKER:spin::Mutex<Option<Arc<Worker>>>=spin::Mutex::new(None);
unsafe extern "C" {
    fn aluminos_libc_thread_create(stack:usize,entry:unsafe extern "C" fn(P)->P,arg:P,out:*mut P)->i32;
    fn pthread_join(thread:P,out:*mut P)->i32;
    fn __real_aluminos_desktop_nvk_backing(image:&PublishedGpuImage)->u64;
    fn __real_aluminos_anv_memory_allocate(owner:P,bytes:u64,pat:u8,handle:*mut u32,actual:*mut u64)->i32;
    fn aluminos_anv_memory_import_read(dst:P,src:P,key:u32,retain:unsafe extern "C" fn(P,P,u64,*mut u64)->i32,handle:*mut u32)->i32;
}
fn wake(t:&WaitToken){if let Ok(home)=crate::browser_smp::homes().current(){let _=home.wake(t,true);}}
fn park(t:&WaitToken,mut pending:impl FnMut()->bool){
    while pending(){let _=crate::browser_smp::homes().current().expect("Vulkan scheduler").wait(t,None,&mut pending);}
}
pub(crate) fn start(){
    if WORKER.lock().is_some() || crate::desktop_window::software_output(){return;}
    let Ok(work)=WaitToken::new() else{return}; let mut slot=WORKER.lock(); if slot.is_some(){return;}
    let w=Arc::new(Worker{work,queue:spin::Mutex::new(VecDeque::new()),stop:AtomicBool::new(false),thread:AtomicUsize::new(0)});
    *slot=Some(w.clone()); drop(slot); let mut thread=ptr::null_mut();
    // SAFETY: the foreground owner keeps the worker alive until join.
    if unsafe{aluminos_libc_thread_create(16<<20,run,ptr::null_mut(),&mut thread)}==0 {
        w.thread.store(thread as usize,Ordering::Release);
    }else{WORKER.lock().take();}
}
pub(crate) fn shutdown(){
    let Some(w)=WORKER.lock().take() else{return}; w.stop.store(true,Ordering::Release); wake(&w.work);
    // SAFETY: taking the slot transfers the sole join right.
    unsafe{pthread_join(w.thread.load(Ordering::Acquire) as P,ptr::null_mut());}
}
extern "C" fn run(_:P)->P{
    let Some(w)=WORKER.lock().clone() else{return ptr::null_mut()}; let mut native=None;
    loop {
        park(&w.work,||!w.stop.load(Ordering::Acquire) && w.queue.lock().is_empty());
        let next=w.queue.lock().pop_front(); if let Some(job)=next{job(&mut native);}else if w.stop.load(Ordering::Acquire){break;}
    }
    ptr::null_mut()
}
fn enqueue(job:Job)->Option<()>{
    let slot=WORKER.lock(); let w=slot.as_ref()?.clone(); w.queue.lock().push_back(job);
    drop(slot); wake(&w.work); Some(())
}
fn execute<T:Send+'static>(job:impl FnOnce(&mut Option<Native>)->T+Send+'static)->Option<T>{
    let done=Arc::new((WaitToken::new().ok()?,spin::Mutex::new(None))); let reply=done.clone();
    enqueue(Box::new(move |d|{let v=job(d); *reply.1.lock()=Some(v); wake(&reply.0);}))?;
    park(&done.0,||done.1.lock().is_none()); done.1.lock().take()
}
fn provider(slot:&mut Option<Native>)->Option<Native>{if slot.is_none(){*slot=Native::probe();} *slot}
pub(crate) fn gpu_ready()->bool{execute(|d|provider(d).is_some()).unwrap_or(false)}
pub(crate) fn start_desktop()->bool{execute(|_|crate::desktop_window::aluminos_desktop_sdl_start(8,0)).unwrap_or_else(||crate::desktop_window::aluminos_desktop_sdl_start(8,0))}
pub(crate) fn stop_desktop(){if execute(|_|crate::desktop_window::aluminos_desktop_sdl_stop()).is_none(){crate::desktop_window::aluminos_desktop_sdl_stop();}}
pub(crate) fn finish_session(){
    execute(|d|{lvk_finish_session(); if let Some(n)=d{n.reap();} if lvk_empty(){*d=None;}});
    *CONTEXT.lock()=None;
}
pub(crate) fn reap_reclaimed(){
    static PENDING:AtomicBool=AtomicBool::new(false);
    if PENDING.swap(true,Ordering::AcqRel){return;}
    let job=|d:&mut Option<Native>|{PENDING.store(false,Ordering::Release); if let Some(n)=d{n.reap();}};
    if enqueue(Box::new(job)).is_none(){PENDING.store(false,Ordering::Release);}
}
fn addr<T>(v:&T)->u64{ptr::from_ref(v) as u64}
fn out<T>(v:&mut T)->u64{ptr::from_mut(v) as u64}
// P denotes a native pointer. Keep signed, floating and wide scalar slots distinct.
macro_rules! arg { (f32,$w:expr)=>{f32::from_bits($w as u32)}; ($t:ident,$w:expr)=>{$w as $t}; }
macro_rules! result { (void,$v:expr)=>{{$v;0}}; ($t:ident,$v:expr)=>{$v as i64}; }
#[allow(non_camel_case_types)] type void=();
fn invoke_sig(abi_sig:u16,raw:Proc,words:&[u64])->i64{
    let Some(raw)=raw else{return -7}; let mut args=words.iter().copied();
    macro_rules! invoke { ($($id:literal($($t:ident),*)->$r:ident;)+)=>{match abi_sig {
        $($id=>{
            // SAFETY: the lookup for this exact name fixes both arity and C signature.
            unsafe{let f:unsafe extern "C" fn($($t),*)->$r=core::mem::transmute(raw);
                result!($r,f($(arg!($t,args.next().unwrap())),*))}
        },)+ _=>-7,
    }}}
    invoke!{
        1(P)->i32; 2(P,P)->i32; 3(P,u32)->i32; 4(P)->void; 5(P,f32)->void; 6(P,f32,f32)->void; 7(P,f32,f32,f32)->void; 8(P,P)->void;
        9(P,P,P)->void; 10(P,P,P,u32,P)->void; 11(P,P,P,u32,u32,P)->void; 12(P,P,u32)->void; 13(P,P,u32,P,u32,P)->void;
        14(P,P,u32,P,u32,u32,P)->void; 15(P,P,u32,P,u32,u32,P,u32)->void; 16(P,P,u32,u32)->void;
        17(P,P,u32,u32,P,u64,u64,u32)->void; 18(P,P,u32,u32,u32,P)->void; 19(P,P,u64)->void; 20(P,P,u64,P,u64,u32,u32)->void;
        21(P,P,u64,u32)->void; 22(P,P,u64,u32,u32)->void; 23(P,P,u64,u64,P)->void; 24(P,P,u64,u64,u32)->void; 25(P,u32)->void;
        26(P,u32,P)->void; 27(P,u32,P,P)->void; 28(P,u32,P,u32)->void; 29(P,u32,P,u32,P)->void; 30(P,u32,P,u32,u32,P)->void;
        31(P,u32,P,u32,u32,P,u32,P)->void; 32(P,u32,P,u32,u32,u32,P,u32,P,u32,P)->void; 33(P,u32,u32)->void; 34(P,u32,u32,P)->void;
        35(P,u32,u32,P,P)->void; 36(P,u32,u32,P,P,P,P)->void; 37(P,u32,u32,u32)->void; 38(P,u32,u32,u32,i32,u32)->void;
        39(P,u32,u32,u32,u32)->void; 40(P,u32,u32,u32,u32,P,u32,P,u32,P)->void; 41(P,u32,u32,u32,u32,u32)->void;
        42(P,u32,u32,u32,u32,u32,u32)->void; 43(P,u64,P,u32)->void; 44(P,P,P)->i32; 45(P,P,P,P)->i32; 46(P,P,P,P,P)->i32;
        47(P,P,P,u64)->i32; 48(P,P,u32)->i32; 49(P,P,u32,P)->i32; 50(P,P,u32,P,P,P)->i32; 51(P,P,u32,P,u32)->i32;
        52(P,P,u32,u32,u64,P,u64,u32)->i32; 53(P,P,u64)->i32; 54(P,P,u64,P,P,P)->i32; 55(P,P,u64,u64)->i32;
        56(P,P,u64,u64,u32,P)->i32; 57(P,u32,i32,P)->i32; 58(P,u32,P)->i32; 59(P,u32,P,P)->i32; 60(P,u32,P,P,P)->i32;
        61(P,u32,P,u32,u64)->i32; 62(P,u32,u64,P,u64)->i32; 63(P,P)->u64; 64(P,P,P,P)->void; 65(P,P,u32,P)->void;
        66(P,u32,u32,u32,P)->void; 67(P,u32,u64,P,P)->void; 68(P,u32,u32,u32,u32,u32,P)->i32; 69(P,u32,P)->u32;
        70(P,u32,u32,u32,u32,u32,P,P)->void;
    }
}
#[derive(Clone,Copy)] #[repr(C)] struct Extension{name:[u8;256],version:u32}
impl Extension {fn bytes(&self)->&[u8]{self.name.split(|&v|v==0).next().unwrap()}}
#[derive(Clone,Copy)] struct Native{get:VulkanProc,backend:u32,flags:u32}
impl Native{
    fn lookup(self,i:u64,d:u64,name:&CStr)->Proc{
        // SAFETY: the worker holds live dispatch objects throughout this lookup.
        unsafe{
            if d!=0 && let Some(raw)=(self.get)(i as P,c"vkGetDeviceProcAddr".as_ptr()){
                let get:VulkanProc=core::mem::transmute(raw);
                if let Some(p)=get(d as P,name.as_ptr()){return Some(p);}
            }
            (self.get)(i as P,name.as_ptr())
        }
    }
    fn call(self,i:u64,d:u64,name:&CStr,w:&[u64])->i64{
        let cmd=lvk_lookup_cmd(name.to_bytes()); if !cmd.found || cmd.arity as usize!=w.len(){return -3;}
        invoke_sig(cmd.abi_sig,self.lookup(i,d,name),w)
    }
    fn device(self,d:u64,name:&CStr,w:&[u64])->i64{self.call(lvk_device(d).instance,d,name,w)}
    fn collect(self){
        loop{
            let a=lvk_collect_next(); let (d,h)=(a.device,a.handle);
            let call=|name,w:&[u64]|self.call(a.instance,d,name,w);
            match a.kind {
                1=>call(c"vkDeviceWaitIdle",&[d]), 2=>call(c"vkDestroyImage",&[d,h,0]),
                3=>call(c"vkDestroySemaphore",&[d,h,0]), 4=>call(c"vkFreeMemory",&[d,h,0]),
                5=>call(c"vkDestroyDevice",&[d,0]), 6=>call(c"vkDestroyInstance",&[h,0]), _=>break,
            };
        }
    }
    fn reap(self){
        loop{let k=lfd_dmabuf_reclaim(); if k==0{break;} lvk_reclaim(k,false);}
        loop{let k=lfd_sync_reclaim(); if k==0{break;} lvk_reclaim(k,true);}
        self.collect();
    }
    fn extensions(self,i:u64,h:u64)->Result<Vec<Extension>,i64>{
        let mut count=0u32; let mut list=Vec::<Extension>::new();
        let query=|n,p|self.call(i,0,c"vkEnumerateDeviceExtensionProperties",&[h,0,n,p]);
        let rc=query(out(&mut count),0); if rc!=0{return Err(rc);} if count>4096{return Err(-1);}
        list.try_reserve(count as usize+lvk_ext_count()).map_err(|_|-1i64)?;
        if count!=0{
            list.resize(count as usize,Extension{name:[0;256],version:0});
            let rc=query(out(&mut count),list.as_mut_ptr() as u64); if rc!=0{return Err(rc);} list.truncate(count as usize);
        }
        for j in 0..lvk_ext_count(){
            let mut e=Extension{name:[0;256],version:1}; lvk_ext_name(j,&mut e.name);
            if !list.iter().any(|a|a.bytes()==e.bytes()){list.push(e);}
        }
        Ok(list)
    }
    fn probe()->Option<Self>{
        let (get,backend)=active_vulkan_proc()?; let mut n=Self{get,backend,flags:1};
        let app=[0u64,0,0,0,0,(API as u64)<<32]; let info=[1u64,0,0,addr(&app),0,0,0,0];
        let (mut i,mut h,mut count)=(0u64,0u64,1u32);
        if n.call(0,0,c"vkCreateInstance",&[addr(&info),0,out(&mut i)])!=0 || i==0{return None;}
        let rc=n.call(i,0,c"vkEnumeratePhysicalDevices",&[i,out(&mut count),out(&mut h)]);
        let list=(rc>=0 && count==1 && h!=0).then(||n.extensions(i,h).ok());
        n.call(i,0,c"vkDestroyInstance",&[i,0]);
        for e in list??{n.flags|=lvk_video_flag(e.bytes());} Some(n)
    }
}
pub(crate) fn control(pid:i32,cmd:u64,arg:u64)->i64{
    if !matches!(cmd,INFO|HAS_PROC|CALL){return ENOTTY;}
    execute(move |d|request(provider(d),pid,cmd,arg).err().unwrap_or(0)).unwrap_or(EIO)
}
fn request(native:Option<Native>,pid:i32,cmd:u64,arg:u64)->Result<(),i64>{
    if cmd==INFO{return write(arg,[1u32,API,226,128,native.map_or(0,|n|n.flags),0,native.map_or(0,|n|n.backend),0]);}
    let n=native.ok_or(EIO)?;
    let (h,p,args,count)=if cmd==HAS_PROC{let [h,p,_,_]=read(arg)?; (h,p,[0;16],0)}
        else{let a=read::<[u64;16]>(arg)?; (a[1],a[0],a,a[15] as u32 as usize)};
    let name=CString::new(read_user_cstr(p,256)?).map_err(|_|EINVAL)?;
    let c=lvk_lookup_cmd(name.as_bytes()); let o=lvk_lookup(pid,h); if o.pid!=pid || o.handle!=h{return Err(EINVAL);}
    if cmd==HAS_PROC{return write(arg+20,u32::from(c.intercepted || n.lookup(o.instance,o.device,&name).is_some()));}
    if !c.found || c.op==33{return write(arg+112,-7i64);}
    let mut w=[0;13]; if count>12 || !lvk_arguments(c,o.scope,h,&args[2..2+count],&mut w){return Err(EINVAL);}
    write(arg+112,n.dispatch(o,c,&name,&mut w[..c.arity as usize])?)
}
type Code=Result<i64,i64>;
fn count(p:u64)->Result<u64,i64>{let n=read::<u32>(p)?; if n>1<<20{Err(EINVAL)}else{Ok(n.into())}}
fn chain(op:u8,mut p:u64)->Result<Vec<(u32,u64,u8)>,i64>{
    let mut list=Vec::new(); while p!=0{
        if list.len()>=128 || list.iter().any(|&(_,a,_)|a==p){return Err(EINVAL);}
        let tag=read(p)?; list.push((tag,p,lvk_node(op,tag))); p=read(p+8)?;
    }
    Ok(list)
}
// Never edit a const input chain. Only the prefix through the last removed node needs copying.
fn prefix(nodes:&[(u32,u64,u8)],next:&mut u64)->Result<Vec<[u64;4]>,i64>{
    let Some(last)=nodes.iter().rposition(|n|n.2!=0) else{return Ok(Vec::new())};
    let mut copies=Vec::with_capacity(last); *next=read(nodes[last].1+8)?;
    for &(tag,p,k) in nodes[..last].iter().rev(){
        if k!=0{continue;}
        let mut node=match lvk_pnext_words(tag){4=>read(p)?,3=>{let [a,b,c]=read(p)?;[a,b,c,0]},_=>return Err(EINVAL)};
        node[1]=*next; copies.push(node); *next=addr(copies.last().unwrap());
    }
    Ok(copies)
}
fn properties(op:u8,root:u64,fmt:u32,call:impl FnOnce()->i64)->Code{
    let nodes=chain(if op==4{34}else{op},read(root+8)?)?; let mut link=root+8; let mut edits=Vec::new();
    for (j,&(_,p,k)) in nodes.iter().enumerate(){
        if k==0{link=p+8;continue;}
        let next=nodes.get(j+1).map_or(0,|n|n.1);
        if let Err(e)=write(link,next){for (l,v) in edits.into_iter().rev(){write(l,v)?;} return Err(e);}
        edits.push((link,p));
    }
    let rc=call(); for (l,v) in edits.into_iter().rev(){write(l,v)?;}
    let mut features=0; if op==3{
        let [a,b]=read::<[u32;2]>(root+16)?; features=u64::from(a|b);
        for &(tag,p,_) in &nodes{if tag==1000360000{let [a,b]=read::<[u64;2]>(p+16)?; features|=a|b;}}
    }
    for (tag,p,k) in nodes{
        if k==0{continue;} match op{
            2=>write(p+16,[1u64<<32,0,0,226,128])?,
            4 if rc==0=>write(p+16,[6u32,512,512])?,
            3=>{
                let dst=read::<u64>(p+24)?; let capacity=read::<u32>(p+16)?;
                if dst!=0 && capacity>0{
                    write(dst,0u64)?; write(dst+8,if fmt==NV12{2u32}else{1})?;
                    if tag==1000158000{write(dst+12,features as u32)?;}else{write(dst+16,features)?;}
                }
                write(p+16,u32::from(dst==0 || capacity!=0))?;
            }
            _=>{}
        }
    }
    Ok(rc)
}
fn buffer(pid:i32,number:i32)->LvkFile{
    let mut info=[0;3]; lfd_dmabuf_info(pid,number,&mut info); lvk_buffer(info[0])
}
impl Native{
    fn dispatch(self,o:LvkObject,c:LvkCmdInfo,name:&CStr,w:&mut [u64])->Code{
        let (op,h,pid)=(c.op,w[0],o.pid);
        let invoke=|args:&[u64]|invoke_sig(c.abi_sig,self.lookup(o.instance,o.device,name),args);
        let track=|p,pool|if lvk_track(o,op,read(p)?,pool){Ok(())}else{Err(EIO)};
        let capacity=match op{20|21 if w[2]!=0=>count(w[1])? * if op==21{32}else{1},24=>count(w[1]+28)?,_=>1};
        if op!=0 && !lvk_reserve(op,capacity as usize){return Ok(-1);}
        match op{
            1 if w[1]==0=>{
                let list=match self.extensions(o.instance,h){Ok(l)=>l,Err(e)=>return Ok(e)};
                if w[3]==0{write(w[2],list.len() as u32)?; return Ok(0);}
                let n=list.len().min(read::<u32>(w[2])? as usize);
                for (i,&e) in list[..n].iter().enumerate(){write(w[3]+(i*size_of::<Extension>()) as u64,e)?;}
                write(w[2],n as u32)?; return Ok(if n<list.len(){5}else{0});
            }
            2|3=>return properties(op,w[if op==2{1}else{2}],w[1] as u32,||invoke(w)),
            5|7=>{
                let hnd=read(w[1]+16)?; let mut meta=[0;8]; let sync=op==7;
                let f=if sync{lvk_sync_export(h,hnd)}else{lvk_dmabuf_export(h,hnd,&mut meta)}; if f.error!=0{return Ok(f.error);}
                if f.queue!=0 && self.device(h,c"vkQueueWaitIdle",&[f.queue])!=0{lvk_reclaim(f.serial,true);return Ok(-4);}
                let number=if sync{lfd_sync_create(pid,O_CLOEXEC,f.serial)}else{lfd_dmabuf_create(pid,O_CLOEXEC,f.serial,f.size,&meta)};
                if number<0{lvk_reclaim(f.serial,sync);return Ok(-1);}
                if f.queue!=0{lfd_sync_signal(f.serial,true);}
                if let Err(e)=write(w[2],number as i32){lfd_close(pid,number as i32);self.reap();return Err(e);}
                return Ok(0);
            }
            6=>{
                let f=buffer(pid,w[2] as i32); if f.memory==0{return Ok(BAD_HANDLE);}
                write(w[3]+16,1u32.checked_shl(lvk_memory(f.memory).index).unwrap_or(0))?; return Ok(0);
            }
            8=>{
                let sem=read::<u64>(w[1]+16)?; let number=read::<i32>(w[1]+32)?; let mut info=[0;3];
                if number!=-1 && lfd_sync_info(pid,number,&mut info)!=0{return Ok(BAD_HANDLE);}
                let q=lvk_sync_import(h,sem,info[0],number==-1 || info[2]!=0); if q==0{return Ok(BAD_HANDLE);}
                let submit=[4u64,0,0,0,0,0,0,1,addr(&sem)]; let rc=self.device(h,c"vkQueueSubmit",&[q,1,addr(&submit),0]);
                if rc==0{self.signals(h,q,lvk_submit(q,sem,true)); if number>=0{lfd_close(pid,number);self.reap();}}
                return Ok(rc);
            }
            9=>{let im=lvk_image(w[1]); if im.device!=h || !im.is_linear{return Ok(-11);} write(w[2]+16,0u64)?;return Ok(0);}
            10=>{
                let mut info=read::<[u64;9]>(w[1])?; let mut names=Vec::new(); if info[6] as u32>4096{return Err(EINVAL);}
                for i in 0..info[6] as u32{
                    let p=read(info[7]+u64::from(i)*8)?;
                    if !lvk_ext_is_synthetic(read_user_cstr(p,256)?.as_bytes()){names.push(p);}
                }
                info[6]=names.len() as u64; info[7]=if names.is_empty(){0}else{names.as_ptr() as u64};
                w[1]=addr(&info); let rc=invoke(w); if rc==0{track(w[3],0)?;} return Ok(rc);
            }
            4|11..=13=>{
                let mut info=[0u64;11]; let n=match op{4=>5,11=>11,12=>4,_=>3};
                for (j,v) in info[..n].iter_mut().enumerate(){*v=read(w[1]+j as u64*8)?;}
                let nodes=chain(op,info[1])?; for &(_,p,k) in &nodes{
                    match k{
                        2 if read::<u64>(p+16)?!=0=>return Ok(-11),
                        3=>{let n=read::<u32>(p+16)?;let list=read::<u64>(p+24)?;
                            if n>4096 || !(0..n).any(|i|read::<u64>(list+u64::from(i)*8)==Ok(0)){return Ok(-11);}}
                        4=>{
                            let number=read(p+20)?; let m=lvk_dmabuf_import(h,buffer(pid,number).serial,info[2],info[3] as u32);
                            if m==0{return Ok(BAD_HANDLE);}
                            if let Err(e)=write(w[3],m){lvk_destroy(14,h,m);return Err(e);}
                            lfd_close(pid,number); self.reap(); return Ok(0);
                        }
                        _=>{}
                    }
                }
                let _copies=prefix(&nodes,&mut info[1])?; lvk_normalize(op,&mut info); w[1]=addr(&info);
                if op==4{return properties(op,w[2],0,||invoke(w));}
                let (rc,b)=if self.backend==3 && nodes.iter().any(|n|n.2==5){with_backing(info[2],LvkBacking::default(),||invoke(w))}else{(invoke(w),LvkBacking::default())};
                if rc==0 && !lvk_created(h,op,read(w[3])?,&info,b){return Ok(-1);}
                return Ok(rc);
            }
            14..=18=>{lvk_destroy(op,h,w[1]);self.collect();return Ok(0);}
            _=>{}
        }
        let rc=invoke(w); if rc!=0 && rc!=5{return Ok(rc);}
        match op{
            19=>track(w[2],0)?,
            20|21 if w[2]!=0=>for i in 0..count(w[1])?{
                let (base,n)=if op==21{let p=w[2]+i*288;(p+24,count(p+16)?.min(32))}else{(w[2]+i*8,1)};
                for j in 0..n{track(base+j*8,0)?;}
            }
            22|23=>{let p=*w.last().unwrap(); if read::<u64>(p)?!=0{track(p,0)?;}}
            24=>for i in 0..capacity{track(w[2]+i*8,read(w[1]+16)?)?;},
            25=>for i in 0..w[2]{lvk_drop_command(h,w[1],read(w[3]+i*8)?);},
            26=>lvk_drop_command(h,w[1],0),
            27=>self.bind(h,[w[1],w[2],w[3]]),
            28=>for i in 0..w[1]{self.bind(h,read(w[2]+i*40+16)?);},
            29=>lvk_map(w[1],read(w[5])?,w[2],w[3]),30=>lvk_map(w[1],0,0,0),
            31|32=>{
                let mut ready=false; let stride=if op==32{64}else{72}; let result=(||{
                for i in 0..w[1]{
                    let p=w[2]+i*stride;
                    for (at,signal) in [(if op==32{20}else{16},false),(stride-16,true)]{
                        let list=read::<u64>(p+if at==20{24}else{at+8})?;
                        for j in 0..count(p+at)?{ready|=lvk_submit(h,read(list+if op==32{48*j+16}else{8*j})?,signal);}
                    }
                }
                Ok::<(),i64>(())})(); self.signals(o.device,h,ready); result?;
            }
            _=>{}
        }
        Ok(rc)
    }
    fn signals(self,d:u64,q:u64,ready:bool){
        if !ready{return;} let ok=self.device(d,c"vkQueueWaitIdle",&[q])==0;
        loop{let key=lvk_signal_next();if key==0{break;} if ok{lfd_sync_signal(key,true);}}
        if ok{notify_io();}
    }
    fn bind(self,d:u64,[image,mem,offset]:[u64;3]){
        let im=lvk_image(image); let mut layout=[0u64;5]; let sub=[if im.format==NV12{16u32}else{1},0,0];
        if im.is_linear{self.device(d,c"vkGetImageSubresourceLayout",&[d,image,addr(&sub),out(&mut layout)]);}
        lvk_bind(d,image,mem,offset,&layout);
    }
}
// The scene borrows a nonzero serial as an opaque cookie, never a kernel address.
extern "C" fn ready(_:P)->i32{0}
extern "C" fn release(owner:P){
    let f=lvk_pub_unpin(owner as u64);
    if f.client!=0{aluminos_desktop::wayland_ffi::wls_present(f.client,f.ticket,f.time);notify_io();}
    if f.serial!=0{enqueue(Box::new(|d|if let Some(n)=d{n.collect();}));}
}
pub(crate) fn attach_ticket(image:&mut PublishedGpuImage,client:u64,ticket:u64,time:u32){
    lvk_ticket(image.owner as u64,client,ticket,time);
}
pub(crate) fn discard(image:PublishedGpuImage){release(image.owner);}
pub(crate) fn dmabuf_publish_image(key:u64,width:u32,height:u32,format:u32)->Option<PublishedGpuImage>{
    let (serial,image,format)=execute(move |d|{
        let n=(*d)?; let f=lvk_pub_pin(key,width,height,format); if f.serial==0{return None;}
        let im=lvk_image(f.image);
        let image=if n.device(im.device,c"vkDeviceWaitIdle",&[im.device])!=0{None}
            else if n.backend==3{alias(n,f.serial,im,lvk_memory(f.memory).backing)}else{Some(f.image)};
        if image.is_none(){lvk_pub_unpin(f.serial);n.collect();}
        Some((f.serial,image?,im.format))
    })??;
    Some(PublishedGpuImage{image,format,width,height,owner:serial as P,poll_ready:ready,release})
}
#[unsafe(no_mangle)]
extern "C" fn __wrap_aluminos_desktop_nvk_backing(image:&PublishedGpuImage)->u64{
    if core::ptr::fn_addr_eq(image.release,release as extern "C" fn(P)) && core::ptr::fn_addr_eq(image.poll_ready,ready as extern "C" fn(P)->i32){
        return lvk_nvk_backing(image.owner as u64,image.image);
    }
    // SAFETY: NVK holds the native window reference for the entire lookup.
    unsafe{__real_aluminos_desktop_nvk_backing(image)}
}
fn plane([key,offset,stride]:[u64;3],row:u64,height:u32,yuv:bool)->Option<Vec<u8>>{
    execute(move |d|{
        let n=(*d)?; let m=lvk_plane(key,offset,stride,row,height,yuv); let dev=m.device;
        if dev==0 || n.device(dev,c"vkDeviceWaitIdle",&[dev])!=0{return None;}
        let len=row as usize*height as usize; let mut bytes=Vec::new(); bytes.try_reserve_exact(len).ok()?; bytes.resize(len,0u8);
        let mut base=m.mapped;
        if base==0 && (n.device(dev,c"vkMapMemory",&[dev,m.handle,0,u64::MAX,0,out(&mut base)])!=0 || base==0){return None;}
        for (i,line) in bytes.chunks_exact_mut(row as usize).enumerate(){
            // SAFETY: lvk_plane checked the final row against the worker's live map.
            let p=base+(offset-m.start)+i as u64*stride;
            unsafe{ptr::copy_nonoverlapping(p as *const u8,line.as_mut_ptr(),line.len());}
        }
        if m.mapped==0{n.device(dev,c"vkUnmapMemory",&[dev,m.handle]);}
        if !yuv{lvk_bgra(lvk_image(m.image).format,&mut bytes);} Some(bytes)
    })?
}
pub(crate) fn dmabuf_read_pixels(key:u64,w:u32,h:u32,stride:u64,offset:u64,dst:&mut [u8])->bool{
    let Some(b)=plane([key,offset,stride],u64::from(w)*4,h,false) else{return false};
    if dst.len()!=b.len(){return false;} dst.copy_from_slice(&b);true
}
pub(crate) fn read_nv12(y:[u64;3],uv:[u64;3],w:u32,h:u32,dst:&mut [u8])->bool{
    let pitch=u64::from(w.div_ceil(2))*2; let Some(y)=plane(y,w.into(),h,true) else{return false};
    plane(uv,pitch,h.div_ceil(2),true).is_some_and(|uv|lvk_nv12_to_bgra(&y,&uv,w,h,w,pitch as u32,dst))
}
static CONTEXT: spin::Mutex<Option<(u64,u64)>>=spin::Mutex::new(None);
pub(crate) fn observe_desktop(){
    if WORKER.lock().is_none() || CONTEXT.lock().is_some() || !matches!(active_vulkan_proc(),Some((_,3))){return;}
    let mut context=[0u64;10];
    // SAFETY: the compositor fills ten aligned words. Only borrowed handles escape.
    if unsafe {crate::browser_owner::aluminos_gpu_v1_context(context.as_mut_ptr().cast())}!=0 {
        *CONTEXT.lock()=Some((context[0],context[2]));
    }
}

fn task()->u64{crate::smp_runtime::homes().current().map_or(0,|h|h.current_id().get())}
fn with_backing(size:u64,source:LvkBacking,call:impl FnOnce()->i64)->(i64,LvkBacking){
    lvk_capture_begin(task(),size,source); (call(),lvk_capture_end())
}
#[unsafe(no_mangle)]
extern "C" fn __wrap_aluminos_anv_memory_allocate(owner:P,bytes:u64,pat:u8,handle:*mut u32,actual:*mut u64)->i32{
    let id=task(); let src=lvk_capture_source(id,bytes);
    // SAFETY: ANV supplies both outputs. The frame holds the source through alias destruction.
    unsafe{
        let rc=if src.owner==0{__real_aluminos_anv_memory_allocate(owner,bytes,pat,handle,actual)}else{
            if src.owner==usize::MAX || pat!=0 || handle.is_null() || actual.is_null(){return 1;}
            let rc=aluminos_anv_memory_import_read(owner,src.owner as P,src.handle,crate::intel_memory::owner::retain_client_buffer,handle);
            if rc==0{actual.write(src.size);} rc
        };
        if rc==0{lvk_capture_record(id,bytes,LvkBacking{owner:owner as usize,handle:*handle,size:*actual});}
        rc
    }
}
fn alias(native:Native,key:u64,im:LvkImage,src:LvkBacking)->Option<u64>{
    if src.owner==0{return None;}
    let (i,d)=(*CONTEXT.lock())?; let call=|name,args:&[u64]|native.call(i,d,name,args);
    let info=[14u64,0,1<<32,u64::from(im.format)|(u64::from(im.width)<<32),u64::from(im.height)|(1<<32),1|(1<<32),1|(1<<32),4,0,0,0];
    let (mut image,mut mem,mut req,mut layout)=(0u64,0u64,[0u64;3],[0u64;5]);
    if call(c"vkCreateImage",&[d,addr(&info),0,out(&mut image)])!=0{return None;}
    lvk_alias(key,i,d,image,0);
    if call(c"vkGetImageMemoryRequirements",&[d,image,out(&mut req)])!=0 || req[0]>src.size || req[2]&1==0 ||
        call(c"vkGetImageSubresourceLayout",&[d,image,addr(&[1u32,0,0]),out(&mut layout)])!=0 ||
        layout[0]!=0 || layout[2]!=im.stride{return None;}
    let (rc,b)=with_backing(src.size,src,||call(c"vkAllocateMemory",&[d,addr(&[5u64,0,src.size,0]),0,out(&mut mem)]));
    if rc!=0{return None;} lvk_alias(key,i,d,image,mem);
    (b.owner!=0 && call(c"vkBindImageMemory",&[d,image,mem,0])==0).then_some(image)
}
