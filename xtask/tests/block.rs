use std::{
    fs,
    io::{Seek, SeekFrom, Write},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
use xtask::{
    Arch, ImageCase,
    block::{self, TestDisk},
    launch, qemu_args_for_case,
};
static NEXT: AtomicU64 = AtomicU64::new(0);
fn directory() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("target/block-host-tests");
    let path = root.join(format!(
        "{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&path).unwrap();
    path
}
#[test]
fn new_owned_disk_and_whole_image_comparison_exclude_neighbor_corruption() {
    let directory = directory();
    let mut disk = TestDisk::create(&directory, false).unwrap();
    assert!(TestDisk::create(&directory, false).is_err());
    let initial = fs::read(disk.path()).unwrap();
    assert_eq!(initial.len(), 65536);
    assert!(disk.verify().is_err());
    let mut file = fs::OpenOptions::new()
        .write(true)
        .open(disk.path())
        .unwrap();
    file.seek(SeekFrom::Start(17 * 512)).unwrap();
    file.write_all(
        &(0..512)
            .map(|i| ((i * 13 + 109) % 256) as u8)
            .collect::<Vec<_>>(),
    )
    .unwrap();
    file.sync_all().unwrap();
    assert!(disk.verify().is_ok());
    file.seek(SeekFrom::Start(18 * 512)).unwrap();
    file.write_all(&[255]).unwrap();
    assert!(disk.verify().is_err());
    assert_eq!(
        &fs::read(disk.path()).unwrap()[..17 * 512],
        &initial[..17 * 512]
    );
}
#[test]
fn readonly_and_symlink_inputs_never_authorize_existing_disk() {
    let directory = directory();
    let mut disk = TestDisk::create(&directory, true).unwrap();
    assert!(disk.verify().is_ok());
    fs::write(disk.path(), vec![0; 65536]).unwrap();
    assert!(disk.verify().is_err());
    let other = directory.join("other");
    fs::write(&other, b"preserve").unwrap();
    let replacement = directory.join("link");
    std::os::unix::fs::symlink(&other, &replacement).unwrap();
    fs::rename(disk.path(), directory.join("preserved-before-link.raw")).unwrap();
    fs::rename(&replacement, disk.path()).unwrap();
    assert!(disk.verify().is_err());
    assert_eq!(fs::read(other).unwrap(), b"preserve");
    let blocked = directory.join("blocked");
    fs::create_dir(&blocked).unwrap();
    std::os::unix::fs::symlink(disk.path(), blocked.join("block-test.raw")).unwrap();
    assert!(TestDisk::create(&blocked, false).is_err());
}
#[test]
fn arm_block_launch_is_explicit_and_closed() {
    for case in [
        ImageCase::Block,
        ImageCase::BlockReadOnly,
        ImageCase::BlockShortUsed,
        ImageCase::BlockBadId,
        ImageCase::BlockTimeout,
    ] {
        let args = qemu_args_for_case(
            Arch::Aarch64,
            std::path::Path::new("/own/fat"),
            std::path::Path::new("/own/code"),
            std::path::Path::new("/own/vars"),
            case,
        );
        launch::validate_base_for_case(Arch::Aarch64, case, &args).unwrap();
        assert!(launch::validate_base_for_case(Arch::X86_64, case, &args).is_err());
        assert!(!ImageCase::ALL.contains(&case));
        for (before, after) in [
            ("512M", "8192M"),
            ("4", "1"),
            (block::DEVICE, "virtio-blk-pci,drive=native_block"),
        ] {
            let mut wrong = args.clone();
            let i = wrong.iter().position(|a| a == before).unwrap();
            wrong[i] = after.into();
            assert!(launch::validate_base_for_case(Arch::Aarch64, case, &wrong).is_err());
        }
        let mut missing = args.clone();
        let i = missing.iter().position(|a| a == block::DEVICE).unwrap();
        missing.drain(i - 1..=i);
        assert!(launch::validate_base_for_case(Arch::Aarch64, case, &missing).is_err());
        let mut writable_boot = args.clone();
        let boot = writable_boot
            .iter()
            .position(|a| a.contains("file=fat:ro:"))
            .unwrap();
        writable_boot[boot] = writable_boot[boot].replace("readonly=on", "readonly=off");
        assert!(launch::validate_base_for_case(Arch::Aarch64, case, &writable_boot).is_err());
        let mut wrong_mode = args.clone();
        let disk = wrong_mode
            .iter()
            .position(|a| a.starts_with("if=none,id=native_block,"))
            .unwrap();
        wrong_mode[disk] = if case.block_read_only() {
            wrong_mode[disk].replace("readonly=on", "readonly=off")
        } else {
            wrong_mode[disk].replace("readonly=off", "readonly=on")
        };
        assert!(launch::validate_base_for_case(Arch::Aarch64, case, &wrong_mode).is_err());
        let mut unsafe_drive = args.clone();
        let i = unsafe_drive
            .iter()
            .position(|a| a.starts_with("if=none,id=native_block,"))
            .unwrap();
        unsafe_drive[i] = unsafe_drive[i].replace("block-test.raw", "user-disk.raw");
        assert!(launch::validate_base_for_case(Arch::Aarch64, case, &unsafe_drive).is_err());
    }
}
#[test]
fn firmware_handoff_source_hashes_are_mandatory() {
    let real = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf();
    block::authenticate_sources(&real).unwrap();
    let shadow = directory();
    for name in [
        "toolchains/firmware/arm/evidence/source-excerpts/OvmfPkg/VirtioBlkDxe/VirtioBlk.c",
        "toolchains/firmware/arm/qemu-evidence/source/hw/block/virtio-blk.c",
    ] {
        let path = shadow.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, fs::read(real.join(name)).unwrap()).unwrap();
    }
    block::authenticate_sources(&shadow).unwrap();
    let path = shadow.join("toolchains/firmware/arm/qemu-evidence/source/hw/block/virtio-blk.c");
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(b"changed").unwrap();
    assert!(block::authenticate_sources(&shadow).is_err());
}
#[test]
fn serial_requires_real_handoff_bounds_and_completion_order() {
    let serial = "AluminOS: BLOCK handoff initial-status=0 reset-readback=0 boot1001=unclaimed\nAluminOS: BLOCK geometry sectors=128 bytes=512 readonly=false\nAluminOS: BLOCK read lba=0 bytes=512 pattern=verified\nAluminOS: BLOCK read lba=127 bytes=512 pattern=verified\nAluminOS: BLOCK bounds end=rejected overflow=rejected\nAluminOS: BLOCK write lba=17 submitted=512 busy=preserved completed=512\nAluminOS: BLOCK reread lba=17 bytes=512 pattern=verified\nAluminOS: BLOCK PASS\nAluminOS: TEST PASS\n";
    block::classify(serial, false).unwrap();
    for wrong in [
        serial.replace("initial-status=0", "initial-status=1"),
        serial.replace("completed=512", "completed=0"),
        serial.replace("lba=127", "lba=128"),
        serial.replace("BLOCK PASS", "BLOCK FAIL"),
        format!("{serial}AluminOS: BLOCK PASS\n"),
    ] {
        assert!(block::classify(&wrong, false).is_err());
    }
    let mut lines: Vec<_> = serial.lines().collect();
    lines.swap(5, 6);
    assert!(block::classify(&lines.join("\n"), false).is_err());
}

fn fault_serial(kind: &str) -> String {
    let (actual, observed, error) = match kind {
        "short-used" => (513, 512, "Device"),
        "bad-used-id" => (0, 1, "Device"),
        "timeout" => (1, 0, "Timeout"),
        _ => panic!("test kind"),
    };
    format!(
        "AluminOS: BLOCK handoff initial-status=0 reset-readback=0 boot1001=unclaimed\nAluminOS: BLOCK geometry sectors=128 bytes=512 readonly=true\nAluminOS: BLOCK injected-observation kind={kind} actual={actual} observed={observed} count=1\nAluminOS: BLOCK rejected error={error} sticky=true\nAluminOS: BLOCK quarantine frames-before=1024 frames-after=1024 retained=true\nAluminOS: BLOCK PASS\nAluminOS: TEST PASS\n"
    )
}
#[test]
fn observed_fault_requires_real_scalar_identity_sticky_rejection_and_retained_frames() {
    for kind in ["short-used", "bad-used-id", "timeout"] {
        let serial = fault_serial(kind);
        block::classify_fault(&serial, kind).unwrap();
        let limit = if kind == "timeout" { 4_000_000 } else { 100_000 };
        block::classify_fault(&serial.replace("count=1", &format!("count={limit}")), kind).unwrap();
        for wrong in [
            serial.replace("initial-status=0", "initial-status=1"),
            serial.replace("readonly=true", "readonly=false"),
            serial.replace("count=1", "count=0"),
            serial.replace("count=1", &format!("count={}", limit + 1)),
            serial
                .replace("actual=513", "actual=512")
                .replace("actual=0", "actual=1")
                .replace("actual=1 ", "actual=2 "),
            serial.replace("sticky=true", "sticky=false"),
            serial.replace("frames-after=1024", "frames-after=1025"),
            serial.replace(
                "frames-before=1024 frames-after=1024",
                "frames-before=0 frames-after=0",
            ),
            serial.replace("BLOCK PASS", "BLOCK FAIL"),
            format!(
                "{serial}AluminOS: BLOCK write lba=17 submitted=512 busy=preserved completed=512\n"
            ),
            format!("{serial}AluminOS: BLOCK PASS\n"),
        ] {
            assert!(
                block::classify_fault(&wrong, kind).is_err(),
                "accepted {wrong}"
            );
        }
        let mut lines: Vec<_> = serial.lines().collect();
        lines.swap(2, 3);
        assert!(block::classify_fault(&lines.join("\n"), kind).is_err());
    }
    assert!(block::classify_fault(&fault_serial("timeout"), "short-used").is_err());
    assert!(block::classify_fault(&fault_serial("timeout"), "unknown").is_err());
}

#[test]
fn ext4_fixture_is_owned_readonly_and_detects_changed_bytes() {
    let directory=directory();
    let mut disk=TestDisk::create_ext4(&directory).unwrap();
    assert!(TestDisk::create_ext4(&directory).is_err());
    assert_eq!(fs::metadata(disk.path()).unwrap().len(),128*1024*1024);
    assert!(disk.verify().unwrap().contains("changed-sectors=0"));
    let mut file=fs::OpenOptions::new().write(true).open(disk.path()).unwrap();
    file.seek(SeekFrom::Start(128*1024*1024-1)).unwrap();
    file.write_all(&[255]).unwrap();file.sync_all().unwrap();
    assert!(disk.verify().is_err());
}
#[test]
fn ext4_profile_and_evidence_are_distinct_from_raw_block() {
    let case=ImageCase::Ext4Read;
    assert!(case.is_block() && case.block_read_only());
    for arch in [Arch::Aarch64,Arch::X86_64] {
        let fat=PathBuf::from("/tmp/ext4-test/fat");
        let args=qemu_args_for_case(arch,&fat,&PathBuf::from("/tmp/CODE.fd"),&PathBuf::from("/tmp/VARS.fd"),case);
        launch::validate_base_for_case(arch,case,&args).unwrap();
        let contract=std::str::from_utf8(launch::contract_for_case(arch,case)).unwrap();
        assert!(contract.contains("fresh-owned-ext4-134217728-bytes"));
        assert!(!contract.contains("fresh-owned-raw-65536-bytes"));
    }
    let good="AluminOS: EXT4 read path=/lost+found/nested bytes=69632 chunks=17 holes=8 content=verified\nAluminOS: EXT4 PASS\nAluminOS: TEST PASS\n";
    block::classify_ext4(good).unwrap();
    for bad in [good.replace("69632","69631"),good.replace("holes=8","holes=7"),good.replace("AluminOS: EXT4 PASS\n",""),format!("{good}AluminOS: BLOCK FAIL corrupt\n"),format!("{good}{good}")] {
        assert!(block::classify_ext4(&bad).is_err());
    }
}

#[test]
fn ext4_replay_requires_exact_write_and_keeps_recovery_marker() {
    let directory=directory();
    let mut disk=TestDisk::create_ext4_replay(&directory).unwrap();
    let initial=fs::read(disk.path()).unwrap();
    assert_ne!(initial[1024+96]&4,0);
    assert!(disk.verify().is_err()); // A VM that did nothing must fail.
    let query=std::process::Command::new("debugfs").args(["-R","bmap /extent-probe 0"]).arg(disk.path()).output().unwrap();
    let block=String::from_utf8(query.stdout).unwrap().trim().parse::<u64>().unwrap();
    let mut file=fs::OpenOptions::new().write(true).open(disk.path()).unwrap();
    file.seek(SeekFrom::Start(block*4096)).unwrap();
    file.write_all(&[b'R';4096]).unwrap();file.sync_all().unwrap();
    assert!(disk.verify().unwrap().contains("changed-sectors=8"));
    assert_eq!(&fs::read(disk.path()).unwrap()[1024..2048],&initial[1024..2048]);
    // Illegally clearing dirty, even with correct replay data, is rejected.
    file.seek(SeekFrom::Start(1024+96)).unwrap();
    file.write_all(&[initial[1024+96]&!4]).unwrap();file.sync_all().unwrap();
    assert!(disk.verify().is_err());
}
#[test]
fn ext4_replay_profile_and_completion_evidence_are_explicit() {
    let case=ImageCase::Ext4Replay;
    assert!(case.is_block() && !case.block_read_only());
    for arch in [Arch::Aarch64,Arch::X86_64] {
        let args=qemu_args_for_case(arch,&PathBuf::from("/tmp/ext4-test/fat"),&PathBuf::from("/tmp/CODE.fd"),&PathBuf::from("/tmp/VARS.fd"),case);
        launch::validate_base_for_case(arch,case,&args).unwrap();
        assert!(launch::validate_base_for_case(arch,ImageCase::Ext4Read,&args).is_err());
        let contract=std::str::from_utf8(launch::contract_for_case(arch,case)).unwrap();
        assert!(contract.contains("fresh-owned-ext4-134217728-bytes"));
        assert!(contract.contains("block-mode=read-write"));
    }
    let good="AluminOS: EXT4 replay blocks=2 flush=completed dirty=preserved\nAluminOS: EXT4 recovery journal=empty super=clean flushes=3 file=verified positional=verified handles=2 mount=verified paths=verified\nAluminOS: EXT4 overwrite offset=113 bytes=2711 data=journaled inode=journaled checkpoint=verified\nAluminOS: EXT4 append bytes=4096 size=73728 allocation=journaled checkpoint=verified\nAluminOS: EXT4 writable handles=3 directories=1 aliases=coherent mutations=2 syncs=3 release=clean\nAluminOS: EXT4 orphans=2 close=non-lifo aliases=coherent release=clean\nAluminOS: EXT4 PASS\nAluminOS: TEST PASS\n";
    block::classify_ext4_replay(good).unwrap();
    for bad in [good.replace("completed","submitted"),good.replace("blocks=2","blocks=1"),good.replace("preserved","cleared"),good.replace("AluminOS: EXT4 append bytes=4096 size=73728 allocation=journaled checkpoint=verified\n",""),good.replace("allocation=journaled","allocation=submitted"),good.replace("AluminOS: EXT4 writable handles=3 directories=1 aliases=coherent mutations=2 syncs=3 release=clean\n",""),good.replace("aliases=coherent","aliases=stale"),good.replace("orphans=2","orphans=1"),good.replace("AluminOS: EXT4 orphans=2 close=non-lifo aliases=coherent release=clean\n",""),format!("{good}{good}")] {
        assert!(block::classify_ext4_replay(&bad).is_err());
    }
    assert!(block::classify_ext4(good).is_err());
}

#[test]
fn ext4_recovery_expected_image_is_clean_and_extra_mutations_fail() {
    let directory=directory();let mut disk=TestDisk::create_ext4_recovery(&directory).unwrap();
    assert!(disk.verify().is_err());
    // Independent fixture expectations are exercised by the actual VM. Here
    // require that just copying replay data cannot satisfy full recovery.
    let query=std::process::Command::new("debugfs").args(["-R","bmap /extent-probe 0"]).arg(disk.path()).output().unwrap();
    let block=String::from_utf8(query.stdout).unwrap().trim().parse::<u64>().unwrap();
    let mut file=fs::OpenOptions::new().write(true).open(disk.path()).unwrap();
    file.seek(SeekFrom::Start(block*4096)).unwrap();file.write_all(&[b'R';4096]).unwrap();file.sync_all().unwrap();
    assert!(disk.verify().is_err());
}

#[test]
fn namespace_oracle_accepts_linux_result_and_rejects_wrong_payload(){
    let directory=directory();
    let mut disk=TestDisk::create_ext4_namespace(&directory).unwrap();
    assert!(disk.verify().is_err());
    let payload=directory.join("namespace-payload.bin");
    std::fs::write(&payload,(0..4096).map(|i|((i*17+3)%251) as u8).collect::<Vec<_>>()).unwrap();
    let commands=["mkdir /native".to_owned(),"mkdir /native/renamed".to_owned(),format!("write {} /native/renamed/payload",payload.display()),"ln /native/renamed/payload /native/hard".into(),"set_inode_field /native/hard links_count 2".into(),"symlink /native/soft renamed/payload".into()];
    for command in commands{assert!(std::process::Command::new("debugfs").args(["-w","-R"]).arg(command).arg(disk.path()).output().unwrap().status.success());}
    disk.verify().unwrap();
    assert!(std::process::Command::new("debugfs").args(["-w","-R","set_inode_field /native/hard size 1"]).arg(disk.path()).output().unwrap().status.success());
    assert!(disk.verify().is_err());
}
#[test]
fn namespace_profile_requires_all_native_operations(){
    let case=ImageCase::Ext4Namespace;assert!(case.is_block()&&!case.block_read_only());
    for arch in [Arch::Aarch64,Arch::X86_64]{let args=qemu_args_for_case(arch,&PathBuf::from("/tmp/ext4-test/fat"),&PathBuf::from("/tmp/CODE.fd"),&PathBuf::from("/tmp/VARS.fd"),case);launch::validate_base_for_case(arch,case,&args).unwrap();}
    let good="AluminOS: EXT4 SMP owner=0 clients=1,2 rounds=32 lock-conflict=verified lock-handoff=verified restored=true joined=2\nAluminOS: EXT4 parallel reads=4 payloads=verified close-barrier=verified\nAluminOS: EXT4 namespace create=verified move=verified links=verified rmdir=verified cycles=rejected listing=verified stat=verified lstat=verified owner=barriers mailbox=verified task-wait=verified client-api=verified client-directory=verified client-relative=verified client-stat=verified native-stat=verified native-file=verified native-append=verified native-directory=verified nofollow=verified open-kind=verified native-namespace=verified libc-descriptors=verified deferred-close=verified reopen=verified\nAluminOS: EXT4 PASS\nAluminOS: SMP CPU id=0 online=true timer=true sgi=true\nAluminOS: SMP CPU id=1 online=true timer=true sgi=true\nAluminOS: SMP CPU id=2 online=true timer=true sgi=true\nAluminOS: SMP CPU id=3 online=true timer=true sgi=true\nAluminOS: SMP PASS cpus=4\nAluminOS: TEST PASS\n";
    block::classify_ext4_namespace(good).unwrap();
    let original=good.lines().find(|line|line.starts_with("AluminOS: EXT4 namespace ")).unwrap();
    let reboot=good.replace(original,"AluminOS: EXT4 persistence reboot=verified contents=verified metadata=verified links=verified owner=verified reopen=verified");
    block::classify_ext4_namespace_boot(&reboot,true).unwrap();
    let fixture="AluminOS: GPT root identity=verified copies=consistent scope=partition";
    let desktop="AluminOS: EXT4 browser root=mounted profile=/home/browser/profiles";
    for (records,persisted) in [(good,false),(reboot.as_str(),true)] {
        let diagnostic=records.split_once("AluminOS: SMP CPU").unwrap().0;
        let serial=format!("{fixture}\n{diagnostic}{desktop}\nAluminOS: EXT4 shared-root verified\n");
        block::classify_namespace_records(&serial,persisted,false).unwrap();
        for bad in [serial.replace(fixture,""), serial.replace(desktop,""),
                    serial.replace(desktop,&format!("{desktop}\n{desktop}")),format!("{desktop}\n{fixture}\n{diagnostic}")] {
            assert!(block::classify_namespace_records(&bad,persisted,false).is_err());
        }
    }
    assert!(block::classify_ext4_namespace_boot(good,true).is_err());
    assert!(block::classify_ext4_namespace_boot(&reboot,false).is_err());
    assert!(block::classify_ext4_namespace_boot(&reboot.replace("contents=verified","contents=missing"),true).is_err());

    for bad in [good.replace("id=2 online=true","id=2 online=false"),good.replace("clients=1,2","clients=0,0"),good.replace("AluminOS: SMP PASS cpus=4\n",""),good.replace("move=verified ",""),good.replace("reopen=verified","reopen=submitted"),format!("{good}{good}")]{assert!(block::classify_ext4_namespace(&bad).is_err());}
}

#[test]
fn c_program_oracle_rejects_unexpected_namespace_and_content() {
    let directory=directory();
    let mut disk=TestDisk::create_ext4_program(&directory).unwrap();
    assert_eq!(std::fs::metadata(disk.path()).unwrap().len(),96*1024*1024);
    disk.verify().unwrap();
    let result=std::process::Command::new("debugfs").args(["-w","-R","mkdir /native/leaked"])
        .arg(disk.path()).output().unwrap();assert!(result.status.success());
    assert!(disk.verify().is_err());
    std::fs::copy(directory.join("program-before.raw"),disk.path()).unwrap();
    let result=std::process::Command::new("debugfs").args(["-w","-R","set_inode_field /extent-probe size 1"])
        .arg(disk.path()).output().unwrap();assert!(result.status.success());
    assert!(disk.verify().is_err());
}

#[test]
fn git_oracle_requires_real_repository_and_rejects_missing_head(){
    fn debug(image:&std::path::Path,command:String){
        let output=std::process::Command::new("debugfs").args(["-w","-R"]).arg(command).arg(image).output().unwrap();assert!(output.status.success(),"{output:?}");
    }
    fn populate(image:&std::path::Path,source:&std::path::Path,destination:&str){
        debug(image,format!("mkdir {destination}"));
        for entry in std::fs::read_dir(source).unwrap(){let entry=entry.unwrap();let path=entry.path();let name=entry.file_name().into_string().unwrap();let target=format!("{destination}/{name}");
            if path.is_dir(){populate(image,&path,&target)}else{assert!(path.is_file()&&!path.is_symlink());debug(image,format!("write {} {target}",path.display()));}
        }
    }
    let directory=directory();let mut disk=TestDisk::create_ext4_program_kind(&directory,true).unwrap();
    assert!(disk.verify().is_err());
    assert!(disk.prepare_git_step(1).is_err());
    disk.prepare_git_step(0).unwrap();
    assert!(disk.prepare_git_step(0).is_err());
    let source=directory.join("git-source");
    let output=std::process::Command::new("git").args(["init","--bare","--template=","--initial-branch=main"]).arg(&source).output().unwrap();assert!(output.status.success(),"{output:?}");
    populate(disk.path(),&source,"/native/repository");
    let captured=directory.join("git-output.bin");std::fs::write(&captured,b"Initialized\n").unwrap();
    debug(disk.path(),format!("write {} /native/git-output",captured.display()));disk.verify().unwrap();
    disk.prepare_git_step(1).unwrap();assert!(disk.verify().is_err(),"empty repository cannot pass object stage");
    let output=std::process::Command::new("git").arg(format!("--git-dir={}",source.display())).args(["hash-object","-w"]).arg(directory.join("git-payload.bin")).output().unwrap();
    assert!(output.status.success(),"{output:?}");
    let oid=String::from_utf8(output.stdout).unwrap();let oid=oid.trim();
    let object=source.join("objects").join(&oid[..2]).join(&oid[2..]);
    debug(disk.path(),format!("mkdir /native/repository/objects/{}",&oid[..2]));
    debug(disk.path(),format!("write {} /native/repository/objects/{}/{}",object.display(),&oid[..2],&oid[2..]));
    std::fs::write(&captured,format!("{oid}\n")).unwrap();debug(disk.path(),"rm /native/git-output".into());
    debug(disk.path(),format!("write {} /native/git-output",captured.display()));
    disk.verify().unwrap();disk.retain_git_step().unwrap();
    assert!(directory.join("git-step-1.raw").is_file());
    disk.prepare_git_step(2).unwrap();assert!(disk.verify().is_err(),"hash output does not prove native object read");
    debug(disk.path(),"rm /native/git-output".into());
    debug(disk.path(),format!("write {} /native/git-output",directory.join("git-payload.bin").display()));disk.verify().unwrap();
    disk.prepare_git_step(3).unwrap();assert!(disk.verify().is_err(),"object is not an index");
    let run_git=|args:&[&str]|{
        let out=std::process::Command::new("git").arg(format!("--git-dir={}",source.display())).args(args).output().unwrap();
        assert!(out.status.success(),"{out:?}");out.stdout
    };
    run_git(&["update-index","--add","--cacheinfo",&format!("100644,{oid},tracked.bin")]);
    debug(disk.path(),format!("write {} /native/repository/index",source.join("index").display()));
    std::fs::write(&captured,[]).unwrap();debug(disk.path(),"rm /native/git-output".into());
    debug(disk.path(),format!("write {} /native/git-output",captured.display()));disk.verify().unwrap();
    disk.prepare_git_step(4).unwrap();assert!(disk.verify().is_err(),"index is not a tree object");
    let tree=String::from_utf8(run_git(&["write-tree"])).unwrap();let tree=tree.trim();
    debug(disk.path(),format!("mkdir /native/repository/objects/{}",&tree[..2]));
    debug(disk.path(),format!("write {} /native/repository/objects/{}/{}",source.join("objects").join(&tree[..2]).join(&tree[2..]).display(),&tree[..2],&tree[2..]));
    std::fs::write(&captured,format!("{tree}\n")).unwrap();debug(disk.path(),"rm /native/git-output".into());
    debug(disk.path(),format!("write {} /native/git-output",captured.display()));disk.verify().unwrap();
    disk.prepare_git_step(5).unwrap();assert!(disk.verify().is_err(),"tree is not a checkout");
    std::fs::write(&captured,[]).unwrap();debug(disk.path(),"rm /native/git-output".into());
    debug(disk.path(),format!("write {} /native/git-output",captured.display()));
    debug(disk.path(),"mkdir /native/checkout".into());
    debug(disk.path(),format!("write {} /native/checkout/tracked.bin",captured.display()));
    assert!(disk.verify().is_err(),"empty checkout cannot pass");
    debug(disk.path(),"rm /native/checkout/tracked.bin".into());
    debug(disk.path(),format!("write {} /native/checkout/tracked.bin",directory.join("git-payload.bin").display()));
    // debugfs inherits the source file mode; the reference fixture must match
    // the native caller's explicit umask instead of the runner host's mask.
    debug(disk.path(),"set_inode_field /native/checkout/tracked.bin mode 0100644".into());disk.verify().unwrap();
    debug(disk.path(),"set_inode_field /native/checkout/tracked.bin mode 0100666".into());
    assert!(disk.verify().is_err(),"wrong checkout permissions cannot pass");
    debug(disk.path(),"set_inode_field /native/checkout/tracked.bin mode 0100644".into());disk.verify().unwrap();
    disk.prepare_git_step(6).unwrap();assert!(disk.verify().is_err(),"checkout alone does not prove native status");
    std::fs::write(&captured,b"A  tracked.bin\n").unwrap();debug(disk.path(),"rm /native/git-output".into());
    debug(disk.path(),format!("write {} /native/git-output",captured.display()));disk.verify().unwrap();
    assert!(disk.prepare_git_step(7).is_err());
    debug(disk.path(),"rm /native/repository/HEAD".into());assert!(disk.verify().is_err());
}

#[test]
fn sqlite_oracle_requires_persistent_rows_and_final_reclamation(){
    let directory=directory();let mut disk=TestDisk::create_ext4_program(&directory).unwrap();
    assert!(disk.prepare_sqlite_step(1).is_err());disk.prepare_sqlite_step(0).unwrap();
    assert!(disk.prepare_sqlite_step(0).is_err());assert!(disk.verify().is_err());
    let source=directory.join("reference.db");
    let output=std::process::Command::new("python3").args(["-c",r#"
import sqlite3,sys
with sqlite3.connect(sys.argv[1]) as db:
 db.execute('CREATE TABLE profile(origin TEXT PRIMARY KEY,value BLOB NOT NULL)')
 db.executemany('INSERT INTO profile VALUES(?,?)',[('https://a.example',bytes.fromhex('000102ff')),('https://b.example',bytes.fromhex('040506')),('https://c.example',bytes(131089))])
"#]).arg(&source).output().unwrap();assert!(output.status.success(),"{output:?}");
    let disk_path=disk.path().to_owned();
    let debug=|command:String|{
        let output=std::process::Command::new("debugfs").args(["-w","-R"]).arg(command).arg(&disk_path).output().unwrap();
        assert!(output.status.success(),"{output:?}");
    };
    debug(format!("write {} /native/profile.db",source.display()));disk.verify().unwrap();
    disk.retain_sqlite_step().unwrap();assert!(directory.join("sqlite-step-0.raw").is_file());
    let output=std::process::Command::new("python3").args(["-c","import sqlite3,sys; d=sqlite3.connect(sys.argv[1]); d.execute(\"UPDATE profile SET value=x'cc' WHERE origin='https://a.example'\"); d.commit(); d.close()"])
        .arg(&source).output().unwrap();assert!(output.status.success());
    debug("rm /native/profile.db".into());debug(format!("write {} /native/profile.db",source.display()));
    assert!(disk.verify().is_err(),"integrity alone cannot prove committed data");
    disk.prepare_sqlite_step(1).unwrap();
    assert!(disk.verify().is_err(),"hot stage requires a journal, not just a database");
    let output=std::process::Command::new("python3").args(["-c",r#"
import sqlite3,sys,os
with sqlite3.connect(sys.argv[1]) as clean:
 clean.execute("UPDATE profile SET value=x'000102ff' WHERE origin='https://a.example'")
db=sqlite3.connect(sys.argv[1])
db.execute('PRAGMA synchronous=EXTRA')
db.execute('PRAGMA cache_size=1')
db.execute('BEGIN IMMEDIATE')
db.execute("UPDATE profile SET value=x'cc' WHERE origin='https://a.example'")
db.execute("UPDATE profile SET value=zeroblob(262177) WHERE origin='https://c.example'")
# No connection destructor/rollback: dirty pages have spilled with cache_size=1.
os._exit(0)
"#]).arg(&source).output().unwrap();assert!(output.status.success(),"{output:?}");
    debug("rm /native/profile.db".into());debug(format!("write {} /native/profile.db",source.display()));
    let journal=source.with_file_name("reference.db-journal");
    debug(format!("write {} /native/profile.db-journal",journal.display()));disk.verify().unwrap();
    disk.retain_sqlite_step().unwrap();assert!(directory.join("sqlite-step-1.raw").is_file());
    let mut broken=std::fs::read(&journal).unwrap();broken[0]=0;std::fs::write(&journal,&broken).unwrap();
    debug("rm /native/profile.db-journal".into());debug(format!("write {} /native/profile.db-journal",journal.display()));
    assert!(disk.verify().is_err(),"an invalid journal header cannot prove recovery");
    debug("rm /native/profile.db-journal".into());debug("rm /native/profile.db".into());
    disk.prepare_sqlite_step(2).unwrap();disk.verify().unwrap();assert!(disk.prepare_sqlite_step(3).is_err());
}

#[test]
fn program_measurements_require_retirement_and_enforce_resource_bounds(){
    let good="AluminOS: EXT4 workload component_ns=1000 retirement_ns=10 device_reads=2 device_read_bytes=8192 device_writes=3 device_write_bytes=12288 read_hits=4 cache_hit_bytes=2048 flushes=1 peak_clean_bytes=65536 peak_dirty_bytes=4096 peak_device_writes=3\nAluminOS: EXT4 C program owner=stopped mount=clean\n";
    let value=block::program_metrics(good).unwrap();
    assert_eq!(value["measurements"]["component_ns"],1000);
    for bad in [good.replace("owner=stopped","owner=running"),format!("{good}{good}"),
        good.replace("peak_clean_bytes=65536","peak_clean_bytes=65537"),
        good.replace("peak_dirty_bytes=4096","peak_dirty_bytes=65537"),
        good.replace("peak_device_writes=3","peak_device_writes=65"),
        good.replace("device_read_bytes=8192","device_read_bytes=513"),
        good.replace("device_read_bytes=8192","device_read_bytes=512"),
        good.replace("component_ns=1000","component_ns=0"),
        good.replace("flushes=1","flushes=0"),
        good.replace("read_hits=4","read_hits=4 read_hits=4"),
        good.replace("retirement_ns=10 ",""),good.replace("retirement_ns=10","retirement_ns=invalid")]{
        assert!(block::program_metrics(&bad).is_err(),"accepted {bad}");
    }
}

#[test]
fn upstream_profile_oracle_requires_contents_isolation_and_reclamation(){
    let directory=directory();let mut disk=TestDisk::create_ext4_program(&directory).unwrap();
    assert!(disk.prepare_profile_step(1).is_err());disk.prepare_profile_step(0).unwrap();
    assert!(disk.prepare_sqlite_step(0).is_err());assert!(disk.verify().is_err());
    let output=std::process::Command::new("python3").args(["-c",r#"
import sqlite3,sys
from pathlib import Path
for name in ('profile-a','profile-b'):
 with sqlite3.connect(Path(sys.argv[1])/(name+'.db')) as db:
  db.executescript('CREATE TABLE WebStorage(storage_endpoint,storage_key,bottle_key,bottle_value); CREATE TABLE Cookies(name,value,domain,path,secure,http_only,persistent); CREATE TABLE HSTSPolicies(domain,include_sub_domains);')
  if name=='profile-a':
   db.execute("INSERT INTO WebStorage VALUES(2,'https://a.example','key','persistent-value')")
   db.execute("INSERT INTO Cookies VALUES('token','owned','a.example','/',1,1,1)")
   db.execute("INSERT INTO HSTSPolicies VALUES('a.example',1)")
"#]).arg(&directory).output().unwrap();assert!(output.status.success(),"{output:?}");
    let disk_path=disk.path().to_owned();
    let debug=|command:String|{
        let output=std::process::Command::new("debugfs").args(["-w","-R"]).arg(command).arg(&disk_path).output().unwrap();assert!(output.status.success(),"{output:?}");
    };
    for name in ["profile-a","profile-b"]{
        debug(format!("mkdir /native/{name}"));
        for (field,value) in [("uid","1000"),("gid","1000"),("mode","040700")]{debug(format!("set_inode_field /native/{name} {field} {value}"));}
        debug(format!("write {} /native/{name}/Storage.db",directory.join(format!("{name}.db")).display()));
    }
    disk.verify().unwrap();disk.retain_profile_step().unwrap();
    debug("set_inode_field /native/profile-a mode 040755".into());assert!(disk.verify().is_err());
    debug("set_inode_field /native/profile-a mode 040700".into());
    debug("rm /native/profile-b/Storage.db".into());
    debug(format!("write {} /native/profile-b/Storage.db",directory.join("profile-a.db").display()));
    assert!(disk.verify().is_err(),"sharing a valid DB does not prove profile isolation");
    for name in ["profile-a","profile-b"]{debug(format!("rm /native/{name}/Storage.db"));debug(format!("rmdir /native/{name}"));}
    disk.prepare_profile_step(1).unwrap();disk.verify().unwrap();assert!(disk.prepare_profile_step(2).is_err());
}

#[test]
fn browser_root_disk_retains_identity_and_rejects_replacement_and_resize(){
    use std::process::Command;
    let directory=directory();let bundle=directory.join("resources.tar");
    let prepared=Command::new("python3").args(["-c", "import io,tarfile,sys,hashlib\np=sys.argv[1]\nwith tarfile.open(p,'w') as t:\n i=tarfile.TarInfo('res/example');i.size=4;t.addfile(i,io.BytesIO(b'data'))\nprint(hashlib.sha256(open(p,'rb').read()).hexdigest())"]).arg(&bundle).output().unwrap();
    assert!(prepared.status.success());let digest=String::from_utf8(prepared.stdout).unwrap();
    let mut disk=TestDisk::create_browser(&directory,&bundle,digest.trim()).unwrap();
    assert!(disk.verify().unwrap().contains("profile contents require separate acceptance"));
    assert!(disk.prepare_browser_step(1).is_err());disk.prepare_browser_step(0).unwrap();
    assert_eq!(disk.browser_phase(),Some("write"));assert!(disk.prepare_browser_step(0).is_err());
    disk.prepare_browser_step(1).unwrap();assert_eq!(disk.browser_phase(),Some("read"));
    assert!(disk.prepare_browser_step(2).is_err());
    assert!(TestDisk::create_browser(&directory,&bundle,digest.trim()).is_err());
    fs::OpenOptions::new().write(true).open(disk.path()).unwrap().set_len(4096).unwrap();
    assert!(disk.verify().unwrap_err().contains("identity/size"));
    fs::rename(disk.path(),directory.join("retained.raw")).unwrap();
    fs::write(disk.path(),b"replacement").unwrap();
    assert!(disk.verify().unwrap_err().contains("identity/size"));
}
