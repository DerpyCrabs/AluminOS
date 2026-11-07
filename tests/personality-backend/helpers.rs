use super::*;
fn now(n: i64) -> Timestamp { Timestamp { seconds: n, nanos: 123 } }
fn permissions() -> Permissions { Permissions { read: true, write: true, execute: true } }
fn store() -> FileStore { FileStore::new(64, PermissionPolicy { root: permissions(), maximum_created: permissions(), allow_create: true }, now(1)).unwrap() }
fn options() -> OpenOptions { OpenOptions { access: Access::ReadWrite, create: true, exclusive: false, truncate: false, directory: false, follow_links: true, permissions: permissions().into() } }
#[test]
fn ram_store_rejects_identity_grants_without_creating_objects() {
    let mut s=store();let mut options=options();
    options.permissions.group=permissions();
    assert_eq!(s.open("/unrepresentable",options,now(2)),Err(Error::Unsupported));
    assert_eq!(s.index("/unrepresentable"),Err(Error::Missing));
    assert_eq!(s.create_directory("/unrepresentable",options.permissions,now(2)),Err(Error::Unsupported));
    assert_eq!(s.index("/unrepresentable"),Err(Error::Missing));
}
#[test]
fn independent_opens_retain_identity_and_append_atomically() {
    let mut s = store();
    let a = s.open("/data", options(), now(2)).unwrap();
    let b = s.open("/data", options(), now(3)).unwrap();
    assert_eq!(a, b);
    assert_eq!(s.write(a, WritePosition::Append, b"ab", now(4)).unwrap().next, 2);
    assert_eq!(s.write(b, WritePosition::Append, b"cd", now(5)).unwrap().next, 4);
    let mut out = [0; 4]; assert_eq!(s.read(a, 0, &mut out, now(6)), Ok(4)); assert_eq!(&out, b"abcd");
    let m = s.metadata(a).unwrap();
    assert_eq!(m.object, 2); assert_eq!(m.storage, 0); assert_eq!(m.modified, now(5)); assert_eq!(m.accessed, now(6));
}
#[test]
fn sparse_zeroing_truncate_and_failures_preserve_bytes() {
    let mut s = store(); let a = s.open("/data", options(), now(1)).unwrap();
    s.write(a, WritePosition::At(3), b"xy", now(2)).unwrap();
    assert_eq!(s.write(a, WritePosition::At(64), b"bad", now(3)), Err(Error::Overflow));
    let mut out = [9; 8]; assert_eq!(s.read(a, 0, &mut out, now(4)), Ok(5)); assert_eq!(out, [0,0,0,b'x',b'y',9,9,9]);
    let mut o = options(); o.truncate = true; assert_eq!(s.open("/data", o, now(5)), Ok(a)); assert_eq!(s.metadata(a).unwrap().length, 0);
    assert_eq!(s.read(0, 0, &mut out, now(6)), Err(Error::IsDirectory)); assert_eq!(out, [0,0,0,b'x',b'y',9,9,9]);
    assert_eq!(s.read(a, 0, &mut out, Timestamp { seconds: 1, nanos: 1_000_000_000 }), Err(Error::Invalid));
}
#[test]
fn policies_and_relative_directory_capability() {
    let mut s = store(); let a = s.open("/data", options(), now(1)).unwrap();
    assert_eq!(s.relative(0, b"data").unwrap().object, s.metadata(a).unwrap().object);
    assert_eq!(s.relative(a, b"data"), Err(Error::NotDirectory));
    assert_eq!(s.relative(0, b"../data").unwrap().object, s.metadata(a).unwrap().object);
    assert_eq!(s.relative(0, b"/data"), Err(Error::Invalid));
    let mut o = options(); o.exclusive = true; assert_eq!(s.open("/data", o, now(1)), Err(Error::AlreadyExists));
    s.policy.allow_create = false; assert_eq!(s.open("/new", options(), now(1)), Err(Error::Denied));
    assert_eq!(s.fs.metadata("/new"), Err(aluminos_filesystem::Error::NotFound));
    s.policy.allow_create = true; s.policy.maximum_created.write = false;
    assert_eq!(s.open("/new", options(), now(1)), Err(Error::Denied));
}
#[test]
fn copied_outputs_never_change_on_failure() {
    let mut out = [42; 3]; assert_eq!(copy_output(b"long", &mut out), Err(Error::Overflow)); assert_eq!(out, [42;3]);
    assert_eq!(path(b""), Err(Error::Invalid)); assert_eq!(path(b"/a//b"), Err(Error::Invalid)); assert_eq!(path(b"/a\0"), Err(Error::Invalid));
    assert_eq!(path(b"/a/.."), Err(Error::Invalid)); assert_eq!(path(b"/"), Ok("/"));
}
#[test]
fn wait_tokens_remain_pinned_until_last_waiter_returns() {
    let mut r = WaitRegistry::new(); let first = r.acquire(0x1000).unwrap(); let second = r.acquire(0x1000).unwrap();
    assert!(Arc::ptr_eq(&first, &second)); r.release(0x1000); drop(first);
    assert!(Arc::ptr_eq(&second, &r.find(0x1000).unwrap()));
    // A wake does not unregister: runnable-but-not-returned waiter remains live.
    let wake = r.find(0x1000).unwrap(); drop(wake);
    assert!(r.entries.iter().flatten().any(|e| e.address == 0x1000));
    r.release(0x1000); assert!(r.find(0x1000).is_none());
    let replacement = r.acquire(0x1000).unwrap(); assert!(!Arc::ptr_eq(&second, &replacement)); drop(second);
    r.release(0x1000); drop(replacement); assert!(r.entries.iter().all(Option::is_none));
}
#[test]
fn wait_registry_grows_and_reuses_storage_without_aliasing_live_tokens() {
    let mut r = WaitRegistry::new(); let mut held = Vec::new();
    for i in 0..1025 { held.push(r.acquire(i).unwrap()); }
    assert!(Arc::ptr_eq(&held[1], &r.acquire(1).unwrap())); r.release(1);
    r.release(0); let next = r.acquire(1025).unwrap(); assert!(!Arc::ptr_eq(&held[0], &next));
    assert!(Arc::ptr_eq(&held[1], &r.find(1).unwrap()));
}

#[test]
fn files_and_paths_grow_past_fixture_limits() {
    let mut s=FileStore::new(isize::MAX as usize,PermissionPolicy {
        root:permissions(),maximum_created:permissions(),allow_create:true,
    },now(1)).unwrap();
    for n in 0..257 {s.open(&format!("/file-{n}"),options(),now(1)).unwrap();}
    let long=format!("/{}","p".repeat(8193));
    let index=s.open(&long,options(),now(1)).unwrap();
    assert_eq!(s.index(path(long.as_bytes()).unwrap()).unwrap(),index);
    let root=s.snapshot(0).unwrap();
    assert!(root.entries.iter().any(|e|e.name.len()==8193));
    let paths:Vec<_>=(0..257).map(|n|format!("/resource-{n}")).collect();
    let input:Vec<_>=paths.iter().map(|name|ResourceFile{path:name.as_bytes(),data:b"resource"}).collect();
    let mut resources=FileStore::new(isize::MAX as usize,PermissionPolicy {
        root:permissions(),maximum_created:permissions(),allow_create:true,
    },now(1)).unwrap();
    resources.install_resources(&input,now(1)).unwrap();
    assert_eq!(resources.objects.len(),258);
}

#[test]
fn partial_entropy_failure_never_publishes_staging() {
    let mut output = [77; 16];
    fn fail(bytes: &mut [u8]) -> Result<()> { bytes[..8].fill(19); Err(Error::Io) }
    assert_eq!(staged_entropy(&mut output, fail), Err(Error::Io));
    assert_eq!(output, [77; 16]);
    fn fill(bytes: &mut [u8]) -> Result<()> { bytes.fill(19); Ok(()) }
    assert_eq!(staged_entropy(&mut output, fill), Ok(()));
    assert_eq!(output, [19;16]);
}

#[test]
fn resource_import_owned_readonly_tree_and_relative_lookup() {
    let mut s = FileStore::new(64, PermissionPolicy {
        root: Permissions { read: true, write: false, execute: true },
        maximum_created: permissions(), allow_create: false,
    }, now(1)).unwrap();
    let mut data = *b"font bytes";
    s.install_resources(&[ResourceFile { path: b"/res/fonts/font.ttf", data: &data },
        ResourceFile { path: b"/res/fonts.conf", data: b"config" }], now(2)).unwrap();
    data.fill(0);
    let mut read = options(); read.create = false; read.access = Access::Read;
    let i = s.open("/res/fonts/font.ttf", read, now(3)).unwrap();
    let mut out = [0; 10]; assert_eq!(s.read(i, 0, &mut out, now(4)), Ok(10)); assert_eq!(&out, b"font bytes");
    let m = s.metadata(i).unwrap(); assert_eq!(m.modified, now(2)); assert!(!m.permissions.write); assert!(!m.permissions.execute);
    let dir = s.index("/res/fonts").unwrap(); assert!(s.metadata(dir).unwrap().permissions.execute);
    assert_eq!(s.relative(dir, b"font.ttf").unwrap().object, m.object);
    assert_eq!(s.open("/res/fonts/font.ttf", options(), now(5)), Err(Error::Denied));
    assert_eq!(s.write(i, WritePosition::At(0), b"bad", now(5)), Err(Error::Denied));
    assert_eq!(s.open("/res/fonts/new", options(), now(5)), Err(Error::Denied));
    assert_eq!(s.install_resources(&[], now(5)), Err(Error::Busy));
}
#[test]
fn resource_import_invalid_batch_is_atomic_and_retryable() {
    let cases: &[&[ResourceFile<'_>]] = &[
        &[ResourceFile {path:b"/res/a",data:b"ok"},ResourceFile {path:b"/res/a",data:b"dup"}],
        &[ResourceFile {path:b"/res/a",data:b"ok"},ResourceFile {path:b"/res/a/child",data:b"bad"}],
        &[ResourceFile {path:b"/res/a/child",data:b"ok"},ResourceFile {path:b"/res/a",data:b"bad"}],
        &[ResourceFile {path:b"/res/a",data:b"ok"},ResourceFile {path:b"/res/../bad",data:b"bad"}],
        &[ResourceFile {path:b"/res/a",data:b"ok"},ResourceFile {path:b"/",data:b"bad"}],
        &[ResourceFile {path:b"/res/a",data:b"ok"},ResourceFile {path:b"relative",data:b"bad"}],
    ];
    for batch in cases {
        let mut s = store(); let root = s.metadata(0).unwrap();
        assert!(s.install_resources(batch, now(2)).is_err());
        assert_eq!(s.objects.len(), 1); assert_eq!(s.metadata(0).unwrap(), root);
        assert_eq!(s.fs.metadata("/res"), Err(aluminos_filesystem::Error::NotFound));
        s.install_resources(&[ResourceFile {path:b"/res/good",data:b"ok"}], now(3)).unwrap();
    }
}
#[test]
fn resource_import_limits_pristine_state_and_ancestor_permissions() {
    let mut s = store(); let large = [0; 65];
    assert_eq!(s.install_resources(&[ResourceFile {path:b"/ok",data:b"ok"}, ResourceFile {path:b"/large",data:&large}],now(2)),Err(Error::Overflow));
    assert_eq!(s.objects.len(),1);
    let names: Vec<String> = (0..64).map(|n| alloc::format!("/d{n}/file")).collect();
    let files: Vec<ResourceFile<'_>> = names.iter().map(|p| ResourceFile {path:p.as_bytes(),data:b""}).collect();
    s.install_resources(&files,now(2)).unwrap();assert_eq!(s.objects.len(),129);
    s.open("/ordinary",options(),now(2)).unwrap();
    assert_eq!(s.install_resources(&[],now(3)),Err(Error::Busy));
    let mut s = store(); s.install_resources(&[ResourceFile {path:b"/res/fonts/a",data:b"a"}],now(2)).unwrap();
    assert_eq!(s.open("/res/fonts/new", options(), now(3)), Err(Error::Denied));
    // Bootstrap import does not grant ordinary callers a permissions bypass,
    // and leaves constructor-authorized root creation intact.
    assert!(s.open("/ordinary", options(), now(3)).is_ok());
    let dir=s.index("/res/fonts").unwrap(); s.objects[dir].metadata.permissions.execute=false;
    let mut read=options();read.create=false;read.access=Access::Read;
    assert_eq!(s.open("/res/fonts/a",read,now(3)),Err(Error::Denied));
}

#[test]
fn resource_import_requires_actual_exclusive_store_ownership() {
    let mut owner = Arc::new(store());
    let capability = Arc::clone(&owner);
    assert!(matches!(exclusive(&mut owner), Err(Error::Busy)));
    assert_eq!(capability.objects.len(), 1);
    drop(capability);
    exclusive(&mut owner).unwrap().install_resources(&[], now(2)).unwrap();
    assert_eq!(exclusive(&mut owner).unwrap().install_resources(&[], now(3)), Err(Error::Busy));
}

#[path = "browser_calls.rs"]
mod browser_calls;

#[test]
fn directory_snapshot_owns_names_identity_and_capability_routes() {
    let mut s=store();s.install_resources(&[ResourceFile{path:b"/res/fonts/a.ttf",data:b"abc"},ResourceFile{path:b"/res/fonts/b.ttf",data:b"xyz"}],now(2)).unwrap();
    let dir=s.index("/res/fonts").unwrap();let snapshot=s.snapshot(dir).unwrap();
    assert_eq!(snapshot.len(),4);assert_eq!(snapshot.entry(2).unwrap().name,b"a.ttf");
    let mut o=options();o.create=false;o.access=Access::Read;
    let file=s.relative_open(dir,b"a.ttf",o,now(3)).unwrap();
    assert_eq!(snapshot.entry(2).unwrap().object,s.metadata(file).unwrap().object);
    assert_eq!(s.directory_path(dir,b"../fonts/a.ttf").unwrap(),"/res/fonts/a.ttf");
    assert_eq!(s.directory_path(file,b".."),Err(Error::NotDirectory));
    assert_eq!(s.resolve("/",b"/res/fonts/a.ttf/.."),Err(Error::NotDirectory));
    // Snapshot data remains independently owned after the store is destroyed.
    drop(s);assert_eq!(snapshot.entry(3).unwrap().name,b"b.ttf");
}

#[test]
fn mapping_population_partial_error_and_immutable_admission(){
    let mut m=metadata(2,FileKind::Regular,permissions(),now(1));m.length=4100;
    assert_eq!(file_view_plan(m,0,4096,MappingAccess::ReadOnly,FileView::Immutable,7168),Err(Error::Unsupported));
    m.permissions.write=false;
    assert_eq!(file_view_plan(m,4096,4,MappingAccess::ReadOnly,FileView::Immutable,7168),Ok((1,4)));
    assert_eq!(file_view_plan(m,8192,4,MappingAccess::ReadOnly,FileView::Private,7168),Err(Error::Unsupported));
    let mut bytes=[0x55;8];let mut calls=0;
    populate_view(&mut bytes,5,10,|offset,out|{calls+=1;let n=out.len().min(2);out[..n].fill(offset as u8);Ok(n)}).unwrap();
    assert_eq!(calls,3);assert_eq!(bytes,[10,10,12,12,14,0,0,0]);
    assert_eq!(populate_view(&mut bytes,5,0,|_,_|Ok(0)),Err(Error::Io));
    assert_eq!(populate_view(&mut bytes,5,0,|_,_|Err(Error::Interrupted)),Err(Error::Interrupted));
}

#[test]
fn file_mapping_uses_supplied_platform_capacity() {
    let mut m=metadata(2,FileKind::Regular,permissions(),now(1));
    m.length=32*1024*1024;
    assert_eq!(file_view_plan(m,0,m.length as usize,MappingAccess::ReadWrite,FileView::Private,7168),Err(Error::Exhausted));
    assert_eq!(file_view_plan(m,0,m.length as usize,MappingAccess::ReadWrite,FileView::Private,8192),Ok((8192,m.length as usize)));
}

#[test]
fn wait_registry_owners_can_cross_cpu_boundaries() {
    fn transferable<T: Send>() {}
    transferable::<WaitRegistry>();
}

#[test]
fn directory_creation_obeys_parent_capability_and_is_atomic_on_failure() {
    let mut s = store();
    s.create_directory("/profile", permissions().into(), now(2)).unwrap();
    let parent = s.index("/profile").unwrap();
    assert_eq!(s.metadata(parent).unwrap().kind, FileKind::Directory);
    let child = s.directory_path(parent, b"cache").unwrap();
    s.create_directory(&child, permissions().into(), now(3)).unwrap();
    let count = s.objects.len();
    assert_eq!(s.create_directory("/profile", permissions().into(), now(4)), Err(Error::AlreadyExists));
    assert_eq!(s.create_directory("/missing/child", permissions().into(), now(4)), Err(Error::Missing));
    s.open("/file", options(), now(4)).unwrap();
    assert_eq!(s.create_directory("/file/child", permissions().into(), now(5)), Err(Error::NotDirectory));
    s.objects[parent].metadata.permissions.write = false;
    assert_eq!(s.create_directory("/profile/denied", permissions().into(), now(5)), Err(Error::Denied));
    assert!(s.fs.metadata("/profile/denied").is_err());
    assert_eq!(s.objects.len(), count + 1);
    s.policy.maximum_created.execute = false;
    assert_eq!(s.create_directory("/denied", permissions().into(), now(5)), Err(Error::Denied));
    assert!(s.fs.metadata("/denied").is_err());
}

#[test]
fn disk_private_mapping_rejects_shared_even_for_readonly_inode(){
    let mut m=metadata(2,FileKind::Regular,permissions(),now(1));m.length=4100;m.permissions.write=false;
    assert_eq!(disk_view_plan(m,4096,4,MappingAccess::ReadWrite,FileView::Private,7168),Ok((1,4)));
    assert_eq!(disk_view_plan(m,0,4,MappingAccess::ReadOnly,FileView::Immutable,7168),Err(Error::Unsupported));
    m.kind=FileKind::Directory;
    assert_eq!(disk_view_plan(m,0,4,MappingAccess::ReadOnly,FileView::Private,7168),Err(Error::Unsupported));
}
