#![forbid(unsafe_code)]
//! Lossless reporting across the filesystem/native boundary. Effective grants
//! come from the provider's authorization check, not from these stat attributes.
use aluminos_acpi::host::Host;
use aluminos_native_services::{self as native, Error, FileKind, Metadata, Permissions, CreationPermissions, StoredMetadata, Timestamp};
const MAX_EXT4_FILE_SIZE: u64 = (u32::MAX as u64) * 4096;
pub fn metadata(source: aluminos_ext4::Metadata, storage: u64, permissions: Permissions) -> native::Result<Metadata> {
    let kind = match source.mode & 0xf000 { 0x8000 => FileKind::Regular, 0x4000 => FileKind::Directory, 0xa000 => FileKind::Symlink, _ => return Err(Error::Unsupported) };
    let time = |value: aluminos_ext4::Timestamp| {
        if value.nanoseconds >= 1_000_000_000 { return Err(Error::Io) }
        Ok(Timestamp { seconds: value.seconds, nanos: value.nanoseconds })
    };
    Ok(Metadata { object: u64::from(source.inode), storage, kind, length: source.size, links: u64::from(source.links), permissions,
        stored: Some(StoredMetadata { owner: source.uid, group: source.gid, mode: source.mode & 0o7777, allocated_sectors: source.sectors }),
        accessed: time(source.accessed)?, modified: time(source.modified)?, changed: time(source.changed)? })
}

// Per-boot inode generation source, not a persistent global identity.
static NEXT_GENERATION:core::sync::atomic::AtomicU32=core::sync::atomic::AtomicU32::new(1);

/// Trusted mount binding. The runtime supplies volume identity, caller identity
/// and maximum grants; path resolution stays serialized in the volume owner.
/// This does not install a mount or authorize arbitrary callers to choose IDs.
pub struct Mount<'c,'h>{
    channel:&'c crate::ext4_channel::Channel<'h>,thread:&'c dyn aluminos_scheduler::Thread,
    storage:u64,uid:u32,gid:u32,maximum:Permissions,
}
impl<'c,'h> Mount<'c,'h>{
    pub fn new(channel:&'c crate::ext4_channel::Channel<'h>,thread:&'c dyn aluminos_scheduler::Thread,
        storage:u64,uid:u32,gid:u32,maximum:Permissions)->Self{Self{channel,thread,storage,uid,gid,maximum}}
    pub fn scheduler_id(&self)->aluminos_scheduler::ThreadId{self.thread.scheduler_id()}
    fn access(&self,options:native::OpenOptions)->native::Result<aluminos_ext4::OpenAccess>{
        if options.truncate&&!options.access.writable()||options.access.readable()&&!self.maximum.read||options.access.writable()&&!self.maximum.write{return Err(Error::Denied)}
        Ok(aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:if options.access.readable(){4}else{0}|if options.access.writable(){2}else{0}})
    }
    fn creation(&self,options:native::OpenOptions,now:Timestamp)->native::Result<aluminos_ext4::CreateOptions>{
        self.access(options)?;
        if options.directory{return Err(Error::NotDirectory)}
        let p=options.permissions;
        self.creation_inode(p,0x8000,now)
    }
    fn creation_inode(&self,p:CreationPermissions,kind:u16,now:Timestamp)->native::Result<aluminos_ext4::CreateOptions>{
        if !self.maximum.write||[p.owner,p.group,p.other].iter().any(|g|g.read&&!self.maximum.read||g.write&&!self.maximum.write||g.execute&&!self.maximum.execute){return Err(Error::Denied)}
        let (seconds,nanoseconds)=mutation_time(now)?;
        let generation=NEXT_GENERATION.try_update(core::sync::atomic::Ordering::Relaxed,core::sync::atomic::Ordering::Relaxed,|n|n.checked_add(1)).map_err(|_|Error::Exhausted)?;
        let bits=|g:Permissions|->u16{u16::from(g.read)*4|u16::from(g.write)*2|u16::from(g.execute)};
        let mode=kind|(bits(p.owner)<<6)|(bits(p.group)<<3)|bits(p.other);
        Ok(aluminos_ext4::CreateOptions{mode,uid:self.uid,gid:self.gid,generation,seconds,nanoseconds})
    }
    fn parent_name(path:&str,absolute:bool)->native::Result<(&str,&str)>{
        if path.is_empty()||path.len()>4096||path.as_bytes().contains(&0)||path.starts_with('/')!=absolute{return Err(Error::Invalid)}
        let (parent,name)=path.rsplit_once('/').unwrap_or((".",path));
        if name.is_empty()||name.len()>255||matches!(name,"."|".."){return Err(Error::Invalid)}
        Ok((if parent.is_empty(){"/"}else{parent},name))
    }
    fn create_in(&self,parent:crate::ext4_channel::File<'c,'h>,name:&str,options:native::OpenOptions,create:aluminos_ext4::CreateOptions)->native::Result<File<'c,'h>>{
        let parent_inode = parent.opened_metadata().inode;
        let inner=parent.create_open_checked(name,create,aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:3}).map_err(error)?;
        {
            let _mask = crate::ext4_channel::Mask::new(inner.host());
            let new_inode = inner.opened_metadata().inode;
            crate::file_cache::discard(crate::file_cache::InodeKey::new(inner.mount_id(), new_inode));
            crate::vfs_cache::on_create(inner.mount_id(), parent_inode, name.as_bytes(), Some(new_inode));
        }
        // Creation authorizes this initial handle independently of the new
        // inode's mode. Future opens still undergo the owner's DAC checks.
        File::adopt(inner,self.storage,options.access,opened_grants(options.permissions.owner,options.access))
    }
    fn open_or_create_in(&self,parent:crate::ext4_channel::File<'c,'h>,name:&str,options:native::OpenOptions,now:Timestamp,allow_create:bool)->native::Result<File<'c,'h>>{
        // Creation-only policy errors do not deny an existing file. The owner
        // evaluates them only after a serialized lookup proves absence.
        let parent_inode = parent.opened_metadata().inode;
        let mount_id = parent.mount_id();
        let host = parent.host();
        let create=if allow_create{self.creation(options,now)}else{Err(Error::Denied)}.map_err(|e|match e{
            Error::Denied=>aluminos_ext4::Error::Denied,Error::NotDirectory=>aluminos_ext4::Error::NotDirectory,
            Error::Exhausted=>aluminos_ext4::Error::Io(aluminos_block::Error::Resources),_=>aluminos_ext4::Error::Unsupported});
        let result = parent.open_or_create_checked(name,create,self.access(options)?,options.follow_links);
        if allow_create {
            if let Ok(ref inner) = result {
                let _mask = crate::ext4_channel::Mask::new(host);
                crate::vfs_cache::on_create(mount_id, parent_inode, name.as_bytes(), Some(inner.opened_metadata().inode));
            }
        }
        self.finish(result,options,now)
    }
    pub fn create_directory(&self,path:&str,permissions:CreationPermissions,now:Timestamp)->native::Result<()>{
        let options=self.creation_inode(permissions,0x4000,now)?;
        let (prefix,name)=Self::parent_name(path,true)?;
        let access=aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:1};
        let parent=self.channel.open_owned_checked(self.thread,prefix,aluminos_ext4::OpenKind::Directory,true,access).map_err(error)?;
        let inode = parent.create_checked(name,options,access).map_err(error)?;
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        crate::vfs_cache::on_create(self.channel.mount_id(), parent.opened_metadata().inode, name.as_bytes(), Some(inode));
        Ok(())
    }
    pub fn relative_create_directory(&self,parent:&File<'c,'h>,path:&str,permissions:CreationPermissions,now:Timestamp)->native::Result<()>{
        if parent.storage!=self.storage||!parent.inner.belongs_to(self.channel){return Err(Error::Denied)}
        parent.directory_authority(false)?;
        let options=self.creation_inode(permissions,0x4000,now)?;let (prefix,name)=Self::parent_name(path,false)?;
        let access=aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:1};
        let parent=parent.inner.open_relative_checked(prefix,aluminos_ext4::OpenKind::Directory,true,access).map_err(error)?;
        let inode = parent.create_checked(name,options,access).map_err(error)?;
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        crate::vfs_cache::on_create(self.channel.mount_id(), parent.opened_metadata().inode, name.as_bytes(), Some(inode));
        Ok(())
    }
    pub fn readlink(&self,path:&str,output:&mut[u8])->native::Result<usize>{
        let (prefix,name)=Self::parent_name(path,true)?;
        let access=aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:1};
        let parent=self.channel.open_owned_checked(self.thread,prefix,aluminos_ext4::OpenKind::Directory,true,access).map_err(error)?;
        parent.readlink_checked(name,output,access).map_err(error)
    }
    pub fn relative_readlink(&self,parent:&File<'c,'h>,path:&str,output:&mut[u8])->native::Result<usize>{
        if parent.storage!=self.storage||!parent.inner.belongs_to(self.channel){return Err(Error::Denied)}
        parent.directory_authority(false)?;let (prefix,name)=Self::parent_name(path,false)?;
        let access=aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:1};
        let parent=parent.inner.open_relative_checked(prefix,aluminos_ext4::OpenKind::Directory,true,access).map_err(error)?;
        parent.readlink_checked(name,output,access).map_err(error)
    }
    fn chmod_mode(&self,p:CreationPermissions)->native::Result<u16>{
        if !self.maximum.write||[p.owner,p.group,p.other].iter().any(|g|g.read&&!self.maximum.read||g.write&&!self.maximum.write||g.execute&&!self.maximum.execute){return Err(Error::Denied)}
        let bits=|g:Permissions|u16::from(g.read)*4|u16::from(g.write)*2|u16::from(g.execute);
        Ok((bits(p.owner)<<6)|(bits(p.group)<<3)|bits(p.other))
    }
    pub fn chmod_file(&self,file:&File<'c,'h>,p:CreationPermissions,now:Timestamp)->native::Result<()>{
        if file.storage!=self.storage||!file.inner.belongs_to(self.channel){return Err(Error::Denied)}
        let mode=self.chmod_mode(p)?;let (seconds,nanos)=mutation_time(now)?;
        file.inner.chmod(self.uid,mode,seconds,nanos).map_err(|e|if e==aluminos_ext4::Error::Denied{Error::NotOwner}else{error(e)})?;
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        crate::vfs_cache::on_chmod(file.mount_id, file.inode);
        Ok(())
    }
    pub fn chmod_path(&self,parent:Option<&File<'c,'h>>,path:&str,p:CreationPermissions,now:Timestamp)->native::Result<()>{
        let mode=self.chmod_mode(p)?;let (seconds,nanos)=mutation_time(now)?;
        let access=aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:0};
        let file=if let Some(parent)=parent{
            if parent.storage!=self.storage||!parent.inner.belongs_to(self.channel){return Err(Error::Denied)}
            parent.directory_authority(false)?;
            parent.inner.open_relative_checked(path,aluminos_ext4::OpenKind::Any,true,access)
        }else{self.channel.open_owned_checked(self.thread,path,aluminos_ext4::OpenKind::Any,true,access)}.map_err(error)?;
        file.chmod(self.uid,mode,seconds,nanos).map_err(|e|if e==aluminos_ext4::Error::Denied{Error::NotOwner}else{error(e)})?;
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        crate::vfs_cache::on_chmod(file.mount_id(), file.opened_metadata().inode);
        Ok(())
    }
    pub fn remove(&self,path:&str,directory:bool,now:Timestamp)->native::Result<()>{
        if !self.maximum.write{return Err(Error::Denied)}
        let (seconds,nanos)=mutation_time(now)?;let (prefix,name)=Self::parent_name(path,true)?;
        let access=aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:3};
        let parent=self.channel.open_owned_checked(self.thread,prefix,aluminos_ext4::OpenKind::Directory,true,access).map_err(error)?;
        let parent_inode = parent.opened_metadata().inode;
        let mount_id = self.channel.mount_id();
        let target=if !directory&&crate::file_cache::has_any_pending(){
            parent.relative_metadata_checked(name,false,aluminos_ext4::OpenAccess{requested:0,..access}).ok()
        }else{None};
        let prep = {
            let _mask = crate::ext4_channel::Mask::new(self.channel.host());
            crate::vfs_cache::on_remove_prepare(mount_id, parent_inode, name.as_bytes())
        };
        parent.remove_checked(name,directory,seconds,nanos,access).map_err(error)?;
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        if let Some(stat)=target {
            if stat.mode&0xf000==0x8000&&stat.links<=1 {
                crate::file_cache::mark_unlinked(crate::file_cache::InodeKey::new(mount_id,stat.inode));
            }
        }
        crate::vfs_cache::on_remove_commit(mount_id, parent_inode, name.as_bytes(), prep);
        Ok(())
    }
    pub fn relative_remove(&self,parent:&File<'c,'h>,path:&str,directory:bool,now:Timestamp)->native::Result<()>{
        if !self.maximum.write||parent.storage!=self.storage||!parent.inner.belongs_to(self.channel){return Err(Error::Denied)}
        parent.directory_authority(false)?;
        let (seconds,nanos)=mutation_time(now)?;let (prefix,name)=Self::parent_name(path,false)?;
        let access=aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:3};
        let parent=parent.inner.open_relative_checked(prefix,aluminos_ext4::OpenKind::Directory,true,access).map_err(error)?;
        let parent_inode = parent.opened_metadata().inode;
        let mount_id = self.channel.mount_id();
        let target=if !directory&&crate::file_cache::has_any_pending(){
            parent.relative_metadata_checked(name,false,aluminos_ext4::OpenAccess{requested:0,..access}).ok()
        }else{None};
        let prep = {
            let _mask = crate::ext4_channel::Mask::new(self.channel.host());
            crate::vfs_cache::on_remove_prepare(mount_id, parent_inode, name.as_bytes())
        };
        parent.remove_checked(name,directory,seconds,nanos,access).map_err(error)?;
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        if let Some(stat)=target {
            if stat.mode&0xf000==0x8000&&stat.links<=1 {
                crate::file_cache::mark_unlinked(crate::file_cache::InodeKey::new(mount_id,stat.inode));
            }
        }
        crate::vfs_cache::on_remove_commit(mount_id, parent_inode, name.as_bytes(), prep);
        Ok(())
    }
    /// None selects an absolute path; Some anchors a relative path at an owned
    /// directory. Both parents are pinned before one checked owner transaction.
    pub fn rename(&self,source:Option<&File<'c,'h>>,old:&str,destination:Option<&File<'c,'h>>,new:&str,now:Timestamp)->native::Result<()>{
        if !self.maximum.write{return Err(Error::Denied)}
        let (seconds,nanos)=mutation_time(now)?;
        let access=aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:3};
        for parent in [source,destination].into_iter().flatten(){
            if parent.storage!=self.storage||!parent.inner.belongs_to(self.channel){return Err(Error::Denied)}
            parent.directory_authority(false)?;
        }
        let (old_prefix,old_name)=Self::parent_name(old,source.is_none())?;
        let (new_prefix,new_name)=Self::parent_name(new,destination.is_none())?;
        let open=|parent:Option<&File<'c,'h>>,prefix:&str|match parent{
            Some(parent)=>parent.inner.open_relative_checked(prefix,aluminos_ext4::OpenKind::Directory,true,access),
            None=>self.channel.open_owned_checked(self.thread,prefix,aluminos_ext4::OpenKind::Directory,true,access),
        };
        let source=open(source,old_prefix).map_err(error)?;let destination=open(destination,new_prefix).map_err(error)?;
        let src_inode = source.opened_metadata().inode;
        let dst_inode = destination.opened_metadata().inode;
        let mount_id = self.channel.mount_id();
        let (src_stat,victim_stat)=if crate::file_cache::has_any_pending(){
            let stat_access=aluminos_ext4::OpenAccess{requested:0,..access};
            (source.relative_metadata_checked(old_name,false,stat_access).ok(),
             destination.relative_metadata_checked(new_name,false,stat_access).ok())
        }else{(None,None)};
        let prep = {
            let _mask = crate::ext4_channel::Mask::new(self.channel.host());
            crate::vfs_cache::on_rename_prepare(mount_id, src_inode, old_name.as_bytes(), dst_inode, new_name.as_bytes())
        };
        source.rename_checked(old_name,&destination,new_name,seconds,nanos,access).map_err(error)?;
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        if let Some(victim)=victim_stat {
            let same=src_stat.is_some_and(|s|s.inode==victim.inode);
            if !same&&victim.mode&0xf000==0x8000&&victim.links<=1 {
                crate::file_cache::mark_unlinked(crate::file_cache::InodeKey::new(mount_id,victim.inode));
            }
        }
        crate::vfs_cache::on_rename_commit(mount_id, src_inode, old_name.as_bytes(), dst_inode, new_name.as_bytes(), prep);
        Ok(())
    }
    fn grants(&self,stat:aluminos_ext4::Metadata)->Permissions{
        let shift=if self.uid==stat.uid{6}else if self.gid==stat.gid{3}else{0};let mode=(stat.mode>>shift)&7;
        Permissions{read:self.maximum.read&&mode&4!=0,write:self.maximum.write&&mode&2!=0,execute:self.maximum.execute&&mode&1!=0}
    }
    fn metadata_cached(
        &self,
        start_inode: u32,
        path: &str,
        absolute: bool,
        follow: bool,
        fetch: impl FnOnce() -> Result<aluminos_ext4::Metadata, aluminos_ext4::Error>,
    ) -> native::Result<Metadata> {
        let mount_id = self.channel.mount_id();
        if self.channel.is_open_for(self.thread) {
            let fast = {
                let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                match crate::vfs_cache::resolve_path_metadata(
                    mount_id, start_inode, path, absolute, follow, self.uid, self.gid,
                ) {
                    crate::vfs_cache::ResolveOutcome::Hit(hit) if hit.stat_valid => {
                        let stat = crate::vfs_cache::from_cached_metadata(hit.meta);
                        let is_reg = (stat.mode & 0xf000) == 0x8000;
                        let valid = if is_reg {
                            let fc_key = crate::file_cache::InodeKey::new(mount_id, stat.inode);
                            !crate::file_cache::is_dirty(fc_key)
                                && !crate::file_cache::is_writeback_in_flight(fc_key)
                                && crate::file_cache::inode_generation(fc_key) == hit.file_cache_gen
                        } else {
                            true
                        };
                        valid.then_some(Ok(stat))
                    }
                    crate::vfs_cache::ResolveOutcome::NotFound => Some(Err(Error::Missing)),
                    crate::vfs_cache::ResolveOutcome::NotDirectory => Some(Err(Error::NotDirectory)),
                    crate::vfs_cache::ResolveOutcome::Denied => Some(Err(Error::Denied)),
                    crate::vfs_cache::ResolveOutcome::Hit(_) | crate::vfs_cache::ResolveOutcome::Miss => None,
                }
            };
            if let Some(outcome) = fast {
                let stat = outcome?;
                return metadata(stat, self.storage, self.grants(stat));
            }
        }

        let ns_gen = crate::vfs_cache::namespace_gen();
        let ic_epoch = crate::vfs_cache::icache_epoch();
        let written_before = crate::ext4_channel::io_bytes().written;

        match fetch() {
            Ok(mut stat) => {
                {
                    let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                    let is_reg = (stat.mode & 0xf000) == 0x8000;
                    let fc_key = crate::file_cache::InodeKey::new(mount_id, stat.inode);
                    let is_dirty = is_reg
                        && (crate::file_cache::is_dirty(fc_key)
                            || crate::file_cache::is_writeback_in_flight(fc_key));
                    let write_raced = is_reg && crate::ext4_channel::io_bytes().written != written_before;
                    if !is_dirty && !write_raced {
                        let fc_gen = if is_reg { crate::file_cache::inode_generation(fc_key) } else { 0 };
                        crate::vfs_cache::put_inode_if_gen(mount_id, stat, fc_gen, ns_gen, ic_epoch);
                    }
                    if let Some((parent_ino, last_name)) = crate::vfs_cache::resolve_parent(
                        mount_id, start_inode, path, absolute, true, self.uid, self.gid,
                    ) {
                        if let Some(kind) = crate::vfs_cache::EntryKind::from_mode(stat.mode) {
                            let val = if follow {
                                crate::vfs_cache::DcacheValue::FollowedPositive {
                                    inode: stat.inode,
                                    kind,
                                    ns_gen,
                                    uid: self.uid,
                                    gid: self.gid,
                                }
                            } else {
                                crate::vfs_cache::DcacheValue::Positive { inode: stat.inode, kind }
                            };
                            crate::vfs_cache::put_dentry_if_gen(mount_id, parent_ino, last_name.as_bytes(), val, ns_gen);
                        }
                    }
                    if is_dirty {
                        stat.size = crate::file_cache::effective_size(fc_key, stat.size);
                    }
                }
                metadata(stat, self.storage, self.grants(stat))
            }
            Err(aluminos_ext4::Error::NotFound) => {
                {
                    let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                    if let Some((parent_ino, last_name)) = crate::vfs_cache::resolve_parent(
                        mount_id, start_inode, path, absolute, true, self.uid, self.gid,
                    ) {
                        let val = if follow {
                            crate::vfs_cache::DcacheValue::FollowedNegative {
                                ns_gen,
                                uid: self.uid,
                                gid: self.gid,
                            }
                        } else {
                            crate::vfs_cache::DcacheValue::Negative
                        };
                        crate::vfs_cache::put_dentry_if_gen(mount_id, parent_ino, last_name.as_bytes(), val, ns_gen);
                    }
                }
                Err(Error::Missing)
            }
            Err(e) => Err(error(e)),
        }
    }
    pub fn path_metadata(&self,path:&str,follow:bool)->native::Result<Metadata>{
        self.metadata_cached(crate::vfs_cache::EXT4_ROOT_INODE, path, true, follow, || {
            self.channel.path_metadata_checked(self.thread,None,path,follow,aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:0})
        })
    }
    pub fn relative_metadata(&self,parent:&File<'c,'h>,path:&str,follow:bool)->native::Result<Metadata>{
        if parent.storage!=self.storage||!parent.inner.belongs_to(self.channel){return Err(Error::Denied)}
        parent.directory_authority(false)?;
        self.metadata_cached(parent.inode, path, false, follow, || {
            parent.inner.relative_metadata_checked(path,follow,aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:0})
        })
    }
    fn cache_opened_path(&self, start_inode: u32, path: &str, absolute: bool, options: native::OpenOptions, stat: aluminos_ext4::Metadata, ns_gen: u64, ic_epoch: u64, written_before: u64) {
        if options.truncate {
            return;
        }
        let mount_id = self.channel.mount_id();
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        let is_reg = (stat.mode & 0xf000) == 0x8000;
        let fc_key = crate::file_cache::InodeKey::new(mount_id, stat.inode);
        let is_dirty = is_reg
            && (crate::file_cache::is_dirty(fc_key)
                || crate::file_cache::is_writeback_in_flight(fc_key));
        let write_raced = is_reg && crate::ext4_channel::io_bytes().written != written_before;
        if !is_dirty && !write_raced {
            let fc_gen = if is_reg { crate::file_cache::inode_generation(fc_key) } else { 0 };
            crate::vfs_cache::put_inode_if_gen(mount_id, stat, fc_gen, ns_gen, ic_epoch);
        }
        if let Some((parent_ino, last_name)) = crate::vfs_cache::resolve_parent(
            mount_id, start_inode, path, absolute, true, self.uid, self.gid,
        ) {
            if let Some(kind) = crate::vfs_cache::EntryKind::from_mode(stat.mode) {
                let val = if options.follow_links {
                    crate::vfs_cache::DcacheValue::FollowedPositive {
                        inode: stat.inode,
                        kind,
                        ns_gen,
                        uid: self.uid,
                        gid: self.gid,
                    }
                } else {
                    crate::vfs_cache::DcacheValue::Positive { inode: stat.inode, kind }
                };
                crate::vfs_cache::put_dentry_if_gen(mount_id, parent_ino, last_name.as_bytes(), val, ns_gen);
            }
        }
    }
    fn finish(&self,result:Result<crate::ext4_channel::File<'c,'h>,aluminos_ext4::Error>,options:native::OpenOptions,now:Timestamp)->native::Result<File<'c,'h>>{
        let inner=result.map_err(error)?;
        let stat=inner.opened_metadata();
        // The serialized owner already authorized this open: against inode
        // DAC for an existing file, or parent creation authority for a new one.
        let grants=opened_grants(self.grants(stat),options.access);
        File::open_with_metadata(inner,self.storage,options,grants,now,stat)
    }
    /// Existing inode open, including atomic path traversal and final DAC checks.
    /// Exclusive creation returns the inode retained by the namespace owner.
    /// Nonexclusive creation keeps lookup/create/open in one owner request.
    /// Creation through a dangling final symlink remains explicitly unsupported.
    pub fn open(&self,path:&str,options:native::OpenOptions,now:Timestamp)->native::Result<File<'c,'h>>{
        let access=self.access(options)?;
        if options.create&&options.exclusive{
            let create=self.creation(options,now)?;let (parent,name)=Self::parent_name(path,true)?;
            let directory=self.channel.open_owned_checked(self.thread,parent,aluminos_ext4::OpenKind::Directory,true,aluminos_ext4::OpenAccess{requested:3,..access}).map_err(error)?;
            return self.create_in(directory,name,options,create)
        }
        if options.create{
            let (parent,name)=Self::parent_name(path,true)?;
            let directory=self.channel.open_owned_checked(self.thread,parent,aluminos_ext4::OpenKind::Directory,true,aluminos_ext4::OpenAccess{requested:1,..access}).map_err(error)?;
            return self.open_or_create_in(directory,name,options,now,true)
        }
        let ns_gen = crate::vfs_cache::namespace_gen();
        let ic_epoch = crate::vfs_cache::icache_epoch();
        let written_before = crate::ext4_channel::io_bytes().written;
        let file = self.finish(self.channel.open_owned_checked(self.thread,path,aluminos_ext4::OpenKind::Any,options.follow_links,access),options,now)?;
        self.cache_opened_path(crate::vfs_cache::EXT4_ROOT_INODE, path, true, options, file.inner.opened_metadata(), ns_gen, ic_epoch, written_before);
        Ok(file)
    }
    pub fn open_relative(&self,parent:&File<'c,'h>,path:&str,options:native::OpenOptions,now:Timestamp)->native::Result<File<'c,'h>>{
        if parent.storage!=self.storage||!parent.inner.belongs_to(self.channel){return Err(Error::Denied)}
        let access=self.access(options)?;parent.directory_authority(false)?;
        if options.create&&options.exclusive{
            parent.directory_authority(true)?;
            let create=self.creation(options,now)?;let (prefix,name)=Self::parent_name(path,false)?;
            let directory=parent.inner.open_relative_checked(prefix,aluminos_ext4::OpenKind::Directory,true,aluminos_ext4::OpenAccess{requested:3,..access}).map_err(error)?;
            return self.create_in(directory,name,options,create)
        }
        if options.create{
            let (prefix,name)=Self::parent_name(path,false)?;
            let directory=parent.inner.open_relative_checked(prefix,aluminos_ext4::OpenKind::Directory,true,aluminos_ext4::OpenAccess{requested:1,..access}).map_err(error)?;
            return self.open_or_create_in(directory,name,options,now,parent.permissions.write)
        }
        let ns_gen = crate::vfs_cache::namespace_gen();
        let ic_epoch = crate::vfs_cache::icache_epoch();
        let written_before = crate::ext4_channel::io_bytes().written;
        let file = self.finish(parent.inner.open_relative_checked(path,aluminos_ext4::OpenKind::Any,options.follow_links,access),options,now)?;
        self.cache_opened_path(parent.inode, path, false, options, file.inner.opened_metadata(), ns_gen, ic_epoch, written_before);
        Ok(file)
    }
}

// Only use after the mount maximum and serialized namespace owner authorized
// the actual open. Stored inode mode remains unchanged and is reported in stat.
fn opened_grants(mut grants:Permissions,access:native::Access)->Permissions {
    grants.read|=access.readable();grants.write|=access.writable();grants
}

/// Native file capability. The mount authority supplies effective grants after
/// checking traversal and access; adopting a channel file does not grant rights.
/// The inner owner retains the bounded, non-waiting deferred-close protocol.
pub struct File<'c, 'h> {
    inner: crate::ext4_channel::File<'c, 'h>,
    storage: u64,
    mount_id: u64,
    inode: u32,
    kind: FileKind,
    access: native::Access,
    permissions: Permissions,
    errseq_seen: core::cell::Cell<u32>,
}
impl Drop for File<'_, '_> {
    fn drop(&mut self) {
        if self.kind == FileKind::Regular {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            if self.access.writable() {
                crate::vfs_cache::invalidate_inode(self.mount_id, self.inode);
            }
            crate::file_cache::on_close(crate::file_cache::InodeKey::new(self.mount_id, self.inode));
        }
    }
}
impl<'c, 'h> File<'c, 'h> {
    pub fn scheduler_id(&self)->aluminos_scheduler::ThreadId{self.inner.scheduler_id()}
    pub fn kind(&self)->FileKind { self.kind }
    pub(crate) fn cache_key(&self) -> crate::file_cache::InodeKey {
        crate::file_cache::InodeKey::new(self.mount_id, self.inode)
    }
    pub fn adopt(inner: crate::ext4_channel::File<'c, 'h>, storage: u64, access: native::Access, permissions: Permissions) -> native::Result<Self> {
        if access.readable() && !permissions.read || access.writable() && !permissions.write { return Err(Error::Denied) }
        let stat=inner.metadata().map_err(error)?;
        Self::adopt_metadata(inner,storage,access,permissions,stat)
    }
    fn adopt_metadata(inner:crate::ext4_channel::File<'c,'h>,storage:u64,access:native::Access,permissions:Permissions,stat:aluminos_ext4::Metadata)->native::Result<Self>{
        if access.readable()&&!permissions.read || access.writable()&&!permissions.write{return Err(Error::Denied)}
        let kind=metadata(stat,storage,permissions)?.kind;
        let mount_id = inner.mount_id();
        let errseq_seen = if kind == FileKind::Regular {
            let _mask = crate::ext4_channel::Mask::new(inner.host());
            let key = crate::file_cache::InodeKey::new(mount_id, stat.inode);
            if stat.size == 0
                && !crate::file_cache::is_dirty(key)
                && !crate::file_cache::is_writeback_in_flight(key)
            {
                crate::file_cache::discard(key);
            }
            crate::file_cache::on_open(key);
            crate::file_cache::errseq_snapshot(key)
        } else {
            0
        };
        Ok(Self { inner, storage, mount_id, inode:stat.inode, kind, access, permissions, errseq_seen: core::cell::Cell::new(errseq_seen) })
    }
    /// Complete an existing-inode open after the mount authority resolved the
    /// path with options.follow_links and checked traversal/effective grants.
    /// Missing-file creation belongs to the serialized namespace owner, never
    /// a lookup/create retry here. Creation permissions do not change an
    /// existing inode's grants. No mutation precedes access/type validation.
    fn open_with_metadata(inner:crate::ext4_channel::File<'c,'h>,storage:u64,options:native::OpenOptions,permissions:Permissions,now:Timestamp,stat:aluminos_ext4::Metadata)->native::Result<Self>{
        if options.truncate && !options.access.writable() { return Err(Error::Denied) }
        if options.create && options.exclusive { return Err(Error::AlreadyExists) }
        let file=Self::adopt_metadata(inner,storage,options.access,permissions,stat)?;
        let kind=file.kind;
        if options.directory && kind!=FileKind::Directory { return Err(Error::NotDirectory) }
        if kind==FileKind::Directory && (options.access.writable() || options.truncate) { return Err(Error::IsDirectory) }
        if options.truncate {
            file.truncate(0,now)?;
            let _mask = crate::ext4_channel::Mask::new(file.inner.host());
            crate::vfs_cache::invalidate_inode(file.mount_id, file.inode);
        }
        Ok(file)
    }
    fn lock_identity(&self)->native::Result<aluminos_filesystem::locks::File>{
        if self.kind!=FileKind::Regular{return Err(Error::Unsupported)}
        // Channel identity already selects the volume. Logical st_dev labels
        // must not split locks if two components assign different labels.
        Ok(aluminos_filesystem::locks::File{storage:0,object:u64::from(self.inode)})
    }
    pub fn query_lock(&self,owner:native::ComponentId,start:u64,length:u64,kind:native::FileLockKind)->native::Result<Option<native::FileLock>>{
        use aluminos_filesystem::locks::{Range,Kind};
        let file=self.lock_identity()?;let range=Range::new(start,length).ok_or(Error::Overflow)?;
        let kind=match kind{native::FileLockKind::Read=>Kind::Read,native::FileLockKind::Write=>Kind::Write};
        self.inner.with_locks(|table|table.conflict(file,u64::from(owner.get()),range,kind).map(|lock|{
            Ok(native::FileLock{owner:native::ComponentId::assigned(u32::try_from(lock.owner).map_err(|_|Error::Overflow)?)?,
                start:lock.range.first(),length:if lock.range.last()==u64::MAX{0}else{lock.range.last()-lock.range.first()+1},
                kind:match lock.kind{Kind::Read=>native::FileLockKind::Read,Kind::Write=>native::FileLockKind::Write}})
        }).transpose())
    }
    pub fn set_lock(&self,owner:native::ComponentId,start:u64,length:u64,kind:Option<native::FileLockKind>)->native::Result<()>{
        use aluminos_filesystem::locks::{Range,Kind,Error as E};
        if kind==Some(native::FileLockKind::Read)&&!self.access.readable() || kind==Some(native::FileLockKind::Write)&&!self.access.writable(){return Err(Error::BadHandle)}
        let file=self.lock_identity()?;let range=Range::new(start,length).ok_or(Error::Overflow)?;
        let kind=kind.map(|k|match k{native::FileLockKind::Read=>Kind::Read,native::FileLockKind::Write=>Kind::Write});
        self.inner.with_locks(|table|table.set(file,u64::from(owner.get()),range,kind).map_err(|e|match e{E::Conflict(_)=>Error::CompareMismatch,E::Capacity=>Error::Exhausted}))
    }
    pub fn release_locks(&self,owner:native::ComponentId)->native::Result<()>{
        if self.kind!=FileKind::Regular{return Ok(())}
        let file=self.lock_identity()?;
        self.inner.with_locks(|table|{table.release_file(file,u64::from(owner.get()));Ok(())})
    }
    fn directory_authority(&self, write: bool) -> native::Result<()> {
        if !self.permissions.execute || write && !self.permissions.write { return Err(Error::Denied) }
        if self.kind != FileKind::Directory { return Err(Error::NotDirectory) }
        Ok(())
    }
    /// Exclusive creation; mount authority supplies identity and effective grants.
    pub fn create_open(&self, name:&str, options:aluminos_ext4::CreateOptions,
        access:native::Access, permissions:Permissions)->native::Result<Self>{
        self.directory_authority(true)?;
        if access.readable()&&!permissions.read || access.writable()&&!permissions.write{return Err(Error::Denied)}
        let inner=self.inner.create_open(name,options).map_err(error)?;
        {
            let _mask = crate::ext4_channel::Mask::new(inner.host());
            let new_inode = inner.opened_metadata().inode;
            crate::file_cache::discard(crate::file_cache::InodeKey::new(inner.mount_id(), new_inode));
            crate::vfs_cache::on_create(self.mount_id, self.inode, name.as_bytes(), Some(new_inode));
        }
        Self::adopt(inner,self.storage,access,permissions)
    }
    /// Creation identity/generation is supplied by the trusted mount authority.
    pub fn create(&self, name: &str, options: aluminos_ext4::CreateOptions) -> native::Result<u32> {
        self.directory_authority(true)?;
        let inode = self.inner.create(name,options).map_err(error)?;
        let _mask = crate::ext4_channel::Mask::new(self.inner.host());
        crate::file_cache::discard(crate::file_cache::InodeKey::new(self.mount_id, inode));
        crate::vfs_cache::on_create(self.mount_id, self.inode, name.as_bytes(), Some(inode));
        Ok(inode)
    }
    pub fn symlink(&self, name: &str, target: &[u8], options: aluminos_ext4::CreateOptions) -> native::Result<u32> {
        self.directory_authority(true)?;
        let inode = self.inner.symlink(name,target,options).map_err(error)?;
        let _mask = crate::ext4_channel::Mask::new(self.inner.host());
        crate::vfs_cache::on_create(self.mount_id, self.inode, name.as_bytes(), Some(inode));
        Ok(inode)
    }
    pub fn readlink(&self, name: &str, output: &mut [u8]) -> native::Result<usize> {
        self.directory_authority(false)?; self.inner.readlink(name,output).map_err(error)
    }
    pub fn remove(&self, name: &str, directory: bool, now: Timestamp) -> native::Result<()> {
        self.directory_authority(true)?; let (seconds,nanos)=mutation_time(now)?;
        let target=if !directory&&crate::file_cache::has_any_pending(){
            self.inner.relative_metadata(name,false).ok()
        }else{None};
        let prep = {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            crate::vfs_cache::on_remove_prepare(self.mount_id, self.inode, name.as_bytes())
        };
        self.inner.remove(name,directory,seconds,nanos).map_err(error)?;
        let _mask = crate::ext4_channel::Mask::new(self.inner.host());
        if let Some(stat)=target {
            if stat.mode&0xf000==0x8000&&stat.links<=1 {
                crate::file_cache::mark_unlinked(crate::file_cache::InodeKey::new(self.mount_id,stat.inode));
            }
        }
        crate::vfs_cache::on_remove_commit(self.mount_id, self.inode, name.as_bytes(), prep);
        Ok(())
    }
    pub fn rename_noreplace(&self, old: &str, destination: &Self, new: &str, now: Timestamp) -> native::Result<()> {
        self.directory_authority(true)?; destination.directory_authority(true)?; let (seconds,nanos)=mutation_time(now)?;
        let prep = {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            crate::vfs_cache::on_rename_prepare(self.mount_id, self.inode, old.as_bytes(), destination.inode, new.as_bytes())
        };
        self.inner.rename_noreplace(old,&destination.inner,new,seconds,nanos).map_err(error)?;
        let _mask = crate::ext4_channel::Mask::new(self.inner.host());
        crate::vfs_cache::on_rename_commit(self.mount_id, self.inode, old.as_bytes(), destination.inode, new.as_bytes(), prep);
        Ok(())
    }
    pub fn link(&self, old: &str, destination: &Self, new: &str, now: Timestamp) -> native::Result<()> {
        self.directory_authority(false)?; destination.directory_authority(true)?; let (seconds,nanos)=mutation_time(now)?;
        let prep = {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            crate::vfs_cache::on_link_prepare(self.mount_id, self.inode, old.as_bytes())
        };
        self.inner.link(old,&destination.inner,new,seconds,nanos).map_err(error)?;
        let _mask = crate::ext4_channel::Mask::new(self.inner.host());
        crate::vfs_cache::on_link_commit(self.mount_id, destination.inode, new.as_bytes(), prep);
        Ok(())
    }
    pub fn directory_path(&self,output:&mut[u8])->native::Result<usize>{
        let n=self.inner.directory_path(output).map_err(error)?;
        if n>output.len(){return Err(Error::NameTooLong)}Ok(n)
    }
    pub fn metadata(&self) -> native::Result<Metadata> {
        let cached = {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            crate::vfs_cache::get_inode(self.mount_id, self.inode).and_then(|hit| {
                if !hit.stat_valid {
                    return None;
                }
                if self.kind == FileKind::Regular {
                    let key = self.cache_key();
                    if crate::file_cache::is_dirty(key)
                        || crate::file_cache::is_writeback_in_flight(key)
                        || crate::file_cache::inode_generation(key) != hit.file_cache_gen
                    {
                        return None;
                    }
                }
                Some(crate::vfs_cache::from_cached_metadata(hit.meta))
            })
        };
        if let Some(stat) = cached {
            return metadata(stat, self.storage, self.permissions);
        }
        let ns_gen = crate::vfs_cache::namespace_gen();
        let ic_epoch = crate::vfs_cache::icache_epoch();
        let written_before = crate::ext4_channel::io_bytes().written;
        let stat = self.inner.metadata().map_err(error)?;
        let mut meta = metadata(stat, self.storage, self.permissions)?;
        {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            let is_reg = self.kind == FileKind::Regular;
            let key = self.cache_key();
            let is_dirty = is_reg
                && (crate::file_cache::is_dirty(key)
                    || crate::file_cache::is_writeback_in_flight(key));
            let write_raced = is_reg && crate::ext4_channel::io_bytes().written != written_before;
            if !is_dirty && !write_raced {
                let fc_gen = if is_reg { crate::file_cache::inode_generation(key) } else { 0 };
                crate::vfs_cache::put_inode_if_gen(self.mount_id, stat, fc_gen, ns_gen, ic_epoch);
            }
            if is_dirty {
                meta.length = crate::file_cache::effective_size(key, meta.length);
            }
        }
        Ok(meta)
    }
    pub fn opened_size(&self) -> u64 {
        let disk = self.inner.opened_metadata().size;
        if self.kind == FileKind::Regular && crate::file_cache::has_any_pending() {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            return crate::file_cache::effective_size(self.cache_key(), disk);
        }
        disk
    }
    pub fn opened_kind(&self) -> FileKind { self.kind }
    pub fn opened_inode(&self) -> u32 { self.inode }
    pub fn snapshot_directory(&self) -> native::Result<Directory<'h>> {
        if !self.access.readable() { return Err(Error::Denied) }
        if self.kind != FileKind::Directory { return Err(Error::NotDirectory) }
        {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            if let Some(entries) = crate::vfs_cache::get_dir(self.mount_id, self.inode) {
                return Ok(Directory(DirectoryInner::Cached { host: self.inner.host(), entries: Some(entries) }));
            }
        }
        let ns_gen = crate::vfs_cache::namespace_gen();
        let snapshot = self.inner.snapshot_directory().map_err(error)?;
        let len = snapshot.len();
        for index in 0..len {
            directory_kind(snapshot.entry(index).ok_or(Error::Io)?.file_type)?;
        }
        let cached = {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            let mut entries = alloc::vec::Vec::new();
            let mut ok = entries.try_reserve_exact(len).is_ok();
            for index in 0..len {
                let Some(entry) = snapshot.entry(index) else { ok = false; break; };
                let Some(kind) = crate::vfs_cache::EntryKind::from_ext4_file_type(entry.file_type) else { ok = false; break; };
                if entry.name.as_slice() != b"." && entry.name.as_slice() != b".." {
                    crate::vfs_cache::put_dentry_if_gen(
                        self.mount_id,
                        self.inode,
                        &entry.name,
                        crate::vfs_cache::DcacheValue::Positive { inode: entry.inode, kind },
                        ns_gen,
                    );
                }
                if ok {
                    if let Some(name) = crate::vfs_cache::CompactName::try_from_bytes(&entry.name) {
                        entries.push(crate::vfs_cache::CachedDirEntry { inode: entry.inode, kind, name });
                    } else {
                        ok = false;
                    }
                }
            }
            if ok {
                let arc: alloc::sync::Arc<[crate::vfs_cache::CachedDirEntry]> = alloc::sync::Arc::from(entries);
                crate::vfs_cache::put_dir_if_gen(self.mount_id, self.inode, alloc::sync::Arc::clone(&arc), ns_gen);
                Some(arc)
            } else {
                None
            }
        };
        if let Some(entries) = cached {
            Ok(Directory(DirectoryInner::Cached { host: self.inner.host(), entries: Some(entries) }))
        } else {
            Ok(Directory(DirectoryInner::Live(snapshot)))
        }
    }
    pub fn read_at(&self, offset: u64, output: &mut [u8]) -> native::Result<usize> {
        if !self.access.readable() { return Err(Error::Denied) }
        if self.kind != FileKind::Regular || output.is_empty() {
            return self.inner.read_at(offset, output).map_err(error);
        }
        let key = self.cache_key();
        let cached = {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            crate::file_cache::try_read(key, offset, output)
        };
        if cached.hit {
            return Ok(cached.bytes);
        }
        // On a clean positional miss inside a single 64 KiB folio, read-around
        // up to the remaining file bytes (capped at 64 KiB) so subsequent
        // sequential reads hit on the client CPU with zero ext4 IPC.
        let folio_bytes = crate::file_cache::FOLIO_BYTES as u64;
        let folio_idx = offset / folio_bytes;
        let folio_base = folio_idx * folio_bytes;
        let rel = (offset - folio_base) as usize;
        let known_size = cached.logical_size.unwrap_or_else(|| self.inner.opened_metadata().size);
        // Large streaming files (e.g. Mesa's 101 MiB foz-cache read once into
        // application RAM at boot) would thrash and evict hot clean folios;
        // stream directly without duplicating into file_cache.
        let cacheable_file = known_size <= (crate::file_cache::policy().clean_limit / 2) as u64;
        let folio_want = known_size
            .saturating_sub(folio_base)
            .min(folio_bytes) as usize;
        if cacheable_file
            && !cached.has_dirty
            && rel == 0
            && output.len() >= folio_want
            && output.len() <= crate::file_cache::FOLIO_BYTES
        {
            let got = self.inner.read_at(offset, output).map_err(error)?;
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            let (final_len, can_cache_clean) =
                crate::file_cache::finish_read_miss(key, offset, output, got, cached.generation);
            if can_cache_clean && final_len > 0 && final_len <= crate::file_cache::FOLIO_BYTES {
                let page_backed = crate::folio_pool::FolioClass::for_len(final_len)
                    .and_then(|class| crate::folio_pool::alloc_for_dma(class))
                    .and_then(|mut fb| {
                        if fb.set_len(final_len) {
                            fb.as_mut_slice().copy_from_slice(&output[..final_len]);
                            Some(fb.into_folio_bytes())
                        } else {
                            None
                        }
                    });
                if let Some(fb) = page_backed {
                    crate::file_cache::put_clean_folio_bytes_if_gen(
                        key,
                        folio_idx,
                        fb,
                        cached.generation,
                    );
                } else {
                    let mut exact = alloc::vec::Vec::new();
                    if exact.try_reserve_exact(final_len).is_ok() {
                        exact.extend_from_slice(&output[..final_len]);
                        crate::file_cache::put_clean_folio_if_gen(
                            key,
                            folio_idx,
                            alloc::sync::Arc::new(exact),
                            cached.generation,
                        );
                    }
                }
            }
            return Ok(final_len);
        }
        if cacheable_file
            && !cached.has_dirty
            && folio_want > output.len()
            && rel.saturating_add(output.len()) <= crate::file_cache::FOLIO_BYTES
        {
            let alloc_len = folio_want
                .max(rel.saturating_add(output.len()))
                .min(crate::file_cache::FOLIO_BYTES);
            let mut page_folio = {
                let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                crate::folio_pool::FolioClass::for_len(alloc_len)
                    .and_then(crate::folio_pool::alloc_for_dma)
                    .and_then(|mut fb| {
                        if fb.set_len(alloc_len) {
                            Some(fb)
                        } else {
                            None
                        }
                    })
            };
            if let Some(mut folio) = page_folio.take() {
                let got = self.inner.read_at(folio_base, folio.as_mut_slice()).map_err(error)?;
                let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                let (effective_len, can_cache_clean) = crate::file_cache::finish_read_miss(
                    key,
                    folio_base,
                    folio.as_mut_slice(),
                    got,
                    cached.generation,
                );
                folio.truncate(effective_len);
                let avail = folio.len().saturating_sub(rel);
                let copy = output.len().min(avail);
                if copy > 0 {
                    output[..copy].copy_from_slice(&folio.as_slice()[rel..rel + copy]);
                }
                if can_cache_clean {
                    crate::file_cache::put_clean_folio_bytes_if_gen(
                        key,
                        folio_idx,
                        folio.into_folio_bytes(),
                        cached.generation,
                    );
                }
                return Ok(copy);
            }
            let mut buf = {
                let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                let mut v = alloc::vec::Vec::new();
                if v.try_reserve_exact(alloc_len).is_ok() {
                    v.resize(alloc_len, 0);
                    Some(v)
                } else {
                    None
                }
            };
            if let Some(mut folio) = buf.take() {
                let got = self.inner.read_at(folio_base, &mut folio).map_err(error)?;
                let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                let (effective_len, can_cache_clean) = crate::file_cache::finish_read_miss(
                    key,
                    folio_base,
                    &mut folio,
                    got,
                    cached.generation,
                );
                folio.truncate(effective_len);
                let avail = folio.len().saturating_sub(rel);
                let copy = output.len().min(avail);
                if copy > 0 {
                    output[..copy].copy_from_slice(&folio[rel..rel + copy]);
                }
                if can_cache_clean {
                    if folio.capacity() > folio.len().saturating_add(4096) {
                        folio.shrink_to_fit();
                    }
                    let arc = alloc::sync::Arc::new(folio);
                    crate::file_cache::put_clean_folio_if_gen(key, folio_idx, arc, cached.generation);
                }
                return Ok(copy);
            }
        }
        let got = self.inner.read_at(offset, output).map_err(error)?;
        let _mask = crate::ext4_channel::Mask::new(self.inner.host());
        let (final_len, _) =
            crate::file_cache::finish_read_miss(key, offset, output, got, cached.generation);
        Ok(final_len)
    }

    fn wait_for_writeback(&self) {
        let key = self.cache_key();
        while {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            crate::file_cache::is_writeback_in_flight(key)
        } {
            self.inner.notify_owner();
            self.inner.thread().yield_now();
        }
    }

    /// Flush a single writeback plan to durable ext4 JBD2 storage.
    /// Returns `Ok(true)` if at least one durable JBD2 transaction (`FLUSH + FUA`
    /// or `2 FLUSH`) committed during this plan, or `Ok(false)` if no disk
    /// mutation was needed.
    fn flush_plan(&self, plan: crate::file_cache::WritebackPlan) -> native::Result<bool> {
        let key = plan.key;
        let seconds = plan.mtime_secs;
        let nanos = plan.mtime_nanos;
        let map_fs_err = |e: aluminos_ext4::Error| match e {
            aluminos_ext4::Error::NoSpace => aluminos_filesystem::Error::NoSpace,
            aluminos_ext4::Error::Io(aluminos_block::Error::ReadOnly) => {
                aluminos_filesystem::Error::ReadOnly
            }
            other => {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: ext4-io-err op=flush_plan ino={} source={other:?}",
                    key.inode
                ));
                aluminos_filesystem::Error::Io
            }
        };
        let mut res: Result<(), aluminos_filesystem::Error> = Ok(());
        let mut committed_durable = false;
        let mut disk_size = self.inner.metadata().map_or(0, |m| m.size);
        if let Some(sz) = plan.pre_truncate {
            if sz != disk_size {
                if let Err(e) = self.inner.truncate(sz, seconds, nanos) {
                    res = Err(map_fs_err(e));
                } else {
                    disk_size = sz;
                    committed_durable = true;
                }
            }
        }
        if res.is_ok() {
            if !plan.runs.is_empty() {
                // Commit all runs + optional sparse final_size in ONE JBD2 transaction.
                let min_size = plan.final_size.filter(|&sz| sz > disk_size);
                match self.inner.write_batch(&plan.runs, min_size, seconds, nanos) {
                    Ok(_) => {
                        committed_durable = true;
                    }
                    Err(aluminos_ext4::Error::Unsupported) => {
                        // Fallback for layouts where a combined multi-run batch hits
                        // per-transaction extent limits: flush runs individually.
                        let mut max_end = disk_size;
                        for (base, bytes) in &plan.runs {
                            let mut done = 0usize;
                            while done < bytes.len() {
                                let take = (bytes.len() - done).min(aluminos_ext4::MAX_WRITE_BYTES);
                                match self.inner.write(
                                    Some(base.saturating_add(done as u64)),
                                    &bytes[done..done + take],
                                    seconds,
                                    nanos,
                                ) {
                                    Ok((n, _)) if n > 0 => {
                                        done += n;
                                        committed_durable = true;
                                    }
                                    Err(e) => {
                                        res = Err(map_fs_err(e));
                                        break;
                                    }
                                    _ => {
                                        res = Err(aluminos_filesystem::Error::Io);
                                        break;
                                    }
                                }
                            }
                            if res.is_err() {
                                break;
                            }
                            max_end = max_end.max(base.saturating_add(bytes.len() as u64));
                        }
                        if res.is_ok() {
                            if let Some(final_sz) = plan.final_size {
                                if final_sz > max_end {
                                    if let Err(e) = self.inner.truncate(final_sz, seconds, nanos) {
                                        res = Err(map_fs_err(e));
                                    } else {
                                        committed_durable = true;
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        res = Err(map_fs_err(e));
                    }
                }
            } else if let Some(final_sz) = plan.final_size {
                if final_sz > disk_size {
                    if let Err(e) = self.inner.truncate(final_sz, seconds, nanos) {
                        res = Err(map_fs_err(e));
                    } else {
                        committed_durable = true;
                    }
                }
            }
        }
        {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            crate::file_cache::finish_writeback(key, res);
            drop(plan);
        }
        res.map(|()| committed_durable).map_err(|e| match e {
            aluminos_filesystem::Error::NoSpace => Error::NoSpace,
            aluminos_filesystem::Error::ReadOnly => Error::ReadOnly,
            _ => Error::Io,
        })
    }

    pub fn write(&self, position: native::WritePosition, input: &[u8], now: Timestamp) -> native::Result<native::WriteResult> {
        if !self.access.writable() { return Err(Error::Denied) }
        let offset = match position { native::WritePosition::At(offset) => Some(offset), native::WritePosition::Append => None };
        if now.seconds < 0 || now.nanos >= 1_000_000_000 { return Err(Error::Invalid) }
        if now.seconds as u64 > 0x7fffffff { return Err(Error::Unsupported) }
        let count = input.len().min(aluminos_ext4::MAX_WRITE_BYTES);
        if let Some(offset) = offset {
            let end = offset.checked_add(count as u64).filter(|&n| n <= i64::MAX as u64).ok_or(Error::Overflow)?;
            if end > MAX_EXT4_FILE_SIZE { return Err(Error::Unsupported) }
        }
        if count == 0 {
            let next = match offset { Some(offset) => offset, None => self.metadata()?.length };
            if next > i64::MAX as u64 { return Err(Error::Overflow) }
            return Ok(native::WriteResult { bytes: 0, next })
        }
        if self.kind != FileKind::Regular {
            let (bytes, next) = self.inner.write(offset, &input[..count], now.seconds as u64, now.nanos).map_err(error)?;
            if bytes != count || next > i64::MAX as u64 { return Err(Error::Io) }
            return Ok(native::WriteResult { bytes, next })
        }

        let key = self.cache_key();
        // Backpressure: if global dirty bytes reached hard_limit, wake the ext4
        // owner and drain this inode or yield before staging more dirty memory.
        if crate::file_cache::needs_throttle() {
            self.inner.notify_owner();
            let own_plan = {
                let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                crate::file_cache::take_inode_plan(key)
            };
            if let Some(plan) = own_plan {
                self.flush_plan(plan)?;
            } else {
                for _ in 0..64 {
                    if !crate::file_cache::needs_throttle() {
                        break;
                    }
                    self.inner.notify_owner();
                    self.inner.thread().yield_now();
                }
            }
        }

        let known = {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            crate::file_cache::known_logical_size(key)
        };
        let disk_size = match known {
            Some(sz) => sz,
            None => self.inner.metadata().map_err(error)?.size,
        };
        let now_ns = self.inner.host().now_ns();
        let mtime_secs = now.seconds as u64;
        let mtime_nanos = now.nanos;
        let (next, should_wake) = match offset {
            Some(off) => {
                let wake = {
                    let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                    crate::file_cache::stage_write_timed(
                        key,
                        off,
                        &input[..count],
                        Some(disk_size),
                        now_ns,
                        mtime_secs,
                        mtime_nanos,
                    )
                };
                (off + count as u64, wake)
            }
            None => {
                let max_end = MAX_EXT4_FILE_SIZE.min(i64::MAX as u64);
                let staged = {
                    let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                    crate::file_cache::stage_append(
                        key,
                        &input[..count],
                        disk_size,
                        now_ns,
                        mtime_secs,
                        mtime_nanos,
                        max_end,
                    )
                };
                staged.ok_or(Error::Overflow)?
            }
        };
        crate::ext4_channel::record_written_bytes(count);
        if should_wake {
            self.inner.notify_owner();
        }
        Ok(native::WriteResult { bytes: count, next })
    }
    pub fn truncate(&self, size: u64, now: Timestamp) -> native::Result<()> {
        if !self.access.writable() { return Err(Error::Denied) }
        if now.seconds < 0 || now.nanos >= 1_000_000_000 { return Err(Error::Invalid) }
        if size > MAX_EXT4_FILE_SIZE || now.seconds as u64 > 0x7fffffff { return Err(Error::Unsupported) }
        if self.kind == FileKind::Regular {
            let key = self.cache_key();
            // W4: serialize against in-flight writeback and never invert write+truncate order.
            self.wait_for_writeback();
            let unlinked = {
                let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                crate::file_cache::is_unlinked(key)
            };
            if unlinked {
                let now_ns = self.inner.host().now_ns();
                {
                    let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                    crate::file_cache::truncate(key, size, now_ns);
                }
                return self.inner.truncate(size, now.seconds as u64, now.nanos).map_err(error);
            }
            {
                let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                crate::file_cache::trim_dirty_tail(key, size);
            }
            loop {
                let plan = {
                    let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                    crate::file_cache::take_inode_plan(key)
                };
                let Some(plan) = plan else { break };
                let _ = self.flush_plan(plan)?;
            }
            self.inner.truncate(size, now.seconds as u64, now.nanos).map_err(error)?;
            {
                let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                crate::file_cache::discard(key);
                crate::vfs_cache::invalidate_inode(self.mount_id, self.inode);
            }
            return Ok(());
        }
        self.inner.truncate(size, now.seconds as u64, now.nanos).map_err(error)
    }
    pub fn sync(&self, data_only: bool) -> native::Result<()> {
        if self.kind == FileKind::Regular {
            let key = self.cache_key();
            // W2(b): Wait for any in-flight background writeback without duplicating.
            self.wait_for_writeback();
            // W2(a): Flush any remaining dirty runs synchronously in batched JBD2 commits.
            let mut flushed_durable = false;
            loop {
                let plan = {
                    let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                    crate::file_cache::take_inode_plan(key)
                };
                let Some(plan) = plan else { break };
                flushed_durable |= self.flush_plan(plan)?;
            }
            // W2(c): Explicit device sync barrier when no durable JBD2 commit
            // just executed above (JBD2 write_batch/write/truncate already
            // complete with FLUSH + FUA on NVMe / 2 FLUSH on non-FUA media).
            if !flushed_durable {
                self.inner.sync(data_only).map_err(error)?;
            }
            // W5: Report any earlier asynchronous writeback error once per handle.
            let err = {
                let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                crate::file_cache::check_errseq(key, self.errseq_seen.get())
            };
            if let Some((new_seq, fs_err)) = err {
                self.errseq_seen.set(new_seq);
                return Err(match fs_err {
                    aluminos_filesystem::Error::NoSpace => Error::NoSpace,
                    aluminos_filesystem::Error::ReadOnly => Error::ReadOnly,
                    _ => Error::Io,
                });
            }
            return Ok(());
        }
        self.inner.sync(data_only).map_err(error)
    }
}
fn mutation_time(now: Timestamp) -> native::Result<(u64,u32)> {
    if now.seconds<0 || now.nanos>=1_000_000_000 { return Err(Error::Invalid) }
    Ok((now.seconds as u64,now.nanos))
}
fn error(source: aluminos_ext4::Error) -> Error {
    use aluminos_ext4::Error as Ext4;
    match source {
        Ext4::Denied => Error::Denied, Ext4::NotDirectory => Error::NotDirectory, Ext4::NotFound => Error::Missing, Ext4::Exists => Error::AlreadyExists,
        Ext4::NotEmpty => Error::DirectoryNotEmpty, Ext4::NoSpace => Error::NoSpace,
        Ext4::TooManyLinks => Error::TooManyLinks, Ext4::SymlinkLoop => Error::SymlinkLoop,
        Ext4::NotSymlink => Error::Invalid,
        Ext4::Unsupported => Error::Unsupported,
        Ext4::Io(aluminos_block::Error::Resources) => Error::Exhausted,
        Ext4::Io(aluminos_block::Error::ReadOnly) => Error::ReadOnly,
        Ext4::Io(aluminos_block::Error::Busy) => Error::Busy,
        // A failed durability operation is not a safely retryable timeout.
        Ext4::Io(_) | Ext4::Corrupt | Ext4::State | Ext4::RecoveryRequired => {
            crate::application_runtime::log_line(format_args!("AluminOS: ext4-io-err source={source:?}"));
            Error::Io
        }
    }
}

enum DirectoryInner<'h> {
    Live(crate::ext4_channel::DirectorySnapshot<'h>),
    Cached {
        host: &'h crate::acpi_host::BootstrapHost,
        entries: Option<alloc::sync::Arc<[crate::vfs_cache::CachedDirEntry]>>,
    },
}

/// Names and inode identities remain owned after closing the source directory.
pub struct Directory<'h>(DirectoryInner<'h>);
impl Drop for Directory<'_> {
    fn drop(&mut self) {
        if let DirectoryInner::Cached { host, entries } = &mut self.0 {
            let _mask = crate::ext4_channel::Mask::new(host);
            drop(entries.take());
        }
    }
}
fn directory_kind(kind: u8) -> native::Result<FileKind> {
    match kind { 1 => Ok(FileKind::Regular), 2 => Ok(FileKind::Directory), 7 => Ok(FileKind::Symlink), _ => Err(Error::Unsupported) }
}
fn cached_entry_kind(kind: crate::vfs_cache::EntryKind) -> FileKind {
    match kind {
        crate::vfs_cache::EntryKind::Regular => FileKind::Regular,
        crate::vfs_cache::EntryKind::Directory => FileKind::Directory,
        crate::vfs_cache::EntryKind::Symlink => FileKind::Symlink,
    }
}
impl native::DirectorySnapshot for Directory<'_> {
    fn len(&self) -> usize {
        match &self.0 {
            DirectoryInner::Live(snapshot) => snapshot.len(),
            DirectoryInner::Cached { entries, .. } => entries.as_deref().map_or(0, |e| e.len()),
        }
    }
    fn entry(&self, index: usize) -> Option<native::DirectoryEntry<'_>> {
        match &self.0 {
            DirectoryInner::Live(snapshot) => {
                let entry = snapshot.entry(index)?;
                Some(native::DirectoryEntry { object: u64::from(entry.inode), kind: directory_kind(entry.file_type).ok()?, name: &entry.name })
            }
            DirectoryInner::Cached { entries, .. } => {
                let entry = entries.as_deref()?.get(index)?;
                Some(native::DirectoryEntry { object: u64::from(entry.inode), kind: cached_entry_kind(entry.kind), name: entry.name.as_bytes() })
            }
        }
    }
}
