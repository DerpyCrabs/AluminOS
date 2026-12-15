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
        stored: Some(StoredMetadata { created: source.created.map(time).transpose()?, owner: source.uid, group: source.gid, mode: source.mode & 0o7777, allocated_sectors: source.sectors }),
        accessed: time(source.accessed)?, modified: time(source.modified)?, changed: time(source.changed)? })
}

// Per-boot inode generation source, not a persistent global identity.
static NEXT_GENERATION:core::sync::atomic::AtomicU32=core::sync::atomic::AtomicU32::new(1);

#[repr(align(64))]
struct OpenCpuStats {
    lazy: core::sync::atomic::AtomicU64,
    direct_inode: core::sync::atomic::AtomicU64,
    slow_ipc: core::sync::atomic::AtomicU64,
}
impl OpenCpuStats {
    const fn new() -> Self {
        Self {
            lazy: core::sync::atomic::AtomicU64::new(0),
            direct_inode: core::sync::atomic::AtomicU64::new(0),
            slow_ipc: core::sync::atomic::AtomicU64::new(0),
        }
    }
}
static OPEN_CPU_STATS: [OpenCpuStats; 64] = [const { OpenCpuStats::new() }; 64];

#[inline]
fn open_cpu_stats() -> &'static OpenCpuStats {
    let idx = crate::arch::runtime::current_cpu_index().unwrap_or(0) & 63;
    &OPEN_CPU_STATS[idx]
}

pub fn open_stats_snapshot() -> (u64, u64, u64) {
    let mut lazy = 0u64;
    let mut di = 0u64;
    let mut slow = 0u64;
    for c in &OPEN_CPU_STATS {
        lazy = lazy.saturating_add(c.lazy.load(core::sync::atomic::Ordering::Relaxed));
        di = di.saturating_add(c.direct_inode.load(core::sync::atomic::Ordering::Relaxed));
        slow = slow.saturating_add(c.slow_ipc.load(core::sync::atomic::Ordering::Relaxed));
    }
    (lazy, di, slow)
}

fn writable_journal() -> native::Result<()> {
    if crate::derpl_bridge::vj_read().aborted { Err(Error::ReadOnly) } else { Ok(()) }
}

/// Both parent identities are pinned by the channel before reservation. The
/// ticket covers preparation, directory growth, the owner RPC and publication.
struct NamespaceReservation(u64);

impl NamespaceReservation {
    fn acquire(first: u32, last: u32) -> native::Result<Self> {
        let pair = crate::derpl_bridge::vj_order(u64::from(first), u64::from(last));
        let ticket = crate::derpl_bridge::vj_reserve(pair.first, pair.last);
        if ticket == 0 {
            writable_journal()?;
            return Err(Error::Busy);
        }
        Ok(Self(ticket))
    }
}

impl Drop for NamespaceReservation {
    fn drop(&mut self) {
        if !crate::derpl_bridge::vj_release(self.0) {
            crate::derpl_bridge::vj_io_failure();
        }
    }
}

// Use the same epoch for both names and the replaced inode. Publish the inode
// and directory-tree invalidation even if a cached type predates the owner RPC.
fn invalidate_namespace() -> native::Result<()> {
    if !crate::derpl_bridge::vj_epoch_bump(7) {
        crate::derpl_bridge::vj_io_failure();
        return Err(Error::Io);
    }
    // Rust publishes each ledger epoch plus one (zero means uninitialized).
    // Leave room for the cache-specific publication bumps as well.
    let epochs = crate::derpl_bridge::vj_epoch_read();
    if epochs.dcache.max(epochs.icache).max(epochs.dircache) >= u64::MAX - 1 {
        crate::derpl_bridge::vj_io_failure();
        return Err(Error::Io);
    }
    crate::vfs_cache::bump_icache_epoch();
    Ok(())
}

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
        if options.create || options.truncate || options.access.writable() { writable_journal()?; }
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
        writable_journal()?;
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
        let inner=parent.create_open_checked(name,create,aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:3}).map_err(|e| error(e))?;
        let mount_id = inner.mount_id();
        let stat = inner.opened_metadata();
        let new_inode = stat.inode;
        {
            let _mask = crate::ext4_channel::Mask::new(inner.host());
            let fc_key = crate::file_cache::InodeKey::new(mount_id, new_inode);
            crate::file_cache::discard_for_new_inode(fc_key, stat.generation);
            crate::vfs_cache::on_create(mount_id, parent_inode, name.as_bytes(), Some(new_inode));
        }
        // Creation authorizes this initial handle independently of the new
        // inode's mode. Future opens still undergo the owner's DAC checks.
        let file = File::adopt(inner,self.storage,options.access,opened_grants(options.permissions.owner,options.access))?;
        {
            let _mask = crate::ext4_channel::Mask::new(file.inner.host());
            let fc_key = crate::file_cache::InodeKey::new(mount_id, new_inode);
            crate::file_cache::seed_known_size(fc_key, stat.size);
            if let Some(kind) = crate::vfs_cache::EntryKind::from_mode(stat.mode) {
                let ns_gen = crate::vfs_cache::namespace_gen();
                let ic_epoch = crate::vfs_cache::icache_epoch();
                let fc_gen = crate::file_cache::inode_generation(fc_key);
                crate::vfs_cache::put_inode_if_gen(mount_id, stat, fc_gen, ns_gen, ic_epoch);
                crate::vfs_cache::put_dentry_if_gen(
                    mount_id,
                    parent_inode,
                    name.as_bytes(),
                    crate::vfs_cache::DcacheValue::Positive { inode: new_inode, kind },
                    ns_gen,
                );
            }
        }
        Ok(file)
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
        let created_gen = create.as_ref().ok().map(|c| c.generation);
        let result = parent.open_or_create_checked(name,create,self.access(options)?,options.follow_links);
        if allow_create {
            if let Ok(ref inner) = result {
                let _mask = crate::ext4_channel::Mask::new(host);
                let stat = inner.opened_metadata();
                if created_gen == Some(stat.generation) {
                    let fc_key = crate::file_cache::InodeKey::new(mount_id, stat.inode);
                    crate::file_cache::discard_for_new_inode(fc_key, stat.generation);
                }
                crate::vfs_cache::on_create(mount_id, parent_inode, name.as_bytes(), Some(stat.inode));
            }
        }
        let file = self.finish(result,options,now)?;
        if allow_create {
            let _mask = crate::ext4_channel::Mask::new(host);
            let stat = file.inner.opened_metadata();
            let fc_key = crate::file_cache::InodeKey::new(mount_id, stat.inode);
            let is_reg = (stat.mode & 0xf000) == 0x8000;
            if is_reg && stat.size == 0 && !crate::file_cache::is_dirty(fc_key) && !crate::file_cache::is_writeback_in_flight(fc_key) {
                crate::file_cache::seed_known_size(fc_key, 0);
            }
            if let Some(kind) = crate::vfs_cache::EntryKind::from_mode(stat.mode) {
                let ns_gen = crate::vfs_cache::namespace_gen();
                let ic_epoch = crate::vfs_cache::icache_epoch();
                let fc_gen = if is_reg {
                    crate::file_cache::inode_generation(fc_key)
                } else {
                    0
                };
                if !is_reg || (!crate::file_cache::is_dirty(fc_key) && !crate::file_cache::is_writeback_in_flight(fc_key)) {
                    crate::vfs_cache::put_inode_if_gen(mount_id, stat, fc_gen, ns_gen, ic_epoch);
                }
                crate::vfs_cache::put_dentry_if_gen(
                    mount_id,
                    parent_inode,
                    name.as_bytes(),
                    crate::vfs_cache::DcacheValue::Positive { inode: stat.inode, kind },
                    ns_gen,
                );
            }
        }
        Ok(file)
    }
    fn maybe_wake_for_pending(&self) {
        let count = crate::vfs_cache::pending_namespace_count();
        if count == 1 || count >= (crate::vfs_cache::MAX_PENDING_NODES * 3) / 4 {
            self.channel.notify_owner(self.thread);
        }
    }
    fn materialize_all_if_pending(&self) -> native::Result<()> {
        if crate::vfs_cache::has_pending_namespace() {
            self.channel
                .materialize_all_pending(self.thread)
                .map_err(|e| error(e))?;
        }
        Ok(())
    }
    fn try_open_existing_virtual(
        &self,
        stat: aluminos_ext4::Metadata,
        options: native::OpenOptions,
        now: Timestamp,
    ) -> native::Result<Option<File<'c, 'h>>> {
        let mount_id = self.channel.mount_id();
        let grants = self.grants(stat);
        if (options.access.readable() && !grants.read)
            || (options.access.writable() && !grants.write)
        {
            return Err(Error::Denied);
        }
        let kind = metadata(stat, self.storage, grants)?.kind;
        if options.directory && kind != FileKind::Directory {
            return Err(Error::NotDirectory);
        }
        if kind == FileKind::Directory && (options.access.writable() || options.truncate) {
            return Err(Error::IsDirectory);
        }
        // Regular files track open handles in 64-way sharded `file_cache` (zero
        // `PENDING_NS` lock on parallel open/read/close). Directories still use
        // `PENDING_NS::open_handles` so `rmdir` rejects open virtual directories.
        if kind == FileKind::Directory {
            let opened = {
                let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                crate::vfs_cache::on_virtual_open(mount_id, stat.inode)
            };
            if !opened {
                return Ok(None);
            }
        }
        let inner = match self.channel.open_lazy_virtual(self.thread, stat) {
            Ok(inner) => inner,
            Err(e) => {
                if kind == FileKind::Directory {
                    let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                    crate::vfs_cache::on_virtual_close(mount_id, stat.inode);
                }
                return Err(error(e));
            }
        };
        let mut opts_no_excl = options;
        opts_no_excl.create = false;
        opts_no_excl.exclusive = false;
        let file = File::open_with_metadata(
            inner,
            self.storage,
            opts_no_excl,
            opened_grants(grants, options.access),
            now,
            stat,
        )?;
        if kind == FileKind::Regular {
            // Verify the virtual inode was not concurrently unlinked before
            // `file_cache::on_open_with_gen` incremented `open_handles`.
            let still_present = {
                let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                crate::vfs_cache::get_inode(mount_id, stat.inode).is_some()
            };
            if !still_present {
                drop(file);
                return Ok(None);
            }
        }
        Ok(Some(file))
    }
    pub fn create_directory(&self,path:&str,permissions:CreationPermissions,now:Timestamp)->native::Result<()>{
        let options=self.creation_inode(permissions,0x4000,now)?;
        let (prefix,name)=Self::parent_name(path,true)?;
        let access=aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:1};
        let mount_id = self.channel.mount_id();
        let mut parent_cached = self.ensure_path_cached_meta(prefix, true);
        if self.channel.is_open_for(self.thread) {
            if let Some(parent_stat) = parent_cached {
                let now_ns = self.channel.host().now_ns();
                let dir_ts = aluminos_ext4::Timestamp {
                    seconds: options.seconds as i64,
                    nanoseconds: options.nanoseconds,
                };
                let vres = {
                    let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                    crate::ext4_service::create_virtual(mount_id, parent_stat.inode, name.as_bytes(), true, || {
                        crate::vfs_cache::try_create_virtual(
                            mount_id,
                            parent_stat.inode,
                            parent_stat,
                            name.as_bytes(),
                            crate::vfs_cache::EntryKind::Directory,
                            options.mode & 0o7777,
                            self.uid,
                            self.gid,
                            now_ns,
                            dir_ts,
                            false,
                            true,
                        )
                    })
                };
                match vres {
                    Some(Ok(_)) => {
                        self.maybe_wake_for_pending();
                        return Ok(());
                    }
                    Some(Err(e)) => return Err(map_pending_error(e)),
                    None => {
                        if crate::file_cache::is_virtual_inode(parent_stat.inode) {
                            let _ = self
                                .channel
                                .materialize_virtual_inode(self.thread, parent_stat.inode)
                                .map_err(|e| error(e))?;
                            parent_cached = self.ensure_path_cached_meta(prefix, true);
                        }
                    }
                }
            } else {
                self.materialize_all_if_pending()?;
            }
        }
        let inode = self
            .channel
            .create_directory_path_checked(self.thread, prefix, name, options, access)
            .map_err(|e| error(e))?;
        let parent_cached = parent_cached.or_else(|| self.ensure_path_cached_meta(prefix, true));
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        if let Some(parent_stat) = parent_cached {
            crate::vfs_cache::on_create_with_kind(
                mount_id,
                parent_stat.inode,
                name.as_bytes(),
                inode,
                crate::vfs_cache::EntryKind::Directory,
            );
            let ns_gen = crate::vfs_cache::namespace_gen();
            let dir_ts = aluminos_ext4::Timestamp {
                seconds: options.seconds as i64,
                nanoseconds: options.nanoseconds,
            };
            let (dir_mode, dir_gid) = if parent_stat.mode & 0o2000 != 0 {
                (options.mode | 0o2000, parent_stat.gid)
            } else {
                (options.mode, options.gid)
            };
            let dir_meta = aluminos_ext4::Metadata {
                inode,
                generation: options.generation,
                mode: dir_mode,
                uid: options.uid,
                gid: dir_gid,
                links: 2,
                size: 4096,
                sectors: 8,
                accessed: dir_ts,
                modified: dir_ts,
                changed: dir_ts,
                created: Some(dir_ts),
            };
            let ic_epoch_now = crate::vfs_cache::icache_epoch();
            crate::vfs_cache::put_inode_if_gen(mount_id, dir_meta, 0, ns_gen, ic_epoch_now);
            crate::vfs_cache::put_dentry_if_gen(
                mount_id,
                parent_stat.inode,
                name.as_bytes(),
                crate::vfs_cache::DcacheValue::Positive {
                    inode,
                    kind: crate::vfs_cache::EntryKind::Directory,
                },
                ns_gen,
            );
            // Newly created directory is authoritatively empty on disk; seed
            // DIRCACHE so immediate child creations can run via VFS write-back.
            crate::vfs_cache::put_dir_if_gen(
                mount_id,
                inode,
                alloc::sync::Arc::from([]),
                ns_gen,
            );
        } else {
            crate::vfs_cache::bump_namespace_gen();
            crate::vfs_cache::invalidate_inode(mount_id, inode);
        }
        Ok(())
    }
    pub fn relative_create_directory(&self,parent:&File<'c,'h>,path:&str,permissions:CreationPermissions,now:Timestamp)->native::Result<()>{
        if parent.storage!=self.storage||!parent.inner.belongs_to(self.channel){return Err(Error::Denied)}
        parent.directory_authority(false)?;
        self.materialize_all_if_pending()?;
        let options=self.creation_inode(permissions,0x4000,now)?;let (prefix,name)=Self::parent_name(path,false)?;
        let access=aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:1};
        let parent=parent.inner.open_relative_checked(prefix,aluminos_ext4::OpenKind::Directory,true,access).map_err(|e| error(e))?;
        let parent_inode = parent.opened_metadata().inode;
        let inode = parent.create_checked(name,options,access).map_err(|e| error(e))?;
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        let mount_id = self.channel.mount_id();
        crate::vfs_cache::on_create(mount_id, parent_inode, name.as_bytes(), Some(inode));
        let ns_gen = crate::vfs_cache::namespace_gen();
        crate::vfs_cache::put_dentry_if_gen(
            mount_id,
            parent_inode,
            name.as_bytes(),
            crate::vfs_cache::DcacheValue::Positive {
                inode,
                kind: crate::vfs_cache::EntryKind::Directory,
            },
            ns_gen,
        );
        crate::vfs_cache::put_dir_if_gen(
            mount_id,
            inode,
            alloc::sync::Arc::from([]),
            ns_gen,
        );
        Ok(())
    }
    pub fn readlink(&self,path:&str,output:&mut[u8])->native::Result<usize>{
        // Fast path: 99.9% of Linux readlink() calls come from fs::canonicalize()
        // probing regular files/directories (EINVAL) or missing paths (ENOENT).
        // First check the per-CPU verified directory-prefix cache (zero shared locks),
        // then fall back to path_metadata() in vfs_cache.
        if self.channel.is_open_for(self.thread)
            && crate::vfs_cache::is_cached_dir_prefix(
                self.channel.mount_id(),
                crate::vfs_cache::EXT4_ROOT_INODE,
                path,
                self.uid,
                self.gid,
            )
        {
            return Err(Error::Invalid);
        }
        match self.path_metadata(path, false) {
            Ok(meta) if meta.kind != FileKind::Symlink => return Err(Error::Invalid),
            Err(Error::Missing) => return Err(Error::Missing),
            Err(Error::NotDirectory) => return Err(Error::NotDirectory),
            _ => {}
        }
        self.materialize_all_if_pending()?;
        let (prefix,name)=Self::parent_name(path,true)?;
        let access=aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:1};
        let parent=self.channel.open_owned_checked(self.thread,prefix,aluminos_ext4::OpenKind::Directory,true,access).map_err(|e| error(e))?;
        parent.readlink_checked(name,output,access).map_err(|e| error(e))
    }
    pub fn relative_readlink(&self,parent:&File<'c,'h>,path:&str,output:&mut[u8])->native::Result<usize>{
        if parent.storage!=self.storage||!parent.inner.belongs_to(self.channel){return Err(Error::Denied)}
        parent.directory_authority(false)?;
        match self.relative_metadata(parent, path, false) {
            Ok(meta) if meta.kind != FileKind::Symlink => return Err(Error::Invalid),
            Err(Error::Missing) => return Err(Error::Missing),
            Err(Error::NotDirectory) => return Err(Error::NotDirectory),
            _ => {}
        }
        self.materialize_all_if_pending()?;
        let (prefix,name)=Self::parent_name(path,false)?;
        let access=aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:1};
        let parent=parent.inner.open_relative_checked(prefix,aluminos_ext4::OpenKind::Directory,true,access).map_err(|e| error(e))?;
        parent.readlink_checked(name,output,access).map_err(|e| error(e))
    }
    fn chmod_mode(&self,p:CreationPermissions)->native::Result<u16>{
        writable_journal()?;
        if !self.maximum.write||[p.owner,p.group,p.other].iter().any(|g|g.read&&!self.maximum.read||g.write&&!self.maximum.write||g.execute&&!self.maximum.execute){return Err(Error::Denied)}
        let bits=|g:Permissions|u16::from(g.read)*4|u16::from(g.write)*2|u16::from(g.execute);
        Ok((bits(p.owner)<<6)|(bits(p.group)<<3)|bits(p.other))
    }
    pub fn chmod_file(&self,file:&File<'c,'h>,p:CreationPermissions,now:Timestamp)->native::Result<()>{
        if file.storage!=self.storage||!file.inner.belongs_to(self.channel){return Err(Error::Denied)}
        let mode=self.chmod_mode(p)?;let (seconds,nanos)=mutation_time(now)?;
        file.inner.chmod(self.uid,mode,seconds,nanos).map_err(|e|if e==aluminos_ext4::Error::Denied{Error::NotOwner}else{error(e)})?;
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        crate::vfs_cache::on_chmod(file.mount_id, file.live_inode());
        Ok(())
    }
    pub fn chmod_path(&self,parent:Option<&File<'c,'h>>,path:&str,p:CreationPermissions,now:Timestamp)->native::Result<()>{
        self.materialize_all_if_pending()?;
        let mode=self.chmod_mode(p)?;let (seconds,nanos)=mutation_time(now)?;
        let access=aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:0};
        let file=if let Some(parent)=parent{
            if parent.storage!=self.storage||!parent.inner.belongs_to(self.channel){return Err(Error::Denied)}
            parent.directory_authority(false)?;
            parent.inner.open_relative_checked(path,aluminos_ext4::OpenKind::Any,true,access)
        }else{self.channel.open_owned_checked(self.thread,path,aluminos_ext4::OpenKind::Any,true,access)}.map_err(|e| error(e))?;
        file.chmod(self.uid,mode,seconds,nanos).map_err(|e|if e==aluminos_ext4::Error::Denied{Error::NotOwner}else{error(e)})?;
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        crate::vfs_cache::on_chmod(file.mount_id(), file.opened_metadata().inode);
        Ok(())
    }
    pub fn remove(&self,path:&str,directory:bool,now:Timestamp)->native::Result<()>{
        writable_journal()?;
        if !self.maximum.write{return Err(Error::Denied)}
        let (seconds,nanos)=mutation_time(now)?;let (prefix,name)=Self::parent_name(path,true)?;
        let access=aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:3};
        let mount_id = self.channel.mount_id();
        let parent_meta = self.ensure_path_cached_meta(prefix, true);
        if self.channel.is_open_for(self.thread) && crate::vfs_cache::has_pending_namespace() {
            if let Some(pstat) = parent_meta {
                let _reservation = NamespaceReservation::acquire(pstat.inode, pstat.inode)?;
                let ts = aluminos_ext4::Timestamp {
                    seconds: seconds as i64,
                    nanoseconds: nanos,
                };
                loop {
                    let vres = {
                        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                        crate::ext4_service::remove_virtual(|| {
                            crate::vfs_cache::try_remove_virtual(
                                mount_id,
                                pstat.inode,
                                pstat,
                                name.as_bytes(),
                                directory,
                                self.uid,
                                self.gid,
                                ts,
                            )
                        })
                    };
                    match vres {
                        Some(Ok(removed)) => {
                            let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                            invalidate_namespace()?;
                            let fc_key = crate::file_cache::InodeKey::new(mount_id, removed.vino);
                            if removed.discard_cache_now {
                                crate::file_cache::discard(fc_key);
                            } else {
                                crate::file_cache::mark_unlinked(fc_key);
                            }
                            return Ok(());
                        }
                        Some(Err(crate::vfs_cache::VfsPendingError::BusyMaterializing)) => {
                            self.thread.yield_now();
                            continue;
                        }
                        Some(Err(e)) => return Err(map_pending_error(e)),
                        None => break,
                    }
                }
                if crate::file_cache::is_virtual_inode(pstat.inode) {
                    // Virtual directory has no on-disk children; not found in
                    // PendingNamespace means authoritative Missing.
                    return Err(Error::Missing);
                }
                if directory {
                    let has_vchildren = {
                        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                        match crate::vfs_cache::resolve_path_traversal(
                            mount_id, pstat.inode, name, false, false, self.uid, self.gid,
                        ) {
                            crate::vfs_cache::ResolveOutcome::Hit(hit) => {
                                crate::vfs_cache::has_virtual_children(mount_id, hit.meta.inode)
                            }
                            _ => false,
                        }
                    };
                    if has_vchildren {
                        return Err(Error::DirectoryNotEmpty);
                    }
                }
            } else {
                self.materialize_all_if_pending()?;
            }
        }
        // The root has a fixed identity. Pin other directories so the checked
        // removal cannot re-resolve to a different parent after reservation.
        let parent = if prefix == "/" {
            None
        } else {
            Some(self.channel.open_owned_checked(
                self.thread, prefix, aluminos_ext4::OpenKind::Directory, true, access,
            ).map_err(error)?)
        };
        let parent_inode = parent.as_ref().map_or(crate::vfs_cache::EXT4_ROOT_INODE, |p| p.opened_metadata().inode);
        let _reservation = NamespaceReservation::acquire(parent_inode, parent_inode)?;
        let prep = {
            let _mask = crate::ext4_channel::Mask::new(self.channel.host());
            crate::vfs_cache::on_remove_prepare(mount_id, parent_inode, name.as_bytes())
        };
        let removed_ino = match &parent {
            Some(parent) => parent.remove_checked(name, directory, seconds, nanos, access),
            None => self.channel.remove_path_checked(self.thread, prefix, name, directory, seconds, nanos, access),
        }.map_err(error)?;
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        invalidate_namespace()?;
        crate::vfs_cache::on_remove_commit_inode(mount_id, parent_inode, name.as_bytes(), removed_ino, prep);
        Ok(())
    }
    pub fn relative_remove(&self,parent:&File<'c,'h>,path:&str,directory:bool,now:Timestamp)->native::Result<()>{
        writable_journal()?;
        if !self.maximum.write||parent.storage!=self.storage||!parent.inner.belongs_to(self.channel){return Err(Error::Denied)}
        parent.directory_authority(false)?;
        self.materialize_all_if_pending()?;
        let (seconds,nanos)=mutation_time(now)?;let (prefix,name)=Self::parent_name(path,false)?;
        let access=aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:3};
        let parent=parent.inner.open_relative_checked(prefix,aluminos_ext4::OpenKind::Directory,true,access).map_err(|e| error(e))?;
        let parent_inode = parent.opened_metadata().inode;
        let mount_id = self.channel.mount_id();
        let _reservation = NamespaceReservation::acquire(parent_inode, parent_inode)?;
        let prep = {
            let _mask = crate::ext4_channel::Mask::new(self.channel.host());
            crate::vfs_cache::on_remove_prepare(mount_id, parent_inode, name.as_bytes())
        };
        let removed_ino = parent.remove_checked(name,directory,seconds,nanos,access).map_err(|e| error(e))?;
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        invalidate_namespace()?;
        crate::vfs_cache::on_remove_commit_inode(mount_id, parent_inode, name.as_bytes(), removed_ino, prep);
        Ok(())
    }
    /// None selects an absolute path; Some anchors a relative path at an owned
    /// directory. Both parents are pinned before one checked owner transaction.
    pub fn rename(&self,source:Option<&File<'c,'h>>,old:&str,destination:Option<&File<'c,'h>>,new:&str,now:Timestamp)->native::Result<()>{
        writable_journal()?;
        if !self.maximum.write{return Err(Error::Denied)}
        self.materialize_all_if_pending()?;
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
        let same_parent = source.is_none() && destination.is_none() && old_prefix == new_prefix;
        let src_dir = open(source, old_prefix).map_err(|e| error(e))?;
        let dst_dir_owned = if same_parent {
            None
        } else {
            Some(open(destination, new_prefix).map_err(|e| error(e))?)
        };
        let dst_dir = dst_dir_owned.as_ref().unwrap_or(&src_dir);
        let src_inode = src_dir.opened_metadata().inode;
        let dst_inode = dst_dir.opened_metadata().inode;
        let mount_id = self.channel.mount_id();
        let _reservation = NamespaceReservation::acquire(src_inode, dst_inode)?;
        let prep = {
            let _mask = crate::ext4_channel::Mask::new(self.channel.host());
            crate::vfs_cache::on_rename_prepare(mount_id, src_inode, old_name.as_bytes(), dst_inode, new_name.as_bytes())
        };
        let rename_res = match src_dir.rename_checked(old_name, dst_dir, new_name, seconds, nanos, access) {
            Err(aluminos_ext4::Error::Unsupported)
                if self.grow_directory_for_insert(dst_dir, seconds, nanos, access) =>
            {
                src_dir.rename_checked(old_name, dst_dir, new_name, seconds, nanos, access)
            }
            other => other,
        };
        let inodes = rename_res.map_err(|e| error(e))?;
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        invalidate_namespace()?;
        crate::vfs_cache::on_rename_commit_inodes(
            mount_id,
            src_inode,
            old_name.as_bytes(),
            dst_inode,
            new_name.as_bytes(),
            inodes,
            prep,
            false,
        );
        Ok(())
    }
    pub fn link(&self, old: &str, new: &str, now: Timestamp) -> native::Result<()> {
        writable_journal()?;
        if !self.maximum.write {
            return Err(Error::Denied);
        }
        self.materialize_all_if_pending()?;
        let (seconds, nanos) = mutation_time(now)?;
        let access = aluminos_ext4::OpenAccess { uid: self.uid, gid: self.gid, requested: 3 };
        let (old_prefix, old_name) = Self::parent_name(old, true)?;
        let (new_prefix, new_name) = Self::parent_name(new, true)?;
        let src_dir = self
            .channel
            .open_owned_checked(self.thread, old_prefix, aluminos_ext4::OpenKind::Directory, true, aluminos_ext4::OpenAccess { requested: 1, ..access })
            .map_err(|e| error(e))?;
        let same_parent = old_prefix == new_prefix;
        let dst_dir_owned = if same_parent {
            None
        } else {
            Some(
                self.channel
                    .open_owned_checked(self.thread, new_prefix, aluminos_ext4::OpenKind::Directory, true, access)
                    .map_err(|e| error(e))?,
            )
        };
        let dst_dir = dst_dir_owned.as_ref().unwrap_or(&src_dir);
        let src_inode = src_dir.opened_metadata().inode;
        let dst_inode = dst_dir.opened_metadata().inode;
        let mount_id = self.channel.mount_id();
        let prep = {
            let _mask = crate::ext4_channel::Mask::new(self.channel.host());
            crate::vfs_cache::on_link_prepare(mount_id, src_inode, old_name.as_bytes())
        };
        let link_res = match src_dir.link(old_name, dst_dir, new_name, seconds, nanos) {
            Err(aluminos_ext4::Error::Unsupported)
                if self.grow_directory_for_insert(dst_dir, seconds, nanos, access) =>
            {
                src_dir.link(old_name, dst_dir, new_name, seconds, nanos)
            }
            other => other,
        };
        let target_ino = link_res.map_err(|e| error(e))?;
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        crate::vfs_cache::on_link_commit_inode(mount_id, dst_inode, new_name.as_bytes(), target_ino, prep);
        Ok(())
    }
    fn grow_directory_for_insert(
        &self,
        destination: &crate::ext4_channel::File<'c, 'h>,
        seconds: u64,
        nanos: u32,
        access: aluminos_ext4::OpenAccess,
    ) -> bool {
        let Ok(stat) = destination.metadata() else {
            return false;
        };
        if stat.mode & 0xf000 != 0x4000 || stat.size >= 64 * 4096 {
            return false;
        }
        let Ok(generation) = NEXT_GENERATION.try_update(
            core::sync::atomic::Ordering::Relaxed,
            core::sync::atomic::Ordering::Relaxed,
            |n| n.checked_add(1),
        ) else {
            return false;
        };
        // Use a maximum-length (255-byte, rec_len=264) sentinel name so that if
        // `new_name` (length <= 255) could not fit in any existing block gap,
        // this sentinel is mathematically guaranteed not to fit either and
        // therefore triggers `Create`'s directory-growth transaction.
        let mut name_buf = [b'_'; 255];
        let prefix = b".__dirgrow_";
        name_buf[..prefix.len()].copy_from_slice(prefix);
        let mut pos = prefix.len();
        for shift in (0..8).rev() {
            let nib = ((generation >> (shift * 4)) & 0xf) as u8;
            name_buf[pos] = if nib < 10 { b'0' + nib } else { b'a' + (nib - 10) };
            pos += 1;
        }
        let Ok(sentinel) = core::str::from_utf8(&name_buf) else {
            return false;
        };
        let create = aluminos_ext4::CreateOptions {
            mode: 0x8000 | 0o600,
            uid: self.uid,
            gid: self.gid,
            generation,
            seconds,
            nanoseconds: nanos,
        };
        if destination.create_checked(sentinel, create, access).is_err() {
            return false;
        }
        let _ = destination.remove_checked(sentinel, false, seconds, nanos, access);
        true
    }
    fn ensure_root_cached(&self) -> Option<aluminos_ext4::Metadata> {
        let mount_id = self.channel.mount_id();
        {
            let _mask = crate::ext4_channel::Mask::new(self.channel.host());
            if let Some(hit) = crate::vfs_cache::get_inode(mount_id, crate::vfs_cache::EXT4_ROOT_INODE) {
                return Some(crate::vfs_cache::from_cached_metadata(hit.meta));
            }
        }
        if !self.channel.is_open_for(self.thread) {
            return None;
        }
        let ns_gen = crate::vfs_cache::namespace_gen();
        let ic_epoch = crate::vfs_cache::icache_epoch();
        let access0 = aluminos_ext4::OpenAccess { uid: self.uid, gid: self.gid, requested: 0 };
        let stat = self.channel.path_metadata_checked(self.thread, None, "/", false, access0).ok()?;
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        crate::vfs_cache::put_inode_if_gen(mount_id, stat, 0, ns_gen, ic_epoch);
        Some(stat)
    }

    /// Ensure root (`/`) and every directory prefix of `path` (up to `path` itself
    /// when `include_leaf` is true, or up to `path`'s parent otherwise) are populated
    /// in `vfs_cache`. Fast RAM hit with zero RPCs once warm.
    fn ensure_path_cached_meta(&self, path: &str, include_leaf: bool) -> Option<aluminos_ext4::Metadata> {
        if !path.starts_with('/') || !self.channel.is_open_for(self.thread) {
            return None;
        }
        let mount_id = self.channel.mount_id();
        let root_stat = self.ensure_root_cached()?;
        if path == "/" {
            return Some(root_stat);
        }
        if include_leaf {
            let _mask = crate::ext4_channel::Mask::new(self.channel.host());
            if let crate::vfs_cache::ResolveOutcome::Hit(hit) = crate::vfs_cache::resolve_path_traversal(
                mount_id,
                crate::vfs_cache::EXT4_ROOT_INODE,
                path,
                true,
                true,
                self.uid,
                self.gid,
            ) {
                return Some(crate::vfs_cache::from_cached_metadata(hit.meta));
            }
        }
        let target_path = if include_leaf {
            path
        } else {
            let (parent, _) = Self::parent_name(path, true).ok()?;
            if parent == "/" {
                return Some(root_stat);
            }
            parent
        };
        let bytes = target_path.as_bytes();
        let mut cur_parent = crate::vfs_cache::EXT4_ROOT_INODE;
        let mut cur_stat = root_stat;
        let mut pos = 1usize;
        let access0 = aluminos_ext4::OpenAccess { uid: self.uid, gid: self.gid, requested: 0 };
        while pos < bytes.len() {
            while pos < bytes.len() && bytes[pos] == b'/' {
                pos += 1;
            }
            if pos >= bytes.len() {
                break;
            }
            let comp_start = pos;
            while pos < bytes.len() && bytes[pos] != b'/' {
                pos += 1;
            }
            let name = &target_path[comp_start..pos];
            let sub = &target_path[..pos];
            let hit = {
                let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                match crate::vfs_cache::resolve_path_traversal(
                    mount_id,
                    cur_parent,
                    name,
                    false,
                    true,
                    self.uid,
                    self.gid,
                ) {
                    crate::vfs_cache::ResolveOutcome::Hit(h) => {
                        Some(Some(crate::vfs_cache::from_cached_metadata(h.meta)))
                    }
                    crate::vfs_cache::ResolveOutcome::NotFound => Some(None),
                    _ => None,
                }
            };
            if let Some(opt_stat) = hit {
                let stat = opt_stat?;
                cur_parent = stat.inode;
                cur_stat = stat;
                continue;
            }
            let ns_gen = crate::vfs_cache::namespace_gen();
            let ic_epoch = crate::vfs_cache::icache_epoch();
            let raw_stat = match self
                .channel
                .path_metadata_checked(self.thread, None, sub, false, access0)
            {
                Ok(s) => s,
                Err(aluminos_ext4::Error::NotFound) => {
                    let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                    crate::vfs_cache::put_dentry_if_gen(
                        mount_id,
                        cur_parent,
                        name.as_bytes(),
                        crate::vfs_cache::DcacheValue::Negative,
                        ns_gen,
                    );
                    return None;
                }
                Err(_) => return None,
            };
            let is_symlink = (raw_stat.mode & 0xf000) == 0xa000;
            let stat = if is_symlink {
                self.channel
                    .path_metadata_checked(self.thread, None, sub, true, access0)
                    .ok()?
            } else {
                raw_stat
            };
            let _mask = crate::ext4_channel::Mask::new(self.channel.host());
            let is_reg = (stat.mode & 0xf000) == 0x8000;
            let fc_gen = if is_reg {
                crate::file_cache::inode_generation(crate::file_cache::InodeKey::new(mount_id, stat.inode))
            } else {
                0
            };
            crate::vfs_cache::put_inode_if_gen(mount_id, stat, fc_gen, ns_gen, ic_epoch);
            if let Some(kind) = crate::vfs_cache::EntryKind::from_mode(stat.mode) {
                let dval = if is_symlink {
                    crate::vfs_cache::DcacheValue::FollowedPositive {
                        inode: stat.inode,
                        kind,
                        ns_gen,
                        uid: self.uid,
                        gid: self.gid,
                    }
                } else {
                    crate::vfs_cache::DcacheValue::Positive {
                        inode: stat.inode,
                        kind,
                    }
                };
                crate::vfs_cache::put_dentry_if_gen(
                    mount_id,
                    cur_parent,
                    name.as_bytes(),
                    dval,
                    ns_gen,
                );
            }
            cur_parent = stat.inode;
            cur_stat = stat;
        }
        Some(cur_stat)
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
        mut fetch: impl FnMut() -> Result<(aluminos_ext4::Metadata, bool), (aluminos_ext4::Error, bool)>,
    ) -> native::Result<Metadata> {
        let mount_id = self.channel.mount_id();
        if self.channel.is_open_for(self.thread) {
            for _virt_retry in 0..2u8 {
                enum FastOutcome {
                    Ready(native::Result<aluminos_ext4::Metadata>),
                    MaterializeVirtual(u32),
                    Miss,
                }
                let fast = {
                    let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                    if let Some(hit) = crate::vfs_cache::fast_stat_lookup(
                        mount_id, start_inode, path, absolute, follow, self.uid, self.gid,
                    ) {
                        FastOutcome::Ready(match hit {
                            crate::vfs_cache::FastStatHit::Positive(stat) => Ok(stat),
                            crate::vfs_cache::FastStatHit::NotFound => Err(Error::Missing),
                        })
                    } else {
                        let wb_seq = crate::vfs_cache::writeback_seq();
                        let (outcome, proof) = crate::vfs_cache::resolve_path_metadata_with_proof(
                            mount_id, start_inode, path, absolute, follow, self.uid, self.gid,
                        );
                        match outcome {
                            crate::vfs_cache::ResolveOutcome::Hit(hit) if hit.stat_valid => {
                                let mut stat = crate::vfs_cache::from_cached_metadata(hit.meta);
                                if crate::file_cache::is_virtual_inode(stat.inode) {
                                    // Materialize before exposing st_ino so subsequent fsync/writeback
                                    // never mutates a file's inode identity (POSIX / SQLite DBMOVED).
                                    FastOutcome::MaterializeVirtual(stat.inode)
                                } else {
                                    let is_reg = (stat.mode & 0xf000) == 0x8000;
                                    let valid = if is_reg {
                                        let fc_key = crate::file_cache::InodeKey::new(mount_id, stat.inode);
                                        let fc_shard = fc_key.shard_index();
                                        let fc_seq = crate::file_cache::shard_seq(fc_shard);
                                        let ov = crate::file_cache::stat_overlay(fc_key);
                                        let ok = if ov.pending {
                                            if let Some(sz) = ov.logical_size {
                                                stat.size = sz;
                                                crate::vfs_cache::writeback_seq() == wb_seq
                                            } else {
                                                false
                                            }
                                        } else {
                                            ov.generation == hit.file_cache_gen
                                                && crate::vfs_cache::writeback_seq() == wb_seq
                                        };
                                        if ok {
                                            if let Some(p) = proof {
                                                crate::vfs_cache::fast_stat_insert_positive(
                                                    mount_id,
                                                    start_inode,
                                                    path,
                                                    absolute,
                                                    follow,
                                                    self.uid,
                                                    self.gid,
                                                    p,
                                                    fc_shard,
                                                    fc_seq,
                                                    wb_seq,
                                                    stat,
                                                );
                                            }
                                        }
                                        ok
                                    } else {
                                        if let Some(p) = proof {
                                            if (stat.mode & 0xf000) == 0x4000 {
                                                crate::vfs_cache::fast_stat_insert_positive(
                                                    mount_id,
                                                    start_inode,
                                                    path,
                                                    absolute,
                                                    follow,
                                                    self.uid,
                                                    self.gid,
                                                    p,
                                                    usize::MAX,
                                                    0,
                                                    wb_seq,
                                                    stat,
                                                );
                                            }
                                        }
                                        true
                                    };
                                    if valid {
                                        FastOutcome::Ready(Ok(stat))
                                    } else {
                                        FastOutcome::Miss
                                    }
                                }
                            }
                            crate::vfs_cache::ResolveOutcome::NotFound => {
                                if let Some(p) = proof {
                                    crate::vfs_cache::fast_stat_insert_negative(
                                        mount_id, start_inode, path, absolute, follow, self.uid, self.gid, p,
                                    );
                                }
                                FastOutcome::Ready(Err(Error::Missing))
                            }
                            crate::vfs_cache::ResolveOutcome::NotDirectory => FastOutcome::Ready(Err(Error::NotDirectory)),
                            crate::vfs_cache::ResolveOutcome::Denied => FastOutcome::Ready(Err(Error::Denied)),
                            crate::vfs_cache::ResolveOutcome::Hit(_) | crate::vfs_cache::ResolveOutcome::Miss => FastOutcome::Miss,
                        }
                    }
                };
                match fast {
                    FastOutcome::Ready(outcome) => {
                        let stat = outcome?;
                        return metadata(stat, self.storage, self.grants(stat));
                    }
                    FastOutcome::MaterializeVirtual(vino) => {
                        match self.channel.materialize_virtual_inode(self.thread, vino) {
                            Ok(_) => continue,
                            Err(aluminos_ext4::Error::NotFound) => break,
                            Err(e) => return Err(error(e)),
                        }
                    }
                    FastOutcome::Miss => break,
                }
            }
            if crate::vfs_cache::has_pending_namespace() {
                let parent_cached = {
                    let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                    crate::vfs_cache::resolve_parent(
                        mount_id, start_inode, path, absolute, true, self.uid, self.gid,
                    )
                    .is_some()
                };
                if !parent_cached {
                    self.materialize_all_if_pending()?;
                }
            }
        }

        for attempt in 0..4u8 {
            let ns_gen = crate::vfs_cache::namespace_gen();
            let ic_epoch = crate::vfs_cache::icache_epoch();
            let wb_seq = crate::vfs_cache::writeback_seq();

            match fetch() {
                Ok((mut stat, traversed_symlink)) => {
                    let retry_stale = {
                        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                        let is_reg = (stat.mode & 0xf000) == 0x8000;
                        let fc_key = crate::file_cache::InodeKey::new(mount_id, stat.inode);
                        let ov = if is_reg {
                            crate::file_cache::stat_overlay(fc_key)
                        } else {
                            crate::file_cache::InodeStatOverlay::default()
                        };
                        if !ov.pending
                            && is_reg
                            && attempt < 3
                            && (crate::vfs_cache::writeback_seq() != wb_seq
                                || crate::vfs_cache::icache_epoch() != ic_epoch)
                        {
                            // A writeback completed while `fetch()` was reading the
                            // pre-commit on-disk inode; re-read the post-commit size.
                            true
                        } else {
                            if ov.pending {
                                if let Some(sz) = ov.logical_size {
                                    stat.size = sz;
                                }
                            }
                            let fc_gen = if is_reg { ov.generation } else { 0 };
                            crate::vfs_cache::put_inode_if_gen(mount_id, stat, fc_gen, ns_gen, ic_epoch);
                            let resolved = crate::vfs_cache::resolve_parent(
                                mount_id, start_inode, path, absolute, true, self.uid, self.gid,
                            );
                            if resolved.is_none() && absolute {
                                drop(_mask);
                                let _ = self.ensure_path_cached_meta(path, false);
                                let _mask2 = crate::ext4_channel::Mask::new(self.channel.host());
                                if let Some((parent_ino, last_name)) = crate::vfs_cache::resolve_parent(
                                    mount_id, start_inode, path, absolute, true, self.uid, self.gid,
                                ) {
                                    if let Some(kind) = crate::vfs_cache::EntryKind::from_mode(stat.mode) {
                                        let val = if traversed_symlink {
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
                                return metadata(stat, self.storage, self.grants(stat));
                            }
                            if let Some((parent_ino, last_name)) = resolved {
                                if let Some(kind) = crate::vfs_cache::EntryKind::from_mode(stat.mode) {
                                    let val = if traversed_symlink {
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
                            false
                        }
                    };
                    if retry_stale {
                        continue;
                    }
                    return metadata(stat, self.storage, self.grants(stat));
                }
                Err((aluminos_ext4::Error::NotFound, traversed_symlink)) => {
                    let cached_parent = {
                        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                        if let Some((parent_ino, last_name)) = crate::vfs_cache::resolve_parent(
                            mount_id, start_inode, path, absolute, true, self.uid, self.gid,
                        ) {
                            let val = if traversed_symlink {
                                crate::vfs_cache::DcacheValue::FollowedNegative {
                                    ns_gen,
                                    uid: self.uid,
                                    gid: self.gid,
                                }
                            } else {
                                crate::vfs_cache::DcacheValue::Negative
                            };
                            crate::vfs_cache::put_dentry_if_gen(mount_id, parent_ino, last_name.as_bytes(), val, ns_gen);
                            true
                        } else {
                            false
                        }
                    };
                    if !cached_parent && absolute {
                        if self.ensure_path_cached_meta(path, false).is_some() {
                            let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                            if let Some((parent_ino, last_name)) = crate::vfs_cache::resolve_parent(
                                mount_id, start_inode, path, absolute, true, self.uid, self.gid,
                            ) {
                                let val = if traversed_symlink {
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
                    }
                    return Err(Error::Missing);
                }
                Err((e, _)) => return Err(error(e)),
            }
        }
        unreachable!("metadata_cached returns on final attempt")
    }
    pub fn path_metadata(&self,path:&str,follow:bool)->native::Result<Metadata>{
        self.metadata_cached(crate::vfs_cache::EXT4_ROOT_INODE, path, true, follow, || {
            self.channel.path_metadata_checked_meta(self.thread,None,path,follow,aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:0})
        })
    }
    pub fn relative_metadata(&self,parent:&File<'c,'h>,path:&str,follow:bool)->native::Result<Metadata>{
        if parent.storage!=self.storage||!parent.inner.belongs_to(self.channel){return Err(Error::Denied)}
        parent.directory_authority(false)?;
        self.metadata_cached(parent.live_inode(), path, false, follow, || {
            parent.inner.relative_metadata_checked_meta(path,follow,aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:0})
        })
    }
    /// Fetch verified metadata for a slice of child inodes under an open
    /// directory in one owner round-trip per 256 missed inodes, warming
    /// `vfs_cache::ICACHE` for subsequent `stat`/`open` calls.
    pub fn batch_relative_metadata(
        &self,
        parent: &File<'c, 'h>,
        inodes: &[u32],
    ) -> native::Result<alloc::vec::Vec<Metadata>> {
        if parent.storage != self.storage || !parent.inner.belongs_to(self.channel) {
            return Err(Error::Denied);
        }
        parent.directory_authority(false)?;
        if inodes.is_empty() {
            return Ok(alloc::vec::Vec::new());
        }
        let mount_id = self.channel.mount_id();
        let mut resolved_inodes = alloc::vec::Vec::new();
        let inode_slice: &[u32] = if inodes.iter().any(|&i| crate::file_cache::is_virtual_inode(i)) {
            resolved_inodes.try_reserve(inodes.len()).map_err(|_| Error::Io)?;
            for &ino in inodes {
                if crate::file_cache::is_virtual_inode(ino) {
                    match self.channel.materialize_virtual_inode(self.thread, ino) {
                        Ok(real) => resolved_inodes.push(real),
                        Err(aluminos_ext4::Error::NotFound) => {}
                        Err(e) => return Err(error(e)),
                    }
                } else {
                    resolved_inodes.push(ino);
                }
            }
            &resolved_inodes
        } else {
            inodes
        };
        let mut out = alloc::vec::Vec::new();
        let mut missed = alloc::vec::Vec::new();
        {
            let _mask = crate::ext4_channel::Mask::new(self.channel.host());
            out.try_reserve(inode_slice.len()).map_err(|_| Error::Io)?;
            let wb_seq = crate::vfs_cache::writeback_seq();
            for &ino in inode_slice {
                if ino == 0 {
                    continue;
                }
                if let Some(hit) = crate::vfs_cache::get_inode(mount_id, ino)
                    && hit.stat_valid
                {
                    let mut stat = crate::vfs_cache::from_cached_metadata(hit.meta);
                    let is_reg = (stat.mode & 0xf000) == 0x8000;
                    if crate::file_cache::is_virtual_inode(ino) {
                        if is_reg {
                            let fc_key = crate::file_cache::InodeKey::new(mount_id, ino);
                            stat.size = crate::file_cache::effective_size(fc_key, stat.size);
                        }
                        if let Ok(m) = metadata(stat, self.storage, self.grants(stat)) {
                            out.push(m);
                        }
                        continue;
                    }
                    let valid = if is_reg {
                        let fc_key = crate::file_cache::InodeKey::new(mount_id, ino);
                        let ov = crate::file_cache::stat_overlay(fc_key);
                        if ov.pending {
                            if let Some(lsz) = ov.logical_size {
                                stat.size = lsz;
                                true
                            } else {
                                false
                            }
                        } else {
                            ov.generation == hit.file_cache_gen
                                && crate::vfs_cache::writeback_seq() == wb_seq
                        }
                    } else {
                        true
                    };
                    if valid {
                        if let Ok(m) = metadata(stat, self.storage, self.grants(stat)) {
                            out.push(m);
                        }
                        continue;
                    }
                }
                if !crate::file_cache::is_virtual_inode(ino) {
                    missed.push(ino);
                }
            }
        }
        if missed.is_empty() {
            return Ok(out);
        }
        let ns_gen = crate::vfs_cache::namespace_gen();
        let ic_epoch = crate::vfs_cache::icache_epoch();
        let written_before = crate::ext4_channel::io_bytes().written;
        let fetched = parent
            .inner
            .batch_stat_inodes(
                &missed,
                aluminos_ext4::OpenAccess {
                    uid: self.uid,
                    gid: self.gid,
                    requested: 0,
                },
            )
            .map_err(|e| error(e))?;
        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
        let write_raced = crate::ext4_channel::io_bytes().written != written_before;
        for mut stat in fetched {
            let is_reg = (stat.mode & 0xf000) == 0x8000;
            if is_reg {
                let fc_key = crate::file_cache::InodeKey::new(mount_id, stat.inode);
                let is_dirty = crate::file_cache::is_dirty(fc_key)
                    || crate::file_cache::is_writeback_in_flight(fc_key);
                if !is_dirty && !write_raced {
                    let fc_gen = crate::file_cache::inode_generation(fc_key);
                    crate::vfs_cache::put_inode_if_gen(mount_id, stat, fc_gen, ns_gen, ic_epoch);
                }
                if crate::file_cache::has_any_pending() {
                    stat.size = crate::file_cache::effective_size(fc_key, stat.size);
                }
            } else {
                crate::vfs_cache::put_inode_if_gen(mount_id, stat, 0, ns_gen, ic_epoch);
            }
            if let Ok(m) = metadata(stat, self.storage, self.grants(stat)) {
                out.push(m);
            }
        }
        Ok(out)
    }
    fn cache_opened_path(&self, start_inode: u32, path: &str, absolute: bool, options: native::OpenOptions, stat: aluminos_ext4::Metadata, traversed_symlink: bool, ns_gen: u64, ic_epoch: u64, written_before: u64) {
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
        let resolved = crate::vfs_cache::resolve_parent(
            mount_id, start_inode, path, absolute, true, self.uid, self.gid,
        );
        let resolved = if resolved.is_none() && absolute {
            drop(_mask);
            let _ = self.ensure_path_cached_meta(path, false);
            let _mask2 = crate::ext4_channel::Mask::new(self.channel.host());
            if let Some((parent_ino, last_name)) = crate::vfs_cache::resolve_parent(
                mount_id, start_inode, path, absolute, true, self.uid, self.gid,
            ) {
                if let Some(kind) = crate::vfs_cache::EntryKind::from_mode(stat.mode) {
                    let val = if traversed_symlink {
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
            return;
        } else {
            resolved
        };
        if let Some((parent_ino, last_name)) = resolved {
            if let Some(kind) = crate::vfs_cache::EntryKind::from_mode(stat.mode) {
                let val = if traversed_symlink {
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
        let inner=result.map_err(|e| error(e))?;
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
        let mount_id = self.channel.mount_id();
        if options.create&&options.exclusive{
            let create=self.creation(options,now)?;let (parent,name)=Self::parent_name(path,true)?;
            if self.channel.is_open_for(self.thread) {
                if let Some(pstat) = self.ensure_path_cached_meta(parent, true) {
                    let now_ns = self.channel.host().now_ns();
                    let ts = aluminos_ext4::Timestamp {
                        seconds: create.seconds as i64,
                        nanoseconds: create.nanoseconds,
                    };
                    let vres = {
                        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                        crate::ext4_service::create_virtual(mount_id, pstat.inode, name.as_bytes(), false, || {
                            crate::vfs_cache::try_create_virtual(
                                mount_id,
                                pstat.inode,
                                pstat,
                                name.as_bytes(),
                                crate::vfs_cache::EntryKind::Regular,
                                create.mode & 0o7777,
                                self.uid,
                                self.gid,
                                now_ns,
                                ts,
                                false,
                                true,
                            )
                        })
                    };
                    match vres {
                        Some(Ok((stat, _creation_pin))) => {
                            self.maybe_wake_for_pending();
                            let inner = self
                                .channel
                                .open_lazy_virtual(self.thread, stat)
                                .map_err(|e| error(e))?;
                            let file = File::adopt_metadata(
                                inner,
                                self.storage,
                                options.access,
                                opened_grants(options.permissions.owner, options.access),
                                stat,
                            )?;
                            {
                                let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                                crate::file_cache::seed_known_size(
                                    crate::file_cache::InodeKey::new(mount_id, stat.inode),
                                    0,
                                );
                            }
                            return Ok(file);
                        }
                        Some(Err(e)) => return Err(map_pending_error(e)),
                        None => {
                            if crate::file_cache::is_virtual_inode(pstat.inode) {
                                let _ = self
                                    .channel
                                    .materialize_virtual_inode(self.thread, pstat.inode)
                                    .map_err(|e| error(e))?;
                            }
                        }
                    }
                } else {
                    self.materialize_all_if_pending()?;
                }
            }
            let directory=self.channel.open_owned_checked(self.thread,parent,aluminos_ext4::OpenKind::Directory,true,aluminos_ext4::OpenAccess{requested:3,..access}).map_err(|e| error(e))?;
            return self.create_in(directory,name,options,create)
        }
        if options.create{
            let (parent,name)=Self::parent_name(path,true)?;
            let mut parent_meta = self.ensure_path_cached_meta(parent, true);
            if self.channel.is_open_for(self.thread) {
                if let Some(pstat) = parent_meta {
                    // 1. Existing virtual child in this parent: open in RAM with zero IPC.
                    let existing_vstat = if crate::vfs_cache::has_pending_namespace() {
                        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                        crate::vfs_cache::lookup_virtual_child(mount_id, pstat.inode, name.as_bytes())
                            .and_then(|(vino, _)| crate::vfs_cache::get_virtual_meta(mount_id, vino))
                    } else {
                        None
                    };
                    if let Some(vstat) = existing_vstat {
                        if let Some(file) = self.try_open_existing_virtual(vstat, options, now)? {
                            return Ok(file);
                        }
                    }
                    // 2. Try creating a brand-new virtual regular file in RAM.
                    if let Ok(create) = self.creation(options, now) {
                        let now_ns = self.channel.host().now_ns();
                        let ts = aluminos_ext4::Timestamp {
                            seconds: create.seconds as i64,
                            nanoseconds: create.nanoseconds,
                        };
                        let vres = {
                            let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                            crate::ext4_service::create_virtual(mount_id, pstat.inode, name.as_bytes(), false, || {
                                crate::vfs_cache::try_create_virtual(
                                    mount_id,
                                    pstat.inode,
                                    pstat,
                                    name.as_bytes(),
                                    crate::vfs_cache::EntryKind::Regular,
                                    create.mode & 0o7777,
                                    self.uid,
                                    self.gid,
                                    now_ns,
                                    ts,
                                    false,
                                    false,
                                )
                            })
                        };
                        match vres {
                            Some(Ok((stat, _creation_pin))) => {
                                self.maybe_wake_for_pending();
                                let inner = self
                                    .channel
                                    .open_lazy_virtual(self.thread, stat)
                                    .map_err(|e| error(e))?;
                                let file = File::open_with_metadata(
                                    inner,
                                    self.storage,
                                    options,
                                    opened_grants(self.grants(stat), options.access),
                                    now,
                                    stat,
                                )?;
                                {
                                    let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                                    crate::file_cache::seed_known_size(
                                        crate::file_cache::InodeKey::new(mount_id, stat.inode),
                                        0,
                                    );
                                }
                                return Ok(file);
                            }
                            Some(Err(crate::vfs_cache::VfsPendingError::AlreadyExists)) => {
                                // Re-resolve the winning name through the checked disk open.
                                self.materialize_all_if_pending()?;
                            }
                            Some(Err(e)) => return Err(map_pending_error(e)),
                            None => {
                                if crate::file_cache::is_virtual_inode(pstat.inode) {
                                    let _ = self
                                        .channel
                                        .materialize_virtual_inode(self.thread, pstat.inode)
                                        .map_err(|e| error(e))?;
                                    parent_meta = self.ensure_path_cached_meta(parent, true);
                                }
                            }
                        }
                    } else if crate::file_cache::is_virtual_inode(pstat.inode) {
                        let _ = self
                            .channel
                            .materialize_virtual_inode(self.thread, pstat.inode)
                            .map_err(|e| error(e))?;
                        parent_meta = self.ensure_path_cached_meta(parent, true);
                    }
                } else {
                    self.materialize_all_if_pending()?;
                }
            }
            let create=self.creation(options,now).map_err(|e|match e{
                Error::Denied=>aluminos_ext4::Error::Denied,Error::NotDirectory=>aluminos_ext4::Error::NotDirectory,
                Error::Exhausted=>aluminos_ext4::Error::Io(aluminos_block::Error::Resources),_=>aluminos_ext4::Error::Unsupported});
            let created_gen = create.as_ref().ok().map(|c| c.generation);
            let result = self.channel.open_or_create_path_checked(
                self.thread,
                parent,
                name,
                create,
                access,
                options.follow_links,
            );
            if let Ok(ref inner) = result {
                let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                let stat = inner.opened_metadata();
                if created_gen == Some(stat.generation) {
                    let fc_key = crate::file_cache::InodeKey::new(mount_id, stat.inode);
                    crate::file_cache::discard_for_new_inode(fc_key, stat.generation);
                }
                if let Some(pstat) = parent_meta {
                    if let Some(kind) = crate::vfs_cache::EntryKind::from_mode(stat.mode) {
                        crate::vfs_cache::on_create_with_kind(
                            mount_id,
                            pstat.inode,
                            name.as_bytes(),
                            stat.inode,
                            kind,
                        );
                    } else {
                        crate::vfs_cache::on_create(
                            mount_id,
                            pstat.inode,
                            name.as_bytes(),
                            Some(stat.inode),
                        );
                    }
                } else {
                    crate::vfs_cache::bump_namespace_gen();
                    crate::vfs_cache::invalidate_inode(mount_id, stat.inode);
                }
            }
            let file = self.finish(result, options, now)?;
            {
                let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                let stat = file.inner.opened_metadata();
                let fc_key = crate::file_cache::InodeKey::new(mount_id, stat.inode);
                let is_reg = (stat.mode & 0xf000) == 0x8000;
                if is_reg && stat.size == 0 && !crate::file_cache::is_dirty(fc_key) && !crate::file_cache::is_writeback_in_flight(fc_key) {
                    crate::file_cache::seed_known_size(fc_key, 0);
                }
                if let Some(kind) = crate::vfs_cache::EntryKind::from_mode(stat.mode) {
                    let ns_gen = crate::vfs_cache::namespace_gen();
                    let ic_epoch = crate::vfs_cache::icache_epoch();
                    let fc_gen = if is_reg { crate::file_cache::inode_generation(fc_key) } else { 0 };
                    if !is_reg || (!crate::file_cache::is_dirty(fc_key) && !crate::file_cache::is_writeback_in_flight(fc_key)) {
                        crate::vfs_cache::put_inode_if_gen(mount_id, stat, fc_gen, ns_gen, ic_epoch);
                    }
                    if let Some(pstat) = parent_meta {
                        crate::vfs_cache::put_dentry_if_gen(
                            mount_id,
                            pstat.inode,
                            name.as_bytes(),
                            crate::vfs_cache::DcacheValue::Positive { inode: stat.inode, kind },
                            ns_gen,
                        );
                    }
                }
            }
            return Ok(file);
        }
        // Zero-IPC open fast path for virtual files and directories in the VFS
        // write-back namespace cache.
        if self.channel.is_open_for(self.thread) && crate::vfs_cache::has_pending_namespace() {
            let vres = {
                let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                crate::vfs_cache::resolve_path_metadata(
                    mount_id,
                    crate::vfs_cache::EXT4_ROOT_INODE,
                    path,
                    true,
                    options.follow_links,
                    self.uid,
                    self.gid,
                )
            };
            match vres {
                crate::vfs_cache::ResolveOutcome::Hit(hit)
                    if crate::file_cache::is_virtual_inode(hit.meta.inode) =>
                {
                    let stat = crate::vfs_cache::from_cached_metadata(hit.meta);
                    if let Some(file) = self.try_open_existing_virtual(stat, options, now)? {
                        return Ok(file);
                    }
                }
                crate::vfs_cache::ResolveOutcome::NotFound => return Err(Error::Missing),
                crate::vfs_cache::ResolveOutcome::NotDirectory => return Err(Error::NotDirectory),
                crate::vfs_cache::ResolveOutcome::Denied => return Err(Error::Denied),
                crate::vfs_cache::ResolveOutcome::Miss => {
                    self.materialize_all_if_pending()?;
                }
                _ => {}
            }
        }
        // Zero-IPC lazy read-only open fast path for cached regular files and
        // directories: when dcache+icache resolve the path, DAC grants permit
        // the requested read-only access, and (for regular files) the entire
        // file prefix is already resident in `file_cache`, skip the ext4 owner
        // open/close round-trips completely.
        if !options.truncate
            && !options.access.writable()
            && self.channel.is_open_for(self.thread)
        {
            let mount_id = self.channel.mount_id();
            let pre_ns_gen = crate::vfs_cache::namespace_gen();
            let pre_ic_epoch = crate::vfs_cache::icache_epoch();
            enum CachedReadOpen {
                Lazy(aluminos_ext4::Metadata, Option<u32>, u64, u64),
                DirectInode(aluminos_ext4::Metadata),
                NotFound,
                NotDirectory,
                Denied,
                Miss,
            }
            let cached_open = {
                let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                let wb_seq = crate::vfs_cache::writeback_seq();
                if let Some(fast_hit) = crate::vfs_cache::fast_stat_lookup(
                    mount_id,
                    crate::vfs_cache::EXT4_ROOT_INODE,
                    path,
                    true,
                    options.follow_links,
                    self.uid,
                    self.gid,
                ) {
                    match fast_hit {
                        crate::vfs_cache::FastStatHit::NotFound => CachedReadOpen::NotFound,
                        crate::vfs_cache::FastStatHit::Positive(mut stat) => {
                            let mode_kind = stat.mode & 0xf000;
                            if mode_kind == 0x8000 && !options.directory {
                                let grants = self.grants(stat);
                                let dac_ok = !options.access.readable() || grants.read;
                                if dac_ok {
                                    let fc_key = crate::file_cache::InodeKey::new(mount_id, stat.inode);
                                    let fc_seq = crate::file_cache::shard_seq(fc_key.shard_index());
                                    let ext4_gen = (!crate::file_cache::is_virtual_inode(stat.inode))
                                        .then_some(stat.generation);
                                    let (ov, prefix_cached, pre_errseq) =
                                        crate::file_cache::stat_overlay_prefix_and_try_open(
                                            fc_key,
                                            stat.size,
                                            ext4_gen,
                                            None,
                                        );
                                    let eff_opt = if ov.pending {
                                        ov.logical_size
                                    } else if crate::vfs_cache::writeback_seq() == wb_seq {
                                        Some(stat.size)
                                    } else {
                                        None
                                    };
                                    if let Some(eff_size) = eff_opt {
                                        if prefix_cached
                                            || (!ov.pending
                                                && crate::linux_runtime::has_shared_file_backing(stat.inode))
                                        {
                                            stat.size = eff_size;
                                            CachedReadOpen::Lazy(stat, pre_errseq, wb_seq, fc_seq)
                                        } else {
                                            if pre_errseq.is_some() {
                                                let _ = crate::file_cache::on_close(fc_key);
                                            }
                                            CachedReadOpen::DirectInode(stat)
                                        }
                                    } else {
                                        if pre_errseq.is_some() {
                                            let _ = crate::file_cache::on_close(fc_key);
                                        }
                                        CachedReadOpen::Miss
                                    }
                                } else {
                                    CachedReadOpen::Miss
                                }
                            } else if mode_kind == 0x4000
                                && !crate::file_cache::is_virtual_inode(stat.inode)
                            {
                                let grants = self.grants(stat);
                                let dac_ok = !options.access.readable() || grants.read;
                                if dac_ok {
                                    CachedReadOpen::Lazy(stat, None, wb_seq, 0)
                                } else {
                                    CachedReadOpen::Miss
                                }
                            } else {
                                CachedReadOpen::Miss
                            }
                        }
                    }
                } else {
                    let (outcome, proof) = crate::vfs_cache::resolve_path_metadata_with_proof(
                        mount_id,
                        crate::vfs_cache::EXT4_ROOT_INODE,
                        path,
                        true,
                        options.follow_links,
                        self.uid,
                        self.gid,
                    );
                    match outcome {
                        crate::vfs_cache::ResolveOutcome::Hit(hit) if hit.stat_valid => {
                            let mut stat = crate::vfs_cache::from_cached_metadata(hit.meta);
                            let mode_kind = stat.mode & 0xf000;
                            if mode_kind == 0x8000 && !options.directory {
                                let grants = self.grants(stat);
                                let dac_ok = !options.access.readable() || grants.read;
                                if dac_ok {
                                    let fc_key = crate::file_cache::InodeKey::new(mount_id, stat.inode);
                                    let fc_shard = fc_key.shard_index();
                                    let fc_seq = crate::file_cache::shard_seq(fc_shard);
                                    let ext4_gen = (!crate::file_cache::is_virtual_inode(stat.inode))
                                        .then_some(stat.generation);
                                    let (ov, prefix_cached, pre_errseq) =
                                        crate::file_cache::stat_overlay_prefix_and_try_open(
                                            fc_key,
                                            stat.size,
                                            ext4_gen,
                                            Some(hit.file_cache_gen),
                                        );
                                    let eff_opt = if ov.pending {
                                        ov.logical_size
                                    } else if ov.generation == hit.file_cache_gen
                                        && crate::vfs_cache::writeback_seq() == wb_seq
                                    {
                                        Some(stat.size)
                                    } else {
                                        None
                                    };
                                    if let Some(eff_size) = eff_opt {
                                        stat.size = eff_size;
                                        if let Some(p) = proof {
                                            crate::vfs_cache::fast_stat_insert_positive(
                                                mount_id,
                                                crate::vfs_cache::EXT4_ROOT_INODE,
                                                path,
                                                true,
                                                options.follow_links,
                                                self.uid,
                                                self.gid,
                                                p,
                                                fc_shard,
                                                fc_seq,
                                                wb_seq,
                                                stat,
                                            );
                                        }
                                        if prefix_cached
                                            || (!ov.pending
                                                && crate::linux_runtime::has_shared_file_backing(stat.inode))
                                        {
                                            CachedReadOpen::Lazy(stat, pre_errseq, wb_seq, fc_seq)
                                        } else {
                                            if pre_errseq.is_some() {
                                                let _ = crate::file_cache::on_close(fc_key);
                                            }
                                            CachedReadOpen::DirectInode(stat)
                                        }
                                    } else {
                                        if pre_errseq.is_some() {
                                            let _ = crate::file_cache::on_close(fc_key);
                                        }
                                        CachedReadOpen::Miss
                                    }
                                } else {
                                    CachedReadOpen::Miss
                                }
                            } else if mode_kind == 0x4000
                                && !crate::file_cache::is_virtual_inode(stat.inode)
                            {
                                let grants = self.grants(stat);
                                let dac_ok = !options.access.readable() || grants.read;
                                if dac_ok {
                                    if let Some(p) = proof {
                                        crate::vfs_cache::fast_stat_insert_positive(
                                            mount_id,
                                            crate::vfs_cache::EXT4_ROOT_INODE,
                                            path,
                                            true,
                                            options.follow_links,
                                            self.uid,
                                            self.gid,
                                            p,
                                            usize::MAX,
                                            0,
                                            wb_seq,
                                            stat,
                                        );
                                    }
                                    CachedReadOpen::Lazy(stat, None, wb_seq, 0)
                                } else {
                                    CachedReadOpen::Miss
                                }
                            } else {
                                CachedReadOpen::Miss
                            }
                        }
                        crate::vfs_cache::ResolveOutcome::NotFound => {
                            if let Some(p) = proof {
                                crate::vfs_cache::fast_stat_insert_negative(
                                    mount_id,
                                    crate::vfs_cache::EXT4_ROOT_INODE,
                                    path,
                                    true,
                                    options.follow_links,
                                    self.uid,
                                    self.gid,
                                    p,
                                );
                            }
                            CachedReadOpen::NotFound
                        }
                        crate::vfs_cache::ResolveOutcome::NotDirectory => CachedReadOpen::NotDirectory,
                        crate::vfs_cache::ResolveOutcome::Denied => CachedReadOpen::Denied,
                        _ => CachedReadOpen::Miss,
                    }
                }
            };
            match cached_open {
                CachedReadOpen::Lazy(stat, pre_errseq, wb_seq, fc_seq) => {
                    if let Ok(inner) = self.channel.open_lazy_readonly(
                        self.thread,
                        path,
                        options.follow_links,
                        access,
                        stat,
                        pre_ns_gen,
                        pre_ic_epoch,
                    ) {
                        open_cpu_stats().lazy.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                        let grants = opened_grants(self.grants(stat), options.access);
                        return File::open_with_metadata_preopened(
                            inner,
                            self.storage,
                            options,
                            grants,
                            now,
                            stat,
                            pre_errseq,
                            Some((pre_ns_gen, pre_ic_epoch, wb_seq, fc_seq)),
                        );
                    }
                    if pre_errseq.is_some() && (stat.mode & 0xf000) == 0x8000 {
                        let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                        let _ = crate::file_cache::on_close(crate::file_cache::InodeKey::new(mount_id, stat.inode));
                    }
                }
                CachedReadOpen::DirectInode(stat) => {
                    if crate::vfs_cache::namespace_gen() == pre_ns_gen
                        && crate::vfs_cache::icache_epoch() == pre_ic_epoch
                    {
                        if let Ok(inner) = self.channel.open_inode_owned(self.thread, stat.inode) {
                            let got = inner.opened_metadata();
                            if got.generation == stat.generation
                                && got.mode == stat.mode
                                && got.uid == stat.uid
                                && got.gid == stat.gid
                                && got.links > 0
                                && crate::vfs_cache::namespace_gen() == pre_ns_gen
                            {
                                open_cpu_stats().direct_inode.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                                let grants = opened_grants(self.grants(got), options.access);
                                return File::open_with_metadata(inner, self.storage, options, grants, now, got);
                            }
                        }
                    }
                }
                CachedReadOpen::NotFound => return Err(Error::Missing),
                CachedReadOpen::NotDirectory => return Err(Error::NotDirectory),
                CachedReadOpen::Denied => return Err(Error::Denied),
                CachedReadOpen::Miss => {}
            }
        }
        open_cpu_stats().slow_ipc.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        let ns_gen = crate::vfs_cache::namespace_gen();
        let ic_epoch = crate::vfs_cache::icache_epoch();
        let written_before = crate::ext4_channel::io_bytes().written;
        let open_res = self.channel.open_owned_checked(self.thread,path,aluminos_ext4::OpenKind::Any,options.follow_links,access);
        if matches!(open_res, Err(aluminos_ext4::Error::NotFound)) {
            let cached_parent = {
                let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                if let Some((parent_ino, last_name)) = crate::vfs_cache::resolve_parent(
                    mount_id,
                    crate::vfs_cache::EXT4_ROOT_INODE,
                    path,
                    true,
                    true,
                    self.uid,
                    self.gid,
                ) {
                    let val = if options.follow_links {
                        crate::vfs_cache::DcacheValue::FollowedNegative {
                            ns_gen,
                            uid: self.uid,
                            gid: self.gid,
                        }
                    } else {
                        crate::vfs_cache::DcacheValue::Negative
                    };
                    crate::vfs_cache::put_dentry_if_gen(mount_id, parent_ino, last_name.as_bytes(), val, ns_gen);
                    true
                } else {
                    false
                }
            };
            if !cached_parent && path.starts_with('/') {
                if self.ensure_path_cached_meta(path, false).is_some() {
                    let _mask = crate::ext4_channel::Mask::new(self.channel.host());
                    if let Some((parent_ino, last_name)) = crate::vfs_cache::resolve_parent(
                        mount_id,
                        crate::vfs_cache::EXT4_ROOT_INODE,
                        path,
                        true,
                        true,
                        self.uid,
                        self.gid,
                    ) {
                        let val = if options.follow_links {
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
            }
            return Err(Error::Missing);
        }
        let file = self.finish(open_res,options,now)?;
        self.cache_opened_path(crate::vfs_cache::EXT4_ROOT_INODE, path, true, options, file.inner.opened_metadata(), file.inner.traversed_symlink(), ns_gen, ic_epoch, written_before);
        Ok(file)
    }
    pub fn open_relative(&self,parent:&File<'c,'h>,path:&str,options:native::OpenOptions,now:Timestamp)->native::Result<File<'c,'h>>{
        if parent.storage!=self.storage||!parent.inner.belongs_to(self.channel){return Err(Error::Denied)}
        let access=self.access(options)?;parent.directory_authority(false)?;
        self.materialize_all_if_pending()?;
        if options.create&&options.exclusive{
            parent.directory_authority(true)?;
            let create=self.creation(options,now)?;let (prefix,name)=Self::parent_name(path,false)?;
            let directory=parent.inner.open_relative_checked(prefix,aluminos_ext4::OpenKind::Directory,true,aluminos_ext4::OpenAccess{requested:3,..access}).map_err(|e| error(e))?;
            return self.create_in(directory,name,options,create)
        }
        if options.create{
            let (prefix,name)=Self::parent_name(path,false)?;
            let directory=parent.inner.open_relative_checked(prefix,aluminos_ext4::OpenKind::Directory,true,aluminos_ext4::OpenAccess{requested:1,..access}).map_err(|e| error(e))?;
            return self.open_or_create_in(directory,name,options,now,parent.permissions.write)
        }
        let ns_gen = crate::vfs_cache::namespace_gen();
        let ic_epoch = crate::vfs_cache::icache_epoch();
        let written_before = crate::ext4_channel::io_bytes().written;
        let file = self.finish(parent.inner.open_relative_checked(path,aluminos_ext4::OpenKind::Any,options.follow_links,access),options,now)?;
        self.cache_opened_path(parent.live_inode(), path, false, options, file.inner.opened_metadata(), file.inner.traversed_symlink(), ns_gen, ic_epoch, written_before);
        Ok(file)
    }
}

// Only use after the mount maximum and serialized namespace owner authorized
// the actual open. Stored inode mode remains unchanged and is reported in stat.
fn opened_grants(mut grants:Permissions,access:native::Access)->Permissions {
    grants.read|=access.readable();grants.write|=access.writable();grants
}

const SEQ_WINDOW_FOLIOS: usize = 16;

struct SeqFolioWindow {
    start_idx: u64,
    count: usize,
    epoch: u64,
    folios: [Option<crate::file_cache::FolioBytes>; SEQ_WINDOW_FOLIOS],
}

impl SeqFolioWindow {
    fn empty() -> Self {
        Self {
            start_idx: u64::MAX,
            count: 0,
            epoch: 0,
            folios: [const { None }; SEQ_WINDOW_FOLIOS],
        }
    }
}

enum DrainResult {
    NeedsBarrier,
    Durable,
    Orphan,
}

/// Native file capability. The mount authority supplies effective grants after
/// checking traversal and access; adopting a channel file does not grant rights.
/// The inner owner retains the bounded, non-waiting deferred-close protocol.
pub struct File<'c, 'h> {
    inner: crate::ext4_channel::File<'c, 'h>,
    storage: u64,
    mount_id: u64,
    inode: core::cell::Cell<u32>,
    initial_inode: u32,
    node: Option<crate::ext4_service::NodeRef>,
    kind: FileKind,
    access: native::Access,
    permissions: Permissions,
    errseq_seen: core::cell::Cell<u32>,
    opened_stat: aluminos_ext4::Metadata,
    opened_epochs: Option<(u64, u64, u64, u64)>,
    ra_expected_folio: core::sync::atomic::AtomicU64,
    ra_window: core::sync::atomic::AtomicUsize,
    known_size: core::sync::atomic::AtomicU64,
    seq_next_off: core::cell::Cell<u64>,
    seq_streak: core::cell::Cell<u8>,
    seq_window: core::cell::RefCell<SeqFolioWindow>,
}
impl Drop for File<'_, '_> {
    fn drop(&mut self) {
        let _mask = crate::ext4_channel::Mask::new(self.inner.host());
        if self.kind == FileKind::Regular {
            *self.seq_window.borrow_mut() = SeqFolioWindow::empty();
            let reaped = crate::file_cache::on_close(crate::file_cache::InodeKey::new(
                self.mount_id,
                self.live_inode(),
            ));
            if reaped && crate::file_cache::is_virtual_inode(self.initial_inode) {
                crate::vfs_cache::reap_unlinked_virtual(self.mount_id, self.initial_inode);
            } else if reaped {
                crate::ext4_service::release_overlay(self.initial_inode, self.opened_stat.generation);
            }
        } else if crate::file_cache::is_virtual_inode(self.initial_inode) {
            let _ = crate::vfs_cache::on_virtual_close(self.mount_id, self.initial_inode);
        }
    }
}
impl<'c, 'h> File<'c, 'h> {
    pub fn scheduler_id(&self)->aluminos_scheduler::ThreadId{self.inner.scheduler_id()}
    pub fn kind(&self)->FileKind { self.kind }
    #[inline]
    pub(crate) fn live_inode(&self) -> u32 {
        let cur = self.inode.get();
        if crate::file_cache::is_virtual_inode(cur) {
            let live = self.node.as_ref().and_then(|n| n.live_inode())
                .unwrap_or_else(|| crate::vfs_cache::resolve_live_inode(self.mount_id, cur));
            if live != cur {
                self.inode.set(live);
            }
            live
        } else {
            cur
        }
    }
    pub(crate) fn cache_key(&self) -> crate::file_cache::InodeKey {
        crate::file_cache::InodeKey::new(self.mount_id, self.live_inode())
    }
    pub fn adopt(inner: crate::ext4_channel::File<'c, 'h>, storage: u64, access: native::Access, permissions: Permissions) -> native::Result<Self> {
        if access.readable() && !permissions.read || access.writable() && !permissions.write { return Err(Error::Denied) }
        let stat=inner.metadata().map_err(|e| error(e))?;
        Self::adopt_metadata(inner,storage,access,permissions,stat)
    }
    fn adopt_metadata(inner:crate::ext4_channel::File<'c,'h>,storage:u64,access:native::Access,permissions:Permissions,stat:aluminos_ext4::Metadata)->native::Result<Self>{
        Self::adopt_metadata_inner(inner, storage, access, permissions, stat, None, None)
    }
    fn adopt_metadata_inner(
        inner: crate::ext4_channel::File<'c, 'h>,
        storage: u64,
        access: native::Access,
        permissions: Permissions,
        stat: aluminos_ext4::Metadata,
        pre_errseq: Option<u32>,
        opened_epochs: Option<(u64, u64, u64, u64)>,
    ) -> native::Result<Self> {
        let mount_id = inner.mount_id();
        let rollback = || {
            if pre_errseq.is_some() && (stat.mode & 0xf000) == 0x8000 {
                let _mask = crate::ext4_channel::Mask::new(inner.host());
                let _ = crate::file_cache::on_close(crate::file_cache::InodeKey::new(mount_id, stat.inode));
            }
        };
        if access.readable()&&!permissions.read || access.writable()&&!permissions.write {
            rollback();
            return Err(Error::Denied);
        }
        let kind = match metadata(stat, storage, permissions) {
            Ok(m) => m.kind,
            Err(e) => {
                rollback();
                return Err(e);
            }
        };
        let node = match crate::ext4_service::NodeRef::open(stat.inode, stat.generation) {
            Ok(node) => node,
            Err(e) => {
                rollback();
                if kind == FileKind::Directory && crate::file_cache::is_virtual_inode(stat.inode) {
                    let _mask = crate::ext4_channel::Mask::new(inner.host());
                    crate::vfs_cache::on_virtual_close(mount_id, stat.inode);
                }
                return Err(error(e));
            }
        };
        let errseq_seen = if kind == FileKind::Regular {
            if let Some(errseq) = pre_errseq {
                errseq
            } else {
                let _mask = crate::ext4_channel::Mask::new(inner.host());
                let key = crate::file_cache::InodeKey::new(mount_id, stat.inode);
                let ext4_gen = (!crate::file_cache::is_virtual_inode(stat.inode))
                    .then_some(stat.generation);
                let errseq = crate::file_cache::on_open_with_gen_errseq(key, ext4_gen);
                if stat.size == 0
                    && !crate::file_cache::is_virtual_inode(stat.inode)
                    && !crate::file_cache::is_dirty(key)
                    && !crate::file_cache::is_writeback_in_flight(key)
                {
                    crate::file_cache::seed_known_size(key, 0);
                }
                errseq
            }
        } else {
            0
        };
        Ok(Self {
            inner,
            storage,
            mount_id,
            inode: core::cell::Cell::new(stat.inode),
            initial_inode: stat.inode,
            node,
            kind,
            access,
            permissions,
            errseq_seen: core::cell::Cell::new(errseq_seen),
            opened_stat: stat,
            opened_epochs,
            ra_expected_folio: core::sync::atomic::AtomicU64::new(u64::MAX),
            ra_window: core::sync::atomic::AtomicUsize::new(1),
            known_size: core::sync::atomic::AtomicU64::new(stat.size),
            seq_next_off: core::cell::Cell::new(0),
            seq_streak: core::cell::Cell::new(0),
            seq_window: core::cell::RefCell::new(SeqFolioWindow::empty()),
        })
    }
    /// Complete an existing-inode open after the mount authority resolved the
    /// path with options.follow_links and checked traversal/effective grants.
    /// Missing-file creation belongs to the serialized namespace owner, never
    /// a lookup/create retry here. Creation permissions do not change an
    /// existing inode's grants. No mutation precedes access/type validation.
    fn open_with_metadata(inner:crate::ext4_channel::File<'c,'h>,storage:u64,options:native::OpenOptions,permissions:Permissions,now:Timestamp,stat:aluminos_ext4::Metadata)->native::Result<Self>{
        Self::open_with_metadata_preopened(inner, storage, options, permissions, now, stat, None, None)
    }
    fn open_with_metadata_preopened(
        inner: crate::ext4_channel::File<'c, 'h>,
        storage: u64,
        options: native::OpenOptions,
        permissions: Permissions,
        now: Timestamp,
        stat: aluminos_ext4::Metadata,
        pre_errseq: Option<u32>,
        opened_epochs: Option<(u64, u64, u64, u64)>,
    ) -> native::Result<Self> {
        let mount_id = inner.mount_id();
        let rollback = || {
            if pre_errseq.is_some() && (stat.mode & 0xf000) == 0x8000 {
                let _mask = crate::ext4_channel::Mask::new(inner.host());
                let _ = crate::file_cache::on_close(crate::file_cache::InodeKey::new(mount_id, stat.inode));
            }
        };
        if options.truncate && !options.access.writable() {
            rollback();
            return Err(Error::Denied);
        }
        if options.create && options.exclusive {
            rollback();
            return Err(Error::AlreadyExists);
        }
        let file = Self::adopt_metadata_inner(inner, storage, options.access, permissions, stat, pre_errseq, opened_epochs)?;
        let kind = file.kind;
        if options.directory && kind!=FileKind::Directory { return Err(Error::NotDirectory) }
        if kind==FileKind::Directory && (options.access.writable() || options.truncate) { return Err(Error::IsDirectory) }
        if options.truncate {
            let need_truncate = if kind == FileKind::Regular {
                let key = file.cache_key();
                stat.size != 0
                    || crate::file_cache::is_dirty(key)
                    || crate::file_cache::is_writeback_in_flight(key)
            } else {
                true
            };
            if need_truncate {
                file.truncate(0,now)?;
                let _mask = crate::ext4_channel::Mask::new(file.inner.host());
                crate::vfs_cache::invalidate_inode(file.mount_id, file.live_inode());
            }
        }
        Ok(file)
    }
    fn resolve_virtual_handle(&self) -> native::Result<()> {
        if !crate::file_cache::is_virtual_inode(self.live_inode()) { return Ok(()); }
        match self.inner.materialize_if_virtual() {
            Ok(real) => self.inode.set(real),
            Err(aluminos_ext4::Error::NotFound) => {
                // A lost redirect is not proof of unlink. Only an open,
                // unlinked virtual regular file can keep a RAM-only identity.
                let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                if self.kind != FileKind::Regular
                    || !self.node.as_ref().is_some_and(|node| node.orphan())
                    || !crate::vfs_cache::get_virtual_meta(self.mount_id, self.initial_inode)
                        .is_some_and(|meta| meta.links == 0)
                {
                    return Err(Error::Io);
                }
            }
            Err(e) => return Err(error(e)),
        }
        Ok(())
    }
    pub fn prepare_lock(&self) -> native::Result<()> {
        if self.kind != FileKind::Regular { return Err(Error::Unsupported); }
        self.resolve_virtual_handle()
    }
    fn lock_identity(&self)->native::Result<aluminos_filesystem::locks::File>{
        if self.kind!=FileKind::Regular{return Err(Error::Unsupported)}
        // Also called from close/dup2 under the descriptor lock. Never issue
        // an RPC here, including when a different file has outstanding locks.
        let ino = self.live_inode();
        // Channel identity already selects the volume. Logical st_dev labels
        // must not split locks if two components assign different labels.
        Ok(aluminos_filesystem::locks::File{storage:0,object:u64::from(ino)})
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
        if !self.inner.has_any_locks() {
            return if self.inner.is_admitted_and_open() { Ok(()) } else { Err(Error::BadHandle) };
        }
        let file=self.lock_identity()?;
        self.inner.with_locks(|table|{table.release_file(file,u64::from(owner.get()));Ok(())})
    }
    fn directory_inode(&self) -> native::Result<u32> {
        let ino = self.live_inode();
        if !crate::file_cache::is_virtual_inode(ino) { return Ok(ino); }
        let real = self.inner.materialize_if_virtual().map_err(error)?;
        self.inode.set(real);
        Ok(real)
    }
    fn directory_authority(&self, write: bool) -> native::Result<()> {
        if write { writable_journal()?; }
        if !self.permissions.execute || write && !self.permissions.write { return Err(Error::Denied) }
        if self.kind != FileKind::Directory { return Err(Error::NotDirectory) }
        Ok(())
    }
    /// Exclusive creation; mount authority supplies identity and effective grants.
    pub fn create_open(&self, name:&str, options:aluminos_ext4::CreateOptions,
        access:native::Access, permissions:Permissions)->native::Result<Self>{
        self.directory_authority(true)?;
        if access.readable()&&!permissions.read || access.writable()&&!permissions.write{return Err(Error::Denied)}
        let inner=self.inner.create_open(name,options).map_err(|e| error(e))?;
        {
            let _mask = crate::ext4_channel::Mask::new(inner.host());
            let new_inode = inner.opened_metadata().inode;
            crate::file_cache::discard_for_new_inode(crate::file_cache::InodeKey::new(inner.mount_id(), new_inode), inner.opened_metadata().generation);
            crate::vfs_cache::on_create(self.mount_id, self.live_inode(), name.as_bytes(), Some(new_inode));
        }
        Self::adopt(inner,self.storage,access,permissions)
    }
    /// Creation identity/generation is supplied by the trusted mount authority.
    pub fn create(&self, name: &str, options: aluminos_ext4::CreateOptions) -> native::Result<u32> {
        self.directory_authority(true)?;
        let inode = self.inner.create(name,options).map_err(|e| error(e))?;
        let _mask = crate::ext4_channel::Mask::new(self.inner.host());
        // A bare create holds no file lease. The number can be recycled
        // before this reply arrives. Only a pinned open can adopt its generation.
        crate::vfs_cache::on_create(self.mount_id, self.live_inode(), name.as_bytes(), Some(inode));
        Ok(inode)
    }
    pub fn symlink(&self, name: &str, target: &[u8], options: aluminos_ext4::CreateOptions) -> native::Result<u32> {
        self.directory_authority(true)?;
        let inode = self.inner.symlink(name,target,options).map_err(|e| error(e))?;
        let _mask = crate::ext4_channel::Mask::new(self.inner.host());
        crate::vfs_cache::on_create(self.mount_id, self.live_inode(), name.as_bytes(), Some(inode));
        Ok(inode)
    }
    pub fn readlink(&self, name: &str, output: &mut [u8]) -> native::Result<usize> {
        self.directory_authority(false)?; self.inner.readlink(name,output).map_err(|e| error(e))
    }
    pub fn remove(&self, name: &str, directory: bool, now: Timestamp) -> native::Result<()> {
        self.directory_authority(true)?; let (seconds,nanos)=mutation_time(now)?;
        let self_ino = self.directory_inode()?;
        let _reservation = NamespaceReservation::acquire(self_ino, self_ino)?;
        let prep = {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            crate::vfs_cache::on_remove_prepare(self.mount_id, self_ino, name.as_bytes())
        };
        let removed_ino = self.inner.remove(name,directory,seconds,nanos).map_err(|e| error(e))?;
        let _mask = crate::ext4_channel::Mask::new(self.inner.host());
        invalidate_namespace()?;
        crate::vfs_cache::on_remove_commit_inode(self.mount_id, self_ino, name.as_bytes(), removed_ino, prep);
        Ok(())
    }
    pub fn rename_noreplace(&self, old: &str, destination: &Self, new: &str, now: Timestamp) -> native::Result<()> {
        self.directory_authority(true)?; destination.directory_authority(true)?; let (seconds,nanos)=mutation_time(now)?;
        if self.mount_id != destination.mount_id { return Err(Error::Unsupported); }
        let src_ino = self.directory_inode()?;
        let dst_ino = destination.directory_inode()?;
        let _reservation = NamespaceReservation::acquire(src_ino, dst_ino)?;
        let prep = {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            crate::vfs_cache::on_rename_prepare(self.mount_id, src_ino, old.as_bytes(), dst_ino, new.as_bytes())
        };
        let inodes = self.inner.rename_noreplace(old,&destination.inner,new,seconds,nanos).map_err(|e| error(e))?;
        let _mask = crate::ext4_channel::Mask::new(self.inner.host());
        invalidate_namespace()?;
        crate::vfs_cache::on_rename_commit_inodes(self.mount_id, src_ino, old.as_bytes(), dst_ino, new.as_bytes(), inodes, prep, false);
        Ok(())
    }
    pub fn link(&self, old: &str, destination: &Self, new: &str, now: Timestamp) -> native::Result<()> {
        self.directory_authority(false)?; destination.directory_authority(true)?; let (seconds,nanos)=mutation_time(now)?;
        let src_ino = self.live_inode();
        let dst_ino = destination.live_inode();
        let prep = {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            crate::vfs_cache::on_link_prepare(self.mount_id, src_ino, old.as_bytes())
        };
        let target_ino = self.inner.link(old,&destination.inner,new,seconds,nanos).map_err(|e| error(e))?;
        let _mask = crate::ext4_channel::Mask::new(self.inner.host());
        crate::vfs_cache::on_link_commit_inode(self.mount_id, dst_ino, new.as_bytes(), target_ino, prep);
        Ok(())
    }
    pub fn directory_path(&self,output:&mut[u8])->native::Result<usize>{
        let n=self.inner.directory_path(output).map_err(|e| error(e))?;
        if n>output.len(){return Err(Error::NameTooLong)}Ok(n)
    }
    pub fn metadata(&self) -> native::Result<Metadata> {
        self.resolve_virtual_handle()?;
        if !self.access.writable() && !crate::file_cache::is_virtual_inode(self.initial_inode) {
            if let Some((ns_gen, ic_epoch, wb_seq, fc_seq)) = self.opened_epochs {
                let fc_ok = self.kind != FileKind::Regular
                    || crate::file_cache::shard_seq(
                        crate::file_cache::InodeKey::new(self.mount_id, self.initial_inode).shard_index(),
                    ) == fc_seq;
                if fc_ok
                    && crate::vfs_cache::namespace_gen() == ns_gen
                    && crate::vfs_cache::icache_epoch() == ic_epoch
                    && crate::vfs_cache::writeback_seq() == wb_seq
                {
                    return metadata(self.opened_stat, self.storage, self.permissions);
                }
            }
        }
        let cached = {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            let wb_seq = crate::vfs_cache::writeback_seq();
            let live_ino = self.live_inode();
            crate::vfs_cache::get_inode(self.mount_id, live_ino).and_then(|hit| {
                if !hit.stat_valid {
                    return None;
                }
                let mut stat = crate::vfs_cache::from_cached_metadata(hit.meta);
                if self.kind == FileKind::Regular {
                    let key = crate::file_cache::InodeKey::new(self.mount_id, live_ino);
                    let ov = crate::file_cache::stat_overlay(key);
                    if crate::file_cache::is_virtual_inode(live_ino) {
                        stat.size = ov.logical_size.unwrap_or(0);
                    } else if ov.pending {
                        stat.size = ov.logical_size?;
                    } else if ov.generation != hit.file_cache_gen
                        || crate::vfs_cache::writeback_seq() != wb_seq
                    {
                        return None;
                    }
                }
                Some(stat)
            })
        };
        if let Some(stat) = cached {
            return metadata(stat, self.storage, self.permissions);
        }
        let ns_gen = crate::vfs_cache::namespace_gen();
        let ic_epoch = crate::vfs_cache::icache_epoch();
        let wb_seq = crate::vfs_cache::writeback_seq();
        let written_before = crate::ext4_channel::io_bytes().written;
        let stat = self.inner.metadata().map_err(|e| error(e))?;
        let mut meta = metadata(stat, self.storage, self.permissions)?;
        {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            let is_reg = self.kind == FileKind::Regular;
            let key = self.cache_key();
            let ov = if is_reg {
                crate::file_cache::stat_overlay(key)
            } else {
                crate::file_cache::InodeStatOverlay::default()
            };
            let write_raced = is_reg
                && (crate::ext4_channel::io_bytes().written != written_before
                    || crate::vfs_cache::writeback_seq() != wb_seq);
            if !ov.pending && !write_raced {
                let fc_gen = if is_reg { ov.generation } else { 0 };
                crate::vfs_cache::put_inode_if_gen(self.mount_id, stat, fc_gen, ns_gen, ic_epoch);
            }
            if ov.pending {
                if let Some(sz) = ov.logical_size {
                    meta.length = sz;
                }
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
    pub fn opened_inode(&self) -> u32 { self.live_inode() }
    pub fn snapshot_directory(&self) -> native::Result<Directory<'h>> {
        if !self.access.readable() { return Err(Error::Denied) }
        if self.kind != FileKind::Directory { return Err(Error::NotDirectory) }
        self.resolve_virtual_handle()?;
        let live_ino = self.live_inode();
        if crate::vfs_cache::has_pending_namespace() {
            let virtual_children = {
                let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                crate::vfs_cache::list_virtual_children(self.mount_id, live_ino)
            };
            for child in virtual_children {
                match self.inner.materialize_virtual_inode(child.inode) {
                    Ok(_) | Err(aluminos_ext4::Error::NotFound) => {}
                    Err(e) => return Err(error(e)),
                }
            }
        }
        {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            if let Some(entries) = crate::vfs_cache::get_dir(self.mount_id, live_ino) {
                return Ok(Directory(DirectoryInner::Cached { host: self.inner.host(), entries: Some(entries) }));
            }
        }
        let ns_gen = crate::vfs_cache::namespace_gen();
        let snapshot = self.inner.snapshot_directory().map_err(|e| error(e))?;
        let live_ino = self.live_inode();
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
                        live_ino,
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
                crate::vfs_cache::put_dir_if_gen(self.mount_id, live_ino, alloc::sync::Arc::clone(&arc), ns_gen);
                let extra = crate::vfs_cache::list_virtual_children(self.mount_id, live_ino);
                if extra.is_empty() {
                    Some(arc)
                } else {
                    let mut merged = alloc::vec::Vec::with_capacity(arc.len() + extra.len());
                    merged.extend_from_slice(&arc);
                    merged.extend(extra);
                    Some(alloc::sync::Arc::from(merged))
                }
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
            return self.inner.read_at(offset, output).map_err(|e| error(e));
        }
        let key = self.cache_key();
        // Zero-lock sequential 1 MiB (16 x 64 KiB) folio batch cursor for clean
        // sequential reads: activates only once sequential access is detected
        // so random 4 KiB reads never bounce Arc refcounts, while multi-threaded
        // sequential readers amortize one shard RwLock over 128 x 8 KiB reads.
        let is_seq = offset == self.seq_next_off.get();
        let streak = if is_seq {
            self.seq_streak.get().saturating_add(1)
        } else {
            0
        };
        self.seq_streak.set(streak);
        if streak >= 2 && output.len() <= crate::file_cache::FOLIO_BYTES {
            let folio_bytes = crate::file_cache::FOLIO_BYTES as u64;
            let folio_idx = offset / folio_bytes;
            let rel = (offset - folio_idx * folio_bytes) as usize;
            if rel.saturating_add(output.len()) <= crate::file_cache::FOLIO_BYTES {
                let epoch = crate::file_cache::clean_invalidation_epoch_for(key);
                {
                    let win = self.seq_window.borrow();
                    if win.count > 0
                        && win.epoch == epoch
                        && folio_idx >= win.start_idx
                        && (folio_idx - win.start_idx) < win.count as u64
                    {
                        if let Some(ref fb) = win.folios[(folio_idx - win.start_idx) as usize] {
                            let slice = fb.as_slice();
                            let flen = slice.len();
                            if rel < flen {
                                let take = (flen - rel).min(output.len());
                                if take == output.len() || flen < crate::file_cache::FOLIO_BYTES {
                                    output[..take].copy_from_slice(&slice[rel..rel + take]);
                                    self.seq_next_off.set(offset.saturating_add(take as u64));
                                    return Ok(take);
                                }
                            } else if flen < crate::file_cache::FOLIO_BYTES {
                                return Ok(0);
                            }
                        }
                    }
                }
                let mut batch: [Option<crate::file_cache::FolioBytes>; SEQ_WINDOW_FOLIOS] =
                    [const { None }; SEQ_WINDOW_FOLIOS];
                let count = crate::file_cache::try_get_clean_folios_batch(key, folio_idx, &mut batch);
                if count > 0 {
                    let result = if let Some(ref fb) = batch[0] {
                        let slice = fb.as_slice();
                        let flen = slice.len();
                        if rel < flen {
                            let take = (flen - rel).min(output.len());
                            if take == output.len() || flen < crate::file_cache::FOLIO_BYTES {
                                output[..take].copy_from_slice(&slice[rel..rel + take]);
                                Some(take)
                            } else {
                                None
                            }
                        } else if flen < crate::file_cache::FOLIO_BYTES {
                            Some(0)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if crate::file_cache::clean_invalidation_epoch_for(key) == epoch {
                        let old = core::mem::replace(
                            &mut *self.seq_window.borrow_mut(),
                            SeqFolioWindow {
                                start_idx: folio_idx,
                                count,
                                epoch,
                                folios: batch,
                            },
                        );
                        if old.count > 0 {
                            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                            drop(old);
                        }
                    } else {
                        let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                        drop(batch);
                    }
                    if let Some(got) = result {
                        self.seq_next_off.set(offset.saturating_add(got as u64));
                        return Ok(got);
                    }
                }
            }
        }
        // `file_cache::try_read` masks local IRQs inside its per-shard `RwLock::read()`.
        let cached = crate::file_cache::try_read(key, offset, output);
        if cached.hit {
            self.seq_next_off.set(offset.saturating_add(cached.bytes as u64));
            return Ok(cached.bytes);
        }
        // Virtual files have no on-disk backing yet: unwritten holes read as
        // zeroes and offsets at/past `logical_size` return EOF without IPC.
        if crate::file_cache::is_virtual_inode(self.live_inode()) {
            let sz = cached.logical_size.unwrap_or(0);
            if offset >= sz {
                return Ok(0);
            }
            let take = output.len().min((sz - offset) as usize);
            output[..take].fill(0);
            let (final_len, _) = crate::file_cache::finish_read_miss(
                key,
                offset,
                output,
                take,
                cached.generation,
            );
            self.seq_next_off.set(offset.saturating_add(final_len as u64));
            return Ok(final_len);
        }
        // On a clean positional miss inside a single 64 KiB folio, read-around
        // up to the remaining file bytes (capped at 64 KiB) so subsequent
        // sequential reads hit on the client CPU with zero ext4 IPC.
        let folio_bytes = crate::file_cache::FOLIO_BYTES as u64;
        let folio_idx = offset / folio_bytes;
        let folio_base = folio_idx * folio_bytes;
        let rel = (offset - folio_base) as usize;
        let known_size = cached
            .logical_size
            .unwrap_or_else(|| self.known_size.load(core::sync::atomic::Ordering::Relaxed));
        // Cache individual 64 KiB folios for positional/buffered reads
        // (`<= FOLIO_BYTES`) regardless of total file size, so large archives,
        // databases, and shared libraries get full page-cache acceleration.
        // Large one-shot streaming reads (e.g. 1 MiB PE/shader-cache loads)
        // naturally bypass this block because `output.len() > FOLIO_BYTES`.
        let folio_want = known_size
            .saturating_sub(folio_base)
            .min(folio_bytes) as usize;
        if !cached.has_dirty
            && rel.saturating_add(output.len()) <= crate::file_cache::FOLIO_BYTES
        {
            const MAX_RA_FOLIOS: usize = 16;
            let expected = self
                .ra_expected_folio
                .load(core::sync::atomic::Ordering::Relaxed);
            let prev_win = self.ra_window.load(core::sync::atomic::Ordering::Relaxed);
            let ramp = if expected == folio_idx {
                prev_win.saturating_mul(2).clamp(2, MAX_RA_FOLIOS)
            } else if folio_idx == 0 && prev_win <= 1 && known_size >= 1024 * 1024 {
                // Reading from byte 0 of a >= 1 MiB file: open with a 256 KiB
                // initial window so ext4 readahead ramps straight to full NVMe QD.
                4
            } else {
                1
            };
            // Snap multi-folio ramps to 1 MiB (`MAX_RA_FOLIOS`) boundaries so
            // steady-state 1 MiB reads align with ext4's 1 MiB speculative
            // readahead entries (zero-copy single-entry Clean hits, zero
            // cross-entry heap assembly copies).
            let align_rem = MAX_RA_FOLIOS - (folio_idx as usize % MAX_RA_FOLIOS);
            let n_folios = ramp.min(align_rem);
            let ra_bytes = (n_folios as u64)
                .saturating_mul(folio_bytes)
                .min(known_size.saturating_sub(folio_base))
                .min(aluminos_ext4::MAX_READ_BYTES as u64) as usize;
            if n_folios > 1 && ra_bytes > crate::file_cache::FOLIO_BYTES {
                let mut raw = self.inner.read_at_owned(folio_base, ra_bytes).map_err(|e| error(e))?;
                let raw_len = raw.len();
                let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                // Fast zero-copy path: slice the page-backed `ReadBuffer` into
                // 64 KiB `FolioBytes` views and insert the entire batch under ONE
                // `file_cache` shard write lock (verifying clean/linked/gen atomically).
                let mut copy = 0usize;
                let mut cached_folios = 0u64;
                let mut inserted_fast = false;
                if raw_len > 0 {
                    let mut batch: [Option<crate::file_cache::FolioBytes>; MAX_RA_FOLIOS] =
                        [const { None }; MAX_RA_FOLIOS];
                    let mut pos = 0usize;
                    let mut idx = 0usize;
                    let mut sliced_ok = true;
                    while pos < raw_len && idx < MAX_RA_FOLIOS {
                        let end = (pos + crate::file_cache::FOLIO_BYTES).min(raw_len);
                        match raw.slice(pos..end) {
                            Ok(sub) => {
                                batch[idx] = Some(crate::folio_pool::read_buffer_to_folio_bytes(sub));
                            }
                            Err(_) => {
                                sliced_ok = false;
                                break;
                            }
                        }
                        pos = end;
                        idx += 1;
                    }
                    if sliced_ok && idx > 0 {
                        let inserted = crate::file_cache::put_clean_folios_batch_if_gen(
                            key,
                            folio_idx,
                            &mut batch[..idx],
                            cached.generation,
                        );
                        if inserted == idx {
                            let avail = raw_len.min(crate::file_cache::FOLIO_BYTES).saturating_sub(rel);
                            copy = output.len().min(avail);
                            if copy > 0 {
                                output[..copy].copy_from_slice(&raw[rel..rel + copy]);
                            }
                            cached_folios = idx as u64;
                            inserted_fast = true;
                        }
                    }
                }
                if !inserted_fast {
                    for (idx, chunk) in raw
                        .chunks(crate::file_cache::FOLIO_BYTES)
                        .enumerate()
                    {
                        let chunk_off = folio_base + (idx as u64) * folio_bytes;
                        let page_backed = crate::folio_pool::FolioClass::for_len(chunk.len())
                            .and_then(crate::folio_pool::alloc_for_dma)
                            .and_then(|mut fb| {
                                if fb.set_len(chunk.len()) {
                                    fb.as_mut_slice().copy_from_slice(chunk);
                                    Some(fb)
                                } else {
                                    None
                                }
                            });
                        if let Some(mut fb) = page_backed {
                            let (eff, can_cache_clean) = crate::file_cache::finish_read_miss(
                                key,
                                chunk_off,
                                fb.as_mut_slice(),
                                chunk.len(),
                                cached.generation,
                            );
                            fb.truncate(eff);
                            if idx == 0 {
                                let avail = fb.len().saturating_sub(rel);
                                copy = output.len().min(avail);
                                if copy > 0 {
                                    output[..copy].copy_from_slice(&fb.as_slice()[rel..rel + copy]);
                                }
                            }
                            if can_cache_clean && !fb.is_empty() {
                                crate::file_cache::put_clean_folio_bytes_if_gen(
                                    key,
                                    folio_idx + idx as u64,
                                    fb.into_folio_bytes(),
                                    cached.generation,
                                );
                            }
                        } else {
                            let mut exact = alloc::vec::Vec::new();
                            if exact.try_reserve_exact(chunk.len()).is_ok() {
                                exact.extend_from_slice(chunk);
                                let (eff, can_cache_clean) = crate::file_cache::finish_read_miss(
                                    key,
                                    chunk_off,
                                    &mut exact,
                                    chunk.len(),
                                    cached.generation,
                                );
                                exact.truncate(eff);
                                if idx == 0 {
                                    let avail = exact.len().saturating_sub(rel);
                                    copy = output.len().min(avail);
                                    if copy > 0 {
                                        output[..copy].copy_from_slice(&exact[rel..rel + copy]);
                                    }
                                }
                                if can_cache_clean && !exact.is_empty() {
                                    crate::file_cache::put_clean_folio_if_gen(
                                        key,
                                        folio_idx + idx as u64,
                                        alloc::sync::Arc::new(exact),
                                        cached.generation,
                                    );
                                }
                            } else if idx == 0 {
                                let avail = chunk.len().saturating_sub(rel);
                                copy = output.len().min(avail);
                                if copy > 0 {
                                    output[..copy].copy_from_slice(&chunk[rel..rel + copy]);
                                }
                            }
                        }
                        cached_folios += 1;
                    }
                }
                drop(raw);
                self.ra_expected_folio.store(
                    folio_idx.saturating_add(cached_folios.max(1)),
                    core::sync::atomic::Ordering::Relaxed,
                );
                self.ra_window
                    .store(ramp, core::sync::atomic::Ordering::Relaxed);
                self.seq_next_off.set(offset.saturating_add(copy as u64));
                return Ok(copy);
            }
            self.ra_expected_folio.store(
                folio_idx.saturating_add(1),
                core::sync::atomic::Ordering::Relaxed,
            );
            self.ra_window
                .store(ramp, core::sync::atomic::Ordering::Relaxed);
        }
        if !cached.has_dirty
            && rel == 0
            && known_size > 0
            && folio_want > 0
            && output.len() >= folio_want
            && output.len() <= crate::file_cache::FOLIO_BYTES
        {
            let got = self.inner.read_at(offset, output).map_err(|e| error(e))?;
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            let (final_len, can_cache_clean) =
                crate::file_cache::finish_read_miss(key, offset, output, got, cached.generation);
            let complete_folio =
                final_len == crate::file_cache::FOLIO_BYTES || got < output.len();
            if can_cache_clean && complete_folio && final_len > 0 && final_len <= crate::file_cache::FOLIO_BYTES {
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
            self.seq_next_off.set(offset.saturating_add(final_len as u64));
            return Ok(final_len);
        }
        if !cached.has_dirty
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
                let got = self.inner.read_at(folio_base, folio.as_mut_slice()).map_err(|e| error(e))?;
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
                let got = self.inner.read_at(folio_base, &mut folio).map_err(|e| error(e))?;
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
        // Bound the slice handed to `finish_read_miss` to the exact `MAX_READ_BYTES`
        // window requested from `ext4_channel`: otherwise a bounded 1 MiB disk read on
        // a larger buffer (e.g. a 19 MiB `mmap` read) would look like short disk EOF
        // and cause `finish_read_miss` to zero-fill `[1 MiB..19 MiB)`.
        let out_len = output.len();
        let req_len = out_len.min(aluminos_ext4::MAX_READ_BYTES);
        let req_out = &mut output[..req_len];
        let got = self.inner.read_at(offset, req_out).map_err(|e| error(e))?;
        if out_len >= 256 * 1024 * 1024 && !cached.has_dirty && !crate::file_cache::has_any_pending() {
            return Ok(got);
        }
        let _mask = crate::ext4_channel::Mask::new(self.inner.host());
        let (final_len, can_cache_clean) =
            crate::file_cache::finish_read_miss(key, offset, req_out, got, cached.generation);
        let end = offset.saturating_add(final_len as u64);
        let first_aligned = offset.div_ceil(folio_bytes).saturating_mul(folio_bytes);
        if can_cache_clean
            && !cached.has_dirty
            && first_aligned < end
            && (first_aligned.saturating_add(folio_bytes) <= end || got < req_len)
            && out_len < 256 * 1024 * 1024
            && crate::folio_pool::is_initialized()
        {
            let mut pos = first_aligned;
            while pos.saturating_add(folio_bytes) <= end {
                let idx = pos / folio_bytes;
                let slice_off = (pos - offset) as usize;
                if let Some(mut fb) =
                    crate::folio_pool::alloc_for_dma(crate::folio_pool::FolioClass::Large64K)
                {
                    if fb.set_len(crate::file_cache::FOLIO_BYTES) {
                        fb.as_mut_slice().copy_from_slice(
                            &req_out[slice_off..slice_off + crate::file_cache::FOLIO_BYTES],
                        );
                        crate::file_cache::put_clean_folio_bytes_if_gen(
                            key,
                            idx,
                            fb.into_folio_bytes(),
                            cached.generation,
                        );
                    }
                }
                pos = pos.saturating_add(folio_bytes);
            }
            // Also cache the final partial EOF tail folio when a multi-folio read
            // reached true EOF (`got < req_len`), so > 64 KiB files read via
            // `std::fs::read` (rg, rustc, esbuild, git) become 100% resident in
            // `file_cache` and qualify for zero-IPC `CachedReadOpen::Lazy`!
            if pos < end && got < req_len {
                let tail_len = (end - pos) as usize;
                let idx = pos / folio_bytes;
                let slice_off = (pos - offset) as usize;
                if let Some(class) = crate::folio_pool::FolioClass::for_len(tail_len) {
                    if let Some(mut fb) = crate::folio_pool::alloc_for_dma(class) {
                        if fb.set_len(tail_len) {
                            fb.as_mut_slice()
                                .copy_from_slice(&req_out[slice_off..slice_off + tail_len]);
                            crate::file_cache::put_clean_folio_bytes_if_gen(
                                key,
                                idx,
                                fb.into_folio_bytes(),
                                cached.generation,
                            );
                        }
                    }
                }
            }
        }
        self.seq_next_off.set(offset.saturating_add(final_len as u64));
        Ok(final_len)
    }

    // A disconnected open inode keeps its dirty overlay until the last close.
    // It cannot be reopened by the background writer and has no path to persist.
    fn drain_writeback(&self) -> native::Result<DrainResult> {
        use crate::file_cache::Drain;
        let key = self.cache_key();
        let mut durable = false;
        loop {
            let step = {
                let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                crate::file_cache::drain_step(key)
            };
            match step {
                Drain::Wait => {
                    durable = false;
                    self.inner.wait_writeback(key);
                    if !self.inner.is_admitted_and_open() { return Err(Error::Io); }
                }
                Drain::Flush(plan) => durable = self.flush_plan(plan)?,
                Drain::Clean => return Ok(if durable { DrainResult::Durable } else { DrainResult::NeedsBarrier }),
                Drain::Orphan => return Ok(DrainResult::Orphan),
            }
        }
    }

    /// Flush a single writeback plan to durable ext4 JBD2 storage.
    /// Only a durable final batch covers the preceding plans. A later deferred
    /// write, truncate or competing writer requires another barrier.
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
        let mut disk_size = 0;
        if plan.pre_truncate.is_some() || plan.runs.is_empty() {
            match self.inner.metadata() {
                Ok(meta) => disk_size = meta.size,
                Err(e) => res = Err(map_fs_err(e)),
            }
        }
        if res.is_ok() && let Some(sz) = plan.pre_truncate {
            if sz != disk_size {
                if let Err(e) = self.inner.truncate(sz, seconds, nanos) {
                    res = Err(map_fs_err(e));
                } else {
                    disk_size = sz;
                }
            }
        }
        if res.is_ok() {
            if !plan.runs.is_empty() {
                // Commit all runs + optional sparse final_size in ONE JBD2 transaction.
                // `write_batch` clamps `target_size = parked.inode.size.max(min_size)`,
                // so passing `plan.final_size` directly skips a redundant `metadata()` RPC.
                let min_size = plan.final_size;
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
                    }
                }
            }
        }
        {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            crate::file_cache::finish_writeback_and_recycle(key, res, plan.runs);
        }
        self.inner.writeback_done();
        if res.is_err() {
            let _mask = crate::ext4_channel::Mask::new(self.inner.host());
            if let Some((seq, _)) = crate::file_cache::check_errseq(key, self.errseq_seen.get()) {
                self.errseq_seen.set(seq);
            }
        }
        res.map(|()| committed_durable).map_err(|e| match e {
            aluminos_filesystem::Error::NoSpace => Error::NoSpace,
            aluminos_filesystem::Error::ReadOnly => Error::ReadOnly,
            _ => Error::Io,
        })
    }

    pub fn write(&self, position: native::WritePosition, input: &[u8], now: Timestamp) -> native::Result<native::WriteResult> {
        writable_journal()?;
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
            let (bytes, next) = self.inner.write(offset, &input[..count], now.seconds as u64, now.nanos).map_err(|e| error(e))?;
            if bytes != count || next > i64::MAX as u64 { return Err(Error::Io) }
            return Ok(native::WriteResult { bytes, next })
        }

        let mut key = self.cache_key();
        // Backpressure: if global dirty bytes reached hard_limit, wake the ext4
        // owner and drain this inode or yield before staging more dirty memory.
        if crate::file_cache::needs_throttle() {
            self.inner.notify_owner();
            if crate::file_cache::is_virtual_inode(key.inode) {
                if let Ok(real_ino) = self.inner.materialize_if_virtual() {
                    self.inode.set(real_ino);
                    key = self.cache_key();
                }
            }
            let own_plan = if !crate::file_cache::is_virtual_inode(key.inode) {
                let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                crate::file_cache::take_inode_plan(key)
            } else {
                None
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

        let now_ns = self.inner.host().now_ns();
        let mtime_secs = now.seconds as u64;
        let mtime_nanos = now.nanos;
        let (next, should_wake) = match offset {
            Some(off) => {
                let wake = if let Some(wake) = crate::file_cache::stage_write_if_known(
                    key,
                    off,
                    &input[..count],
                    now_ns,
                    mtime_secs,
                    mtime_nanos,
                ) {
                    wake
                } else {
                    let disk_size = if crate::file_cache::is_virtual_inode(self.live_inode()) {
                        0
                    } else {
                        self.inner.metadata().map_err(|e| error(e))?.size
                    };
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
                let disk_size = match crate::file_cache::known_logical_size(key) {
                    Some(sz) => sz,
                    None => {
                        if crate::file_cache::is_virtual_inode(self.live_inode()) {
                            0
                        } else {
                            self.inner.metadata().map_err(|e| error(e))?.size
                        }
                    }
                };
                let max_end = MAX_EXT4_FILE_SIZE.min(i64::MAX as u64);
                let staged = crate::file_cache::stage_append(
                    key,
                    &input[..count],
                    disk_size,
                    now_ns,
                    mtime_secs,
                    mtime_nanos,
                    max_end,
                );
                staged.ok_or(Error::Overflow)?
            }
        };
        self.known_size
            .fetch_max(next, core::sync::atomic::Ordering::Relaxed);
        crate::ext4_channel::record_written_bytes(count);
        if should_wake {
            self.inner.notify_owner();
        }
        Ok(native::WriteResult { bytes: count, next })
    }
    pub fn truncate(&self, size: u64, now: Timestamp) -> native::Result<()> {
        writable_journal()?;
        if !self.access.writable() { return Err(Error::Denied) }
        if now.seconds < 0 || now.nanos >= 1_000_000_000 { return Err(Error::Invalid) }
        if size > MAX_EXT4_FILE_SIZE || now.seconds as u64 > 0x7fffffff { return Err(Error::Unsupported) }
        if self.kind == FileKind::Regular {
            let key = self.cache_key();
            if crate::file_cache::is_virtual_inode(key.inode) {
                let now_ns = self.inner.host().now_ns();
                let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                crate::file_cache::truncate(key, size, now_ns);
            } else {
                self.drain_writeback()?;
                self.inner.truncate(size, now.seconds as u64, now.nanos).map_err(error)?;
                // Preserve both the live prefix and any concurrent unlink. Disk
                // already reflects the truncate, so do not enqueue it again.
                let _mask = crate::ext4_channel::Mask::new(self.inner.host());
                crate::file_cache::trim_dirty_tail(key, size);
                crate::vfs_cache::invalidate_inode(self.mount_id, self.live_inode());
            }
        } else {
            self.inner.truncate(size, now.seconds as u64, now.nanos).map_err(error)?;
        }
        self.known_size.store(size, core::sync::atomic::Ordering::Relaxed);
        Ok(())
    }
    pub fn sync(&self, data_only: bool) -> native::Result<()> {
        if crate::derpl_bridge::vj_read().aborted { return Err(Error::Io); }
        self.resolve_virtual_handle()?;
        if self.kind == FileKind::Regular {
            let key = self.cache_key();
            // W2(c): Explicit device sync barrier when no `write_batch`
            // transaction durably committed on this `sync()` call. When
            // `write_batch` ran, it already executed a durable `FLUSH + FUA`
            // commit covering all file data, metadata, and prior `pending_tx`.
            if matches!(self.drain_writeback()?, DrainResult::NeedsBarrier) {
                self.inner.sync(data_only).map_err(|e| error(e))?;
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
        self.inner.sync(data_only).map_err(|e| error(e))
    }
}
fn map_pending_error(err: crate::vfs_cache::VfsPendingError) -> Error {
    use crate::vfs_cache::VfsPendingError as E;
    match err {
        E::AlreadyExists => Error::AlreadyExists,
        E::NotFound => Error::Missing,
        E::NotDirectory => Error::NotDirectory,
        E::IsDirectory => Error::IsDirectory,
        E::NotEmpty => Error::DirectoryNotEmpty,
        E::Denied => Error::Denied,
        E::InvalidName => Error::Invalid,
        E::CapacityFull => Error::Exhausted,
        E::BusyMaterializing => Error::Busy,
        E::OpenDirectory => Error::Unsupported,
    }
}
fn mutation_time(now: Timestamp) -> native::Result<(u64,u32)> {
    if now.seconds<0 || now.nanos>=1_000_000_000 { return Err(Error::Invalid) }
    Ok((now.seconds as u64,now.nanos))
}
#[track_caller]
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
            let loc = core::panic::Location::caller();
            crate::application_runtime::log_line(format_args!("AluminOS: ext4-io-err source={source:?} at={loc}"));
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

#[cfg(test)]
mod ledger_tests {
    use super::*;

    #[test]
    fn reservation_is_exclusive_through_publication() {
        let held = NamespaceReservation::acquire(20, 10).unwrap();
        assert!(matches!(NamespaceReservation::acquire(10, 20), Err(Error::Busy)));
        assert!(matches!(NamespaceReservation::acquire(20, 20), Err(Error::Busy)));
        let other = NamespaceReservation::acquire(7, 7).unwrap();
        let before = crate::derpl_bridge::vj_epoch_read();
        invalidate_namespace().unwrap();
        let after = crate::derpl_bridge::vj_epoch_read();
        assert!(after.dcache > before.dcache && after.icache > before.icache && after.dircache > before.dircache);
        drop(held);
        drop(NamespaceReservation::acquire(10, 20).unwrap());
        drop(other);
    }
}
