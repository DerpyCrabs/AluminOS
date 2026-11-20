//! Real ext4 qualification through libc's descriptor/cursor machinery.
//! This scoped adapter exposes mount-backed path and owned-file I/O; it is not an application
//! mount or a replacement for the production platform/memory backend.
use crate::{acpi_host::BootstrapHost, ext4_channel::Mask, ext4_native::{File, Directory, Mount}};
use aluminos_native_services::{self as n, NativeServices};
use core::{ptr::NonNull, sync::atomic::AtomicI32};

enum NoPages {}
// SAFETY: uninhabited type; the adapter never allocates or fabricates a page lease.
unsafe impl n::PageLease for NoPages {
    fn base(&self)->NonNull<u8>{match *self{}}
    fn bytes(&self)->usize{match *self{}}
}
struct Probe<'c,'h>{host:&'h BootstrapHost,now:n::Timestamp,cpu:usize,component:n::ComponentId,task:n::TaskId,mount:Mount<'c,'h>}
// SAFETY: constructed and used only by the sole foreground qualification task.
// Authentic host masks protect allocator access; file methods use the already
// qualified channel, pin owners through waits, and never retain table locks.
// Memory and futex capabilities remain unsupported; path calls use the real
// mount policy and serialized filesystem owner.
// This scoped probe is never published to IRQs, other CPUs or foreign code.
unsafe impl<'c,'h:'c> NativeServices for Probe<'c,'h>{
    type Mask<'a>=Mask<'a> where Self:'a;
    fn mask(&self)->Mask<'_>{Mask::new(self.host)}
    fn is_current_context(&self)->bool{crate::arch::runtime::current_cpu_index()==Some(self.cpu)}
    type Pages=NoPages;
    type Reservation=n::NoReservation;
    type Mapping=n::UnavailableMapping;
    type OwnedFile=File<'c,'h>;
    type Directory=Directory<'h>;
    fn allocate_pages(&self,_:usize)->n::Result<NoPages>{Err(n::Error::Unsupported)}
    fn map_zeroed(&self,_:usize,_:n::MappingAccess)->n::Result<Self::Mapping>{Err(n::Error::Unsupported)}
    fn map_file(&self,_:&Self::OwnedFile,_:u64,_:usize,_:n::MappingAccess,_:n::FileView)->n::Result<Self::Mapping>{Err(n::Error::Unsupported)}
    fn protect_mapping(&self,m:&mut Self::Mapping,_:n::MappingAccess)->n::Result<()>{match *m{}}
    fn release_mapping(&self,m:Self::Mapping)->n::Result<()>{match m{}}
    fn open(&self,path:&[u8],options:n::OpenOptions)->n::Result<Self::OwnedFile>{
        self.mount.open(core::str::from_utf8(path).map_err(|_|n::Error::Invalid)?,options,self.now)
    }
    fn relative_open(&self,directory:&Self::OwnedFile,path:&[u8],options:n::OpenOptions)->n::Result<Self::OwnedFile>{
        self.mount.open_relative(directory,core::str::from_utf8(path).map_err(|_|n::Error::Invalid)?,options,self.now)
    }
    fn create_directory(&self,path:&[u8],permissions:n::CreationPermissions)->n::Result<()>{self.mount.create_directory(core::str::from_utf8(path).map_err(|_|n::Error::Invalid)?,permissions,self.now)}
    fn relative_create_directory(&self,parent:&Self::OwnedFile,path:&[u8],permissions:n::CreationPermissions)->n::Result<()>{self.mount.relative_create_directory(parent,core::str::from_utf8(path).map_err(|_|n::Error::Invalid)?,permissions,self.now)}
    fn remove(&self,path:&[u8],directory:bool)->n::Result<()>{self.mount.remove(core::str::from_utf8(path).map_err(|_|n::Error::Invalid)?,directory,self.now)}
    fn relative_remove(&self,parent:&Self::OwnedFile,path:&[u8],directory:bool)->n::Result<()>{self.mount.relative_remove(parent,core::str::from_utf8(path).map_err(|_|n::Error::Invalid)?,directory,self.now)}
    fn snapshot_directory(&self,file:&Self::OwnedFile)->n::Result<Self::Directory>{file.snapshot_directory()}
    fn read_at(&self,file:&Self::OwnedFile,offset:u64,out:&mut[u8])->n::Result<usize>{file.read_at(offset,out)}
    fn write(&self,file:&Self::OwnedFile,at:n::WritePosition,data:&[u8])->n::Result<n::WriteResult>{file.write(at,data,self.now)}
    fn truncate_file(&self,file:&Self::OwnedFile,size:u64)->n::Result<()>{file.truncate(size,self.now)}
    fn sync_file(&self,file:&Self::OwnedFile,data_only:bool)->n::Result<()>{file.sync(data_only)}
    fn metadata(&self,file:&Self::OwnedFile)->n::Result<n::Metadata>{file.metadata()}
    fn path_metadata(&self,path:&[u8],follow:bool)->n::Result<n::Metadata>{self.mount.path_metadata(core::str::from_utf8(path).map_err(|_|n::Error::Invalid)?,follow)}
    fn relative_metadata(&self,parent:&Self::OwnedFile,path:&[u8],follow:bool)->n::Result<n::Metadata>{self.mount.relative_metadata(parent,core::str::from_utf8(path).map_err(|_|n::Error::Invalid)?,follow)}
    fn file_path(&self,_:&Self::OwnedFile,_:&mut[u8])->n::Result<usize>{Err(n::Error::Unsupported)}
    fn is_terminal(&self,_:&Self::OwnedFile)->n::Result<bool>{Ok(false)}
    fn clock(&self,_:n::Clock)->n::Result<n::Timestamp>{Err(n::Error::Unsupported)}
    fn entropy(&self,_:&mut[u8])->n::Result<()>{Err(n::Error::Unsupported)}
    fn component_id(&self)->n::ComponentId{self.component}
    fn task_id(&self)->n::TaskId{self.task}
    fn task_name(&self,_:n::TaskId,_:&mut[u8])->n::Result<usize>{Err(n::Error::Unsupported)}
    fn diagnostic(&self,_:&[u8]){self.fatal()}
    fn fatal(&self)->!{crate::component_runtime::fatal("ext4 libc probe")}
    fn compare_park(&self,_:&AtomicI32,_:i32,_:Option<n::Duration>)->n::Result<()>{Err(n::Error::Unsupported)}
    fn wake(&self,_:&AtomicI32,_:n::Wake)->n::Result<usize>{Err(n::Error::Unsupported)}
    fn yield_now(&self){self.fatal()}
    fn exit_task(&self)->!{self.fatal()}
}

struct Table<'c,'h:'c> { host:&'h BootstrapHost, fds:Option<aluminos_libc_native_runtime::descriptors::Descriptors<File<'c,'h>,8,Directory<'h>>> }
impl Drop for Table<'_,'_> {fn drop(&mut self){let _mask=Mask::new(self.host);drop(self.fds.take());}}

fn qualify_paths<'c,'h:'c>(backend:&Probe<'c,'h>,fds:&mut aluminos_libc_native_runtime::descriptors::Descriptors<File<'c,'h>,8,Directory<'h>>)->n::Result<()>{
    use aluminos_libc_native_runtime::descriptors::SeekFrom;
    let options=n::OpenOptions{access:n::Access::ReadWrite,create:true,exclusive:true,truncate:false,directory:false,follow_links:true,permissions:n::Permissions{read:true,write:true,execute:false}.into()};
    // The table is private to this task. Confirm capacity before namespace
    // mutation; calls wait without holding an allocator mask or table lock.
    let parent={let _mask=backend.mask();if fds.next_fd(6)?!=6{return Err(n::Error::HandleLimit)}fds.pin(4)?};
    let result=(||{
        let permissions=n::Permissions{read:true,write:true,execute:true};
        backend.create_directory(b"/native/libc-directory",permissions.into())?;
        if backend.relative_create_directory(&parent,b"libc-directory",permissions.into())!=Err(n::Error::AlreadyExists){return Err(n::Error::Io)}
        backend.relative_create_directory(&parent,b"libc-directory/nested",permissions.into())?;
        let stat=backend.path_metadata(b"/native/libc-directory/nested",true)?;
        if stat.kind!=n::FileKind::Directory||stat.stored.ok_or(n::Error::Io)?.mode!=0o700{return Err(n::Error::Io)}
        if backend.remove(b"/native/libc-directory",true)!=Err(n::Error::DirectoryNotEmpty){return Err(n::Error::Io)}
        backend.relative_remove(&parent,b"libc-directory/nested",true)?;
        backend.remove(b"/native/libc-directory",true)?;
        let target=backend.path_metadata(b"/native/soft",true)?;
        let link=backend.relative_metadata(&parent,b"soft",false)?;
        let relative=backend.relative_metadata(&parent,b"soft",true)?;
        if target.kind!=n::FileKind::Regular||link.kind!=n::FileKind::Symlink||target.object!=relative.object||target.storage!=relative.storage||target.object==link.object{return Err(n::Error::Io)}
        if !matches!(backend.path_metadata(b"/native/stat-missing",true),Err(n::Error::Missing)){return Err(n::Error::Io)}
        let created=backend.relative_open(&parent,b"libc-created",options)?;
        {let _mask=backend.mask();fds.adopt(6,created,options.access)?;}
        let io={let _mask=backend.mask();fds.prepare_io(6)?};
        let result=(||{
            if io.write(backend,b"descriptor")?!=10{return Err(n::Error::Io)}
            if !matches!(backend.relative_open(&parent,b"libc-created",options),Err(n::Error::AlreadyExists)){return Err(n::Error::Io)}
            io.seek(backend,0,SeekFrom::Start)?;
            let mut bytes=[0;10];if io.read(backend,&mut bytes)?!=10||&bytes!=b"descriptor"{return Err(n::Error::Io)}
            Ok(())
        })();
        {let _mask=backend.mask();drop(io);fds.close(6,|file|backend.descriptor_closed(file))?;}result?;
        let reopened=backend.open(b"/native/libc-created",n::OpenOptions{access:n::Access::Read,exclusive:false,..options})?;
        {let _mask=backend.mask();fds.adopt(6,reopened,n::Access::Read)?;}
        let io={let _mask=backend.mask();fds.prepare_io(6)?};
        let result=(||{
            let mut bytes=[0;10];if io.read(backend,&mut bytes)?!=10||&bytes!=b"descriptor"{return Err(n::Error::Io)}
            if io.write(backend,b"X")!=Err(n::Error::BadHandle){return Err(n::Error::Io)}
            backend.relative_remove(&parent,b"libc-created",false)?;
            if !matches!(backend.path_metadata(b"/native/libc-created",true),Err(n::Error::Missing)){return Err(n::Error::Io)}
            io.seek(backend,0,SeekFrom::Start)?;
            if io.read(backend,&mut bytes)?!=10||&bytes!=b"descriptor"{return Err(n::Error::Io)}
            Ok(())
        })();
        {let _mask=backend.mask();drop(io);fds.close(6,|file|backend.descriptor_closed(file))?;}result?;
        if backend.remove(b"/native/libc-created",false)!=Err(n::Error::Missing){return Err(n::Error::Io)}
        if !matches!(backend.relative_open(&parent,b"libc-created",n::OpenOptions{create:false,..options}),Err(n::Error::Missing)){return Err(n::Error::Io)}
        Ok(())
    })();
    {let _mask=backend.mask();drop(parent);}result
}

pub fn qualify<'c,'h:'c>(host:&'h BootstrapHost,mount:Mount<'c,'h>,now:n::Timestamp)->n::Result<()> {
    use aluminos_libc_native_runtime::descriptors::{Descriptors,SeekFrom};
    let backend=Probe{host,now,cpu:crate::arch::runtime::current_cpu_index().ok_or(n::Error::Denied)?,component:n::ComponentId::assigned(1)?,task:n::TaskId::assigned(1)?,mount};
    let options=n::OpenOptions{access:n::Access::ReadWrite,create:false,exclusive:false,truncate:false,directory:false,follow_links:true,permissions:n::Permissions{read:false,write:false,execute:false}.into()};
    let file=backend.open(b"/native/soft",options)?;
    let directory=backend.open(b"/native",n::OpenOptions{access:n::Access::Read,directory:true,..options})?;
    // One client owns this local table; each operation pins under the mask and
    // performs real disk I/O after releasing it, like Runtime::file_io.
    let mut table=Table{host,fds:Some(Descriptors::default())};
    let fds=table.fds.as_mut().ok_or(n::Error::Io)?;
    {let _mask=backend.mask();fds.adopt(3,file,n::Access::ReadWrite)?;fds.adopt(4,directory,n::Access::Read)?;fds.duplicate(3,5,false)?;}
    qualify_paths(&backend,fds)?;
    let io={let _mask=backend.mask();fds.prepare_io(3)?};
    let result=(||{
        let mut first=[0;2];if io.read(&backend,&mut first)?!=2||first!=[3,20]{return Err(n::Error::Io)}
        // dup shares a cursor. A positional read must not advance it.
        let (alias,positional)={let _mask=backend.mask();(fds.prepare_io(5)?,fds.prepare_pread(3,0,2)?)};
        let result=(||{
            let mut bytes=[0;2];if alias.read(&backend,&mut bytes)?!=2||bytes!=[37,54]{return Err(n::Error::Io)}
            if positional.read(&backend,&mut bytes)?!=2||bytes!=first{return Err(n::Error::Io)}
            if alias.seek(&backend,0,SeekFrom::Current)?!=4{return Err(n::Error::Io)}
            alias.seek(&backend,0,SeekFrom::Start)?;
            if alias.write(&backend,b"IO")?!=2{return Err(n::Error::Io)}
            alias.seek(&backend,0,SeekFrom::Start)?;
            if alias.read(&backend,&mut bytes)?!=2||&bytes!=b"IO"{return Err(n::Error::Io)}
            alias.seek(&backend,0,SeekFrom::Start)?;alias.write(&backend,&first)?;
            Ok(())
        })();
        {let _mask=backend.mask();drop(alias);drop(positional);}result?;
        // Exercise growth through the real shared cursor, including O_APPEND.
        // Keep the fixture intact for the independent host content/fsck oracle.
        let file={let _mask=backend.mask();fds.pin(3)?};
        let result=(||{
            let length=backend.metadata(&file)?.length;
            if length!=4096{return Err(n::Error::Io)}
            io.seek(&backend,-2,SeekFrom::End)?;
            let mut tail=[0;2];if io.read(&backend,&mut tail)?!=2{return Err(n::Error::Io)}
            io.seek(&backend,-2,SeekFrom::End)?;
            if io.write(&backend,b"EXT4")?!=4||io.seek(&backend,0,SeekFrom::Current)?!=length+2{return Err(n::Error::Io)}
            if backend.metadata(&file)?.length!=length+2{return Err(n::Error::Io)}
            {let _mask=backend.mask();fds.set_flags(5,0o2000)?;}
            let append={let _mask=backend.mask();fds.prepare_io(3)?};
            let result=(||{
                // Shared O_APPEND ignores the current cursor but publishes the
                // committed end position back to every duplicate description.
                append.seek(&backend,0,SeekFrom::Start)?;
                if append.write(&backend,b"tail")?!=4{return Err(n::Error::Io)}
                if io.seek(&backend,0,SeekFrom::Current)?!=length+6{return Err(n::Error::Io)}
                backend.sync_file(&file,true)?;
                io.seek(&backend,length as i64-2,SeekFrom::Start)?;
                let mut bytes=[0;8];if io.read(&backend,&mut bytes)?!=8||&bytes!=b"EXT4tail"{return Err(n::Error::Io)}
                Ok(())
            })();
            {let _mask=backend.mask();drop(append);fds.set_flags(3,0)?;}result?;
            // A seek beyond EOF creates a zero gap and publishes its actual end.
            io.seek(&backend,1,SeekFrom::End)?;
            if io.write(&backend,b"x")?!=1||io.seek(&backend,0,SeekFrom::Current)?!=length+8{return Err(n::Error::Io)}
            if backend.metadata(&file)?.length!=length+8{return Err(n::Error::Io)}
            io.seek(&backend,length as i64+6,SeekFrom::Start)?;
            let mut gap=[0xff;2];if io.read(&backend,&mut gap)?!=2||gap!=[0,b'x']{return Err(n::Error::Io)}
            backend.truncate_file(&file,length)?;
            if io.seek(&backend,0,SeekFrom::Current)?!=length+8{return Err(n::Error::Io)}
            let mut byte=[0;1];if io.read(&backend,&mut byte)?!=0{return Err(n::Error::Io)}
            io.seek(&backend,length as i64-2,SeekFrom::Start)?;
            if io.write(&backend,&tail)?!=2{return Err(n::Error::Io)}
            backend.sync_file(&file,false)?;
            let before=backend.metadata(&file)?;
            if before.length!=length{return Err(n::Error::Io)}
            backend.truncate_file(&file,length+9000)?;
            let extended=backend.metadata(&file)?;
            if extended.length!=length+9000||extended.stored.ok_or(n::Error::Io)?.allocated_sectors!=before.stored.ok_or(n::Error::Io)?.allocated_sectors{return Err(n::Error::Io)}
            if io.seek(&backend,0,SeekFrom::Current)?!=length{return Err(n::Error::Io)}
            let mut zeros=[0xff;512];
            if io.read(&backend,&mut zeros)?!=512||zeros!=[0;512]{return Err(n::Error::Io)}
            if io.write(&backend,b"hole")?!=4||io.seek(&backend,0,SeekFrom::Current)?!=length+516{return Err(n::Error::Io)}
            if backend.metadata(&file)?.length!=length+9000{return Err(n::Error::Io)}
            io.seek(&backend,length as i64+510,SeekFrom::Start)?;
            let mut around=[0xff;8];
            if io.read(&backend,&mut around)?!=8||around!=[0,0,b'h',b'o',b'l',b'e',0,0]{return Err(n::Error::Io)}
            // Initialize a later block, then cross data -> hole -> data.
            io.seek(&backend,length as i64+8500,SeekFrom::Start)?;
            if io.write(&backend,b"tail")?!=4{return Err(n::Error::Io)}
            io.seek(&backend,length as i64+500,SeekFrom::Start)?;
            let mixed=[b'M';8100];if io.write(&backend,&mixed)?!=mixed.len(){return Err(n::Error::Io)}
            io.seek(&backend,length as i64+500,SeekFrom::Start)?;
            let mut actual=[0;8100];if io.read(&backend,&mut actual)?!=actual.len()||actual!=mixed{return Err(n::Error::Io)}
            backend.sync_file(&file,true)?;
            backend.truncate_file(&file,length)?;
            backend.sync_file(&file,false)?;
            Ok(())
        })();
        {let _mask=backend.mask();drop(file);}result?;
        // A pinned description remains usable after every descriptor closes.
        {let _mask=backend.mask();fds.close(3,|file|backend.descriptor_closed(file))?;fds.close(5,|file|backend.descriptor_closed(file))?;}
        if io.seek(&backend,0,SeekFrom::Start)?!=0{return Err(n::Error::Io)}
        let mut bytes=[0;2];if io.read(&backend,&mut bytes)?!=2||bytes!=first{return Err(n::Error::Io)}
        Ok(())
    })();
    {let _mask=backend.mask();drop(io);}result?;
    let listing={let _mask=backend.mask();fds.prepare_io(4)?};
    let result=(||{
        let mut bytes=[0u8;1024];let length=listing.read_entries(&backend,&mut bytes)?;
        if length==0{return Err(n::Error::Io)}
        let mut offset=0;let mut seen=0u8;let mut count=0u64;
        while offset<length {
            let record=&bytes[offset..length];if record.len()<20{return Err(n::Error::Io)}
            let size=usize::from(u16::from_le_bytes([record[16],record[17]]));
            if size<24||size%8!=0||size>record.len(){return Err(n::Error::Io)}
            let end=record[19..size].iter().position(|&b|b==0).ok_or(n::Error::Io)?;
            let (bit,kind)=match &record[19..19+end]{b"."=>(1,4),b".."=>(2,4),b"renamed"=>(4,4),b"hard"=>(8,8),b"soft"=>(16,10),_=>return Err(n::Error::Io)};
            count+=1;if seen&bit!=0||record[18]!=kind||u64::from_le_bytes(record[..8].try_into().map_err(|_|n::Error::Io)?)==0||u64::from_le_bytes(record[8..16].try_into().map_err(|_|n::Error::Io)?)!=count{return Err(n::Error::Io)}
            seen|=bit;offset+=size;
        }
        if seen!=31||count!=5{return Err(n::Error::Io)}
        if listing.read_entries(&backend,&mut bytes)?!=0{return Err(n::Error::Io)}
        listing.seek(&backend,0,SeekFrom::Start)?;
        if listing.read_entries(&backend,&mut bytes)?!=length{return Err(n::Error::Io)}
        Ok(())
    })();
    {let _mask=backend.mask();drop(listing);}result
}
