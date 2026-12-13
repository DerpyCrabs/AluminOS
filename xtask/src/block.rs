//! Disposable owned disk for explicit block diagnostics. No existing disk input.
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
};
pub const DEVICE: &str = "virtio-blk-pci,drive=native_block,disable-legacy=on,disable-modern=off,serial=aluminos-block-test,romfile=";
pub const BYTES: usize = 128 * 512;
pub struct TestDisk {
    path: PathBuf,
    file: File,
    initial: Vec<u8>,
    readonly: bool,
    namespace: bool,
    program:bool,
    git_program:bool,
    git_step:Option<u8>,
    sqlite_step:Option<u8>,
    profile_step:Option<u8>,
    browser_bundle:Option<(PathBuf,String)>,
    browser_step:Option<u8>,
    replay: Option<usize>,
    finalization: Option<(usize,Vec<u8>,Vec<u8>)>,
    finish: bool,
    overwrite:Vec<(usize,Vec<u8>)>,
    device: u64,
    inode: u64,
    bytes: u64,
}
pub fn initial_bytes() -> Vec<u8> {
    (0..BYTES)
        .map(|i| (((i / 512) * 29 + (i % 512) * 7 + 13) % 251) as u8)
        .collect()
}
fn expected_written_sector() -> [u8; 512] {
    std::array::from_fn(|i| ((i * 13 + 109) % 256) as u8)
}

pub fn prepare_runtime_fixture(directory:&Path, diagnostic:&str) -> Result<(),String> {
    let disk = match diagnostic {
        "ext4-namespace" => { TestDisk::create_ext4_namespace(directory)?; return Ok(()); }
        "ext4-read" => TestDisk::create_ext4(directory)?,
        "ext4-replay" => TestDisk::create_ext4_recovery(directory)?,
        _ => { TestDisk::create(directory,diagnostic != "block").map_err(|e|e.to_string())?; return Ok(()); }
    };
    fs::write(directory.join("block-expected.raw"),disk.expected_contents()?).map_err(|e|e.to_string())
}
pub fn verify_runtime_fixture(directory: &Path, diagnostic: &str, serial: &str) -> Result<(), String> {
    if matches!(diagnostic,"ext4-read" | "ext4-replay") {
        let start = "AluminOS: EXT4 fixture begin\n";
        let end = "AluminOS: EXT4 fixture end\n";
        // Serial consoles may supply CRLF. Delimit the independent diagnostic
        // volume so ordinary system-root mount and shutdown records stay intact.
        let serial = serial.replace("\r\n","\n");
        if serial.matches(start).count()!=1 || serial.matches(end).count()!=1 {return Err("missing or duplicate ext4 fixture evidence".into());}
        let (_,tail)=serial.split_once(start).ok_or("missing ext4 begin")?;
        let (records,_) = tail.split_once(end).ok_or("incomplete ext4 fixture evidence")?;
        match diagnostic {
            "ext4-read" => classify_ext4_records(records,false,false)?,
            _ => classify_ext4_records(records,true,false)?,
        }
        let path=directory.join("block-test.raw");
        let equal=Command::new("cmp").arg("--silent").arg(&path).arg(directory.join("block-expected.raw")).status().map_err(|e|e.to_string())?;
        if !equal.success(){return Err("whole ext4 fixture differs from expected contents".into());}
        let recovered = diagnostic == "ext4-replay";
        return verify_ext4_contents(&path,recovered,recovered);
    }
    let readonly = diagnostic != "block";
    match diagnostic {
        "block" | "block-ro" => classify_io(serial, readonly, false)?,
        _ => classify_fault_io(serial, diagnostic.strip_prefix("block-").ok_or("unknown block diagnostic")?, false)?,
    }
    let mut expected = initial_bytes();
    if !readonly { expected[17 * 512..18 * 512].copy_from_slice(&expected_written_sector()); }
    let actual = fs::read(directory.join("block-test.raw")).map_err(|error| error.to_string())?;
    if actual != expected { return Err("diagnostic disk contents differ".into()); }
    Ok(())
}

impl TestDisk {
    /// No caller-supplied image: construct a fresh disposable ext4 volume.
    pub fn create_ext4(directory: &Path) -> Result<Self, String> {
        Self::create_ext4_sized(directory,128*1024*1024)
    }
    fn create_ext4_sized(directory:&Path,bytes:u64)->Result<Self,String>{
        let directory=fs::canonicalize(directory).map_err(|e|e.to_string())?;
        let path=directory.join("block-test.raw");
        let mut file=OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(&path).map_err(|e|e.to_string())?;
        file.set_len(bytes).map_err(|e|e.to_string())?;
        let run=|command: &mut Command, name: &str| -> Result<(),String> {
            let output=command.output().map_err(|e|e.to_string())?;
            fs::write(directory.join(format!("ext4-{name}.stdout")),&output.stdout).map_err(|e|e.to_string())?;
            fs::write(directory.join(format!("ext4-{name}.stderr")),&output.stderr).map_err(|e|e.to_string())?;
            if !output.status.success(){return Err(format!("ext4 {name} failed"));} Ok(())
        };
        run(Command::new("mke2fs").args(["-t","ext4","-F","-b4096","-I256","-O","none,has_journal,extent,64bit,metadata_csum,dir_index,filetype,flex_bg,sparse_super,large_file,huge_file,extra_isize","-E","lazy_itable_init=0,lazy_journal_init=0"]).arg(&path),"mkfs")?;
        let payload=directory.join("ext4-input.bin");
        let content: Vec<u8>=(0..17).flat_map(|block|std::iter::repeat_n(if block%2==0 {65+block} else {0},4096)).collect();
        fs::write(&payload,content).map_err(|e|e.to_string())?;
        run(Command::new("debugfs").args(["-w","-R"]).arg(format!("write {} /extent-probe",payload.display())).arg(&path),"populate")?;
        run(Command::new("debugfs").arg("-R").arg("stat /extent-probe").arg(&path),"stat")?;
        let stat=fs::read_to_string(directory.join("ext4-stat.stdout")).map_err(|e|e.to_string())?;
        if !stat.starts_with("Inode: 12 ") || !stat.contains("Size: 69632") || !stat.contains("(ETB0)") {return Err("unexpected ext4 fixture inode/size/extent depth".into());}
        run(Command::new("debugfs").args(["-w","-R"]).arg(format!("write {} /lost+found/nested",payload.display())).arg(&path),"populate-nested")?;
        let empty=directory.join("ext4-empty.bin");fs::write(&empty,[]).map_err(|e|e.to_string())?;
        for name in ["orphan-a","orphan-b"] {run(Command::new("debugfs").args(["-w","-R"]).arg(format!("write {} /{name}",empty.display())).arg(&path),name)?;}
        run(Command::new("e2fsck").arg("-fn").arg(&path),"before-fsck")?;
        file.sync_all().map_err(|e|e.to_string())?;
        let mut initial=Vec::new();file.read_to_end(&mut initial).map_err(|e|e.to_string())?;
        let m=file.metadata().map_err(|e|e.to_string())?;
        Ok(Self{path,file,initial,readonly:true,namespace:false,program:false,git_program:false,git_step:None,sqlite_step:None,profile_step:None,browser_bundle:None,browser_step:None,replay:None,finalization:None,finish:false,overwrite:Vec::new(),device:m.dev(),inode:m.ino(),bytes:m.len()})
    }

    pub fn create_browser(directory:&Path,bundle:&Path,digest:&str)->Result<Self,String>{
        let directory=fs::canonicalize(directory).map_err(|e|e.to_string())?;
        let bundle=fs::canonicalize(bundle).map_err(|e|e.to_string())?;
        let path=directory.join("block-test.raw");
        let script=Path::new(env!("CARGO_MANIFEST_DIR")).join("../toolchains/ext4/browser_volume.py");
        let output=Command::new("python3").arg(script).arg(&bundle).arg(digest).arg(&path).output().map_err(|e|e.to_string())?;
        fs::write(directory.join("browser-root-prepare.log"),[output.stdout,output.stderr].concat()).map_err(|e|e.to_string())?;
        if !output.status.success(){return Err("browser root preparation failed".into())}
        let file=OpenOptions::new().read(true).write(true).open(&path).map_err(|e|e.to_string())?;
        let m=file.metadata().map_err(|e|e.to_string())?;
        Ok(Self{path,file,initial:Vec::new(),readonly:false,namespace:false,program:false,git_program:false,git_step:None,sqlite_step:None,profile_step:None,browser_bundle:Some((bundle,digest.into())),browser_step:None,replay:None,finalization:None,finish:false,overwrite:Vec::new(),device:m.dev(),inode:m.ino(),bytes:m.len()})
    }

    pub fn browser_phase(&self)->Option<&'static str>{self.browser_step.map(|n|if n==0{"write"}else{"read"})}
    pub fn prepare_browser_step(&mut self,step:u8)->Result<(),String>{
        if self.browser_bundle.is_none()||step>1||self.browser_step.map_or(step!=0,|old|step!=old+1){return Err("invalid browser stage transition".into())}
        self.verify_identity()?;self.browser_step=Some(step);Ok(())
    }
    pub fn retain_browser_step(&self)->Result<(),String>{
        self.verify_identity()?;
        fs::copy(&self.path,self.path.with_file_name(format!("browser-{}.raw",self.browser_phase().ok_or("missing browser phase")?))).map_err(|e|e.to_string())?;Ok(())
    }

    pub fn create_ext4_program(directory:&Path)->Result<Self,String>{Self::create_ext4_program_kind(directory,false)}
    pub fn create_ext4_program_kind(directory:&Path,git:bool)->Result<Self,String>{
        // Exercise a different valid geometry in C than in the Git/recovery
        // profiles. No guest mount may infer capacity from a fixture constant.
        let mut disk=Self::create_ext4_sized(directory,if git{128*1024*1024}else{96*1024*1024})?;
        disk.readonly=false;disk.program=true;disk.git_program=git;
        let script=Path::new(env!("CARGO_MANIFEST_DIR")).join("../toolchains/ext4/program_oracle.py");
        let output=Command::new("python3").arg(script).arg("--prepare").arg(&disk.path).output().map_err(|e|e.to_string())?;
        fs::write(disk.path.with_file_name("program-prepare.log"),[output.stdout,output.stderr].concat()).map_err(|e|e.to_string())?;
        if !output.status.success(){return Err("C program image preparation failed".into())}
        disk.file.seek(SeekFrom::Start(0)).map_err(|e|e.to_string())?;disk.initial.clear();disk.file.read_to_end(&mut disk.initial).map_err(|e|e.to_string())?;
        fs::write(disk.path.with_file_name("program-before.raw"),&disk.initial).map_err(|e|e.to_string())?;Ok(disk)
    }
    pub fn profile_phase(&self)->Option<u8>{self.profile_step}
    pub fn prepare_profile_step(&mut self,step:u8)->Result<(),String>{
        if !self.program||self.git_program||self.sqlite_step.is_some()||step>1||self.profile_step.map_or(step!=0,|old|step!=old+1){return Err("invalid profile stage transition".into())}
        self.verify_identity()?;self.profile_step=Some(step);Ok(())
    }
    pub fn retain_profile_step(&self)->Result<(),String>{
        self.verify_identity()?;let step=self.profile_step.ok_or("missing profile step")?;
        fs::copy(&self.path,self.path.with_file_name(format!("profile-step-{step}.raw"))).map_err(|e|e.to_string())?;Ok(())
    }
    pub fn prepare_sqlite_step(&mut self,step:u8)->Result<(),String>{
        if !self.program || self.git_program || self.profile_step.is_some() || step>2 || self.sqlite_step.map_or(step!=0,|old|step!=old+1){return Err("invalid SQLite stage transition".into())}
        self.verify_identity()?;self.sqlite_step=Some(step);Ok(())
    }
    pub fn retain_sqlite_step(&self)->Result<(),String>{
        self.verify_identity()?;let step=self.sqlite_step.ok_or("missing SQLite step")?;
        fs::copy(&self.path,self.path.with_file_name(format!("sqlite-step-{step}.raw"))).map_err(|e|e.to_string())?;Ok(())
    }
    pub fn prepare_git_step(&mut self,step:u8)->Result<(),String>{
        if !self.git_program || step>6 || self.git_step.map_or(step!=0,|old|step!=old+1){return Err("invalid Git stage transition".into())}
        self.verify_identity()?;
        let script=Path::new(env!("CARGO_MANIFEST_DIR")).join("../toolchains/ext4/program_oracle.py");
        let output=Command::new("python3").arg(script).arg("--git-command").arg(&self.path).arg(step.to_string()).output().map_err(|e|e.to_string())?;
        fs::write(self.path.with_file_name(format!("git-step-{step}-prepare.log")),[output.stdout,output.stderr].concat()).map_err(|e|e.to_string())?;
        if !output.status.success(){return Err("Git command preparation failed".into())}
        self.file.sync_all().map_err(|e|e.to_string())?;self.git_step=Some(step);Ok(())
    }
    pub fn retain_git_step(&self)->Result<(),String>{
        self.verify_identity()?;
        let step=self.git_step.ok_or("missing Git step")?;
        fs::copy(&self.path,self.path.with_file_name(format!("git-step-{step}.raw"))).map_err(|e|e.to_string())?;
        Ok(())
    }
    pub fn create_ext4_namespace(directory:&Path)->Result<Self,String>{
        let mut disk=Self::create_ext4(directory)?;disk.readonly=false;disk.namespace=true;
        let script=Path::new(env!("CARGO_MANIFEST_DIR")).join("../toolchains/ext4/namespace_oracle.py");
        let output=Command::new("python3").arg(script).arg("--prepare").arg(&disk.path).output().map_err(|e|e.to_string())?;
        fs::write(disk.path.with_file_name("namespace-prepare.log"),[output.stdout,output.stderr].concat()).map_err(|e|e.to_string())?;
        if !output.status.success(){return Err("namespace journal format failed".into())}
        disk.file.seek(SeekFrom::Start(0)).map_err(|e|e.to_string())?;disk.initial.clear();disk.file.read_to_end(&mut disk.initial).map_err(|e|e.to_string())?;

        fs::write(disk.path.with_file_name("namespace-before.raw"),&disk.initial).map_err(|e|e.to_string())?;Ok(disk)
    }
    pub fn create_ext4_replay(directory: &Path) -> Result<Self, String> {Self::create_ext4_seed(directory,false)}
    fn create_ext4_seed(directory: &Path,primary:bool) -> Result<Self, String> {
        let mut disk=Self::create_ext4(directory)?;
        let script=Path::new(env!("CARGO_MANIFEST_DIR")).join("../toolchains/ext4/replay_fixture.py");
        let mut command=Command::new("python3");command.arg(script).arg(&disk.path);
        if primary {command.arg("--primary");}
        let output=command.output().map_err(|e|e.to_string())?;
        fs::write(directory.join("ext4-seed.stderr"),&output.stderr).map_err(|e|e.to_string())?;
        if !output.status.success(){return Err("ext4 replay seed failed".into());}
        let seed:serde_json::Value=serde_json::from_slice(&output.stdout).map_err(|e|e.to_string())?;
        let offset=seed["target"].as_u64().ok_or("ext4 seed target")? as usize;
        let journal=seed["journal"].as_u64().ok_or("ext4 seed journal")? as usize;
        let empty:Vec<u8>=serde_json::from_value(seed["empty"].clone()).map_err(|e|e.to_string())?;
        let clean:Vec<u8>=serde_json::from_value(seed["clean"].clone()).map_err(|e|e.to_string())?;
        if journal%4096!=0 || journal>disk.initial.len()-4096 || empty.len()!=4096 || clean.len()!=1024 {return Err("ext4 seed finalization".into());}
        disk.finalization=Some((journal,empty,clean));
        disk.overwrite=serde_json::from_value(seed["overwrite"].clone()).map_err(|e|e.to_string())?;
        for (offset,bytes) in &disk.overwrite {
            if offset%4096!=0||*offset>disk.initial.len()-4096||bytes.len()!=4096{return Err("ext4 overwrite oracle range".into());}
        }
        if offset%4096!=0 || offset<4096 || offset>disk.initial.len()-4096 {return Err("ext4 replay seed range".into());}
        disk.file.seek(SeekFrom::Start(0)).map_err(|e|e.to_string())?;
        disk.initial.clear();disk.file.read_to_end(&mut disk.initial).map_err(|e|e.to_string())?;
        disk.readonly=false;disk.replay=Some(offset);
        Ok(disk)
    }

    pub fn create_ext4_recovery(directory: &Path) -> Result<Self,String> {
        let mut disk=Self::create_ext4_seed(directory,true)?;disk.finish=true;Ok(disk)
    }

    pub fn create(directory: &Path, readonly: bool) -> std::io::Result<Self> {
        let directory = fs::canonicalize(directory)?;
        let path = directory.join("block-test.raw");
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        let initial = initial_bytes();
        file.write_all(&initial)?;
        file.sync_all()?;
        let m = file.metadata()?;
        Ok(Self {
            path,
            file,
            initial,
            readonly,
            namespace:false,program:false,git_program:false,git_step:None,sqlite_step:None,profile_step:None,browser_bundle:None,browser_step:None,
            replay: None,
            finalization:None,finish:false,overwrite:Vec::new(),
            device: m.dev(),
            inode: m.ino(),bytes:m.len(),
        })
    }
    /// Import only the verified root extent from a disposable GPT run. Keep
    /// this original oracle volume's owned inode and expected contents intact.
    pub fn import_root(&mut self,source:&Path)->Result<(),String>{
        self.verify_identity()?;
        let mut input=File::open(source).map_err(|e|e.to_string())?;
        if input.metadata().map_err(|e|e.to_string())?.len()!=self.bytes{return Err("root extent size changed".into())}
        self.file.seek(SeekFrom::Start(0)).map_err(|e|e.to_string())?;
        std::io::copy(&mut input,&mut self.file).map_err(|e|e.to_string())?;
        self.file.sync_all().map_err(|e|e.to_string())?;Ok(())
    }
    fn expected_contents(&self) -> Result<Vec<u8>, String> {
        let mut expected = self.initial.clone();
        if let Some(offset)=self.replay {expected[offset..offset+4096].fill(b'R');}
        else if !self.readonly {
            expected[17 * 512..18 * 512].copy_from_slice(&expected_written_sector());
        }
        if self.finish {
            let (offset,header,superblock)=self.finalization.as_ref().ok_or("ext4 finalization expectation")?;
            expected[*offset..*offset+4096].copy_from_slice(header);
            expected[1024..2048].copy_from_slice(superblock);
            for (offset,bytes) in &self.overwrite {expected[*offset..*offset+4096].copy_from_slice(bytes);}
        }
        Ok(expected)
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    fn verify_identity(&self)->Result<(),String> {
        let m = fs::symlink_metadata(&self.path).map_err(|e| e.to_string())?;
        if !m.is_file()
            || m.dev() != self.device
            || m.ino() != self.inode
            || m.len() != self.bytes
        {
            return Err("test disk identity/size changed".into());
        }
        Ok(())
    }
    pub fn verify_browser_profile(&self,nonce:&str)->Result<(),String>{
        self.verify_identity()?;
        let (bundle,digest)=self.browser_bundle.as_ref().ok_or("not a browser volume")?;
        let script=Path::new(env!("CARGO_MANIFEST_DIR")).join("../toolchains/ext4/browser_volume.py");
        let output=Command::new("python3").arg(script).args(["--verify","--profile","--nonce",nonce]).arg(bundle).arg(digest).arg(&self.path).output().map_err(|e|e.to_string())?;
        fs::write(self.path.with_file_name("browser-profile-oracle.log"),[output.stdout,output.stderr].concat()).map_err(|e|e.to_string())?;
        if !output.status.success(){return Err("browser profile oracle failed".into())}Ok(())
    }
    pub fn verify(&mut self) -> Result<String, String> {
        self.verify_identity()?;
        if let Some((bundle,digest))=&self.browser_bundle{
            let script=Path::new(env!("CARGO_MANIFEST_DIR")).join("../toolchains/ext4/browser_volume.py");
            let output=Command::new("python3").arg(script).arg("--verify").arg(bundle).arg(digest).arg(&self.path).output().map_err(|e|e.to_string())?;
            fs::write(self.path.with_file_name("browser-root-oracle.log"),[output.stdout,output.stderr].concat()).map_err(|e|e.to_string())?;
            if !output.status.success(){return Err("browser root oracle failed".into())}
            return Ok("browser resources and volume identities verified; e2fsck clean; profile contents require separate acceptance\n".into())
        }
        if self.program{
            let script=Path::new(env!("CARGO_MANIFEST_DIR")).join("../toolchains/ext4/program_oracle.py");
            let output=Command::new("python3").arg(script).arg(self.path.with_file_name("program-before.raw")).arg(&self.path).args(if self.git_program{vec!["--git".to_owned()]}else{vec![]}).args(self.git_step.map(|n|n.to_string())).args(self.sqlite_step.map(|n|vec!["--sqlite".to_owned(),n.to_string()]).unwrap_or_default()).args(self.profile_step.map(|n|vec!["--profile".to_owned(),n.to_string()]).unwrap_or_default()).output().map_err(|e|e.to_string())?;
            let oracle_name=self.profile_step.map(|n|format!("profile-step-{n}-oracle.log"));
            fs::write(self.path.with_file_name(oracle_name.unwrap_or_else(||self.git_step.map_or_else(||self.sqlite_step.map_or_else(||"program-oracle.log".to_owned(),|n|format!("sqlite-step-{n}-oracle.log")),|n|format!("git-step-{n}-oracle.log")))),[output.stdout,output.stderr].concat()).map_err(|e|e.to_string())?;
            if !output.status.success(){return Err("C program filesystem oracle failed".into())}
            return Ok(if self.git_program { "Git repository/namespace/unrelated content verified; e2fsck clean\n" } else if self.profile_step==Some(0) { "Upstream profile databases and isolation independently verified; e2fsck clean\n" } else if matches!(self.sqlite_step,Some(0|1)) { "SQLite committed rows and namespace independently verified (hot journal recovered on oracle copy when present); e2fsck clean\n" } else { "C program namespace/content/allocation counts verified; e2fsck clean\n" }.into())
        }
        if self.namespace{
            let script=Path::new(env!("CARGO_MANIFEST_DIR")).join("../toolchains/ext4/namespace_oracle.py");
            let output=Command::new("python3").arg(script).arg(self.path.with_file_name("namespace-before.raw")).arg(&self.path).output().map_err(|e|e.to_string())?;
            fs::write(self.path.with_file_name("namespace-oracle.log"),[output.stdout,output.stderr].concat()).map_err(|e|e.to_string())?;
            if !output.status.success(){return Err("ext4 namespace oracle failed".into())}return Ok("namespace=verified contents=verified e2fsck=clean; no whole-image byte equivalence claim\n".into())
        }
        let mut actual = Vec::new();
        self.file
            .seek(SeekFrom::Start(0))
            .map_err(|e| e.to_string())?;
        self.file
            .read_to_end(&mut actual)
            .map_err(|e| e.to_string())?;
        let expected = self.expected_contents()?;
        if actual != expected {
            fs::write(self.path.with_file_name("block-expected.raw"),&expected).map_err(|e|e.to_string())?;
            let differences:Vec<_>=actual.iter().zip(&expected).enumerate().filter_map(|(offset,(a,b))|(a!=b).then_some(offset)).take(8).collect();
            return Err(format!("whole test image differs at bytes {differences:?}; only the intended ranges may change"));
        }
        if self.initial.len()!=BYTES {
            verify_ext4_contents(&self.path, self.replay.is_some(), self.finish)?;
        }
        let bytes=self.initial.len();
        Ok(format!(
            "whole-image=verified bytes={bytes} changed-sectors={}\n",
            actual.chunks_exact(512).zip(self.initial.chunks_exact(512)).filter(|(a,b)|a!=b).count()
        ))
    }
}
fn verify_ext4_contents(path:&Path, replay:bool, finish:bool) -> Result<(),String>{
    let checked=if replay&&!finish {
        let clone=path.with_file_name("ext4-after-oracle.raw");
        // Never let the oracle repair the guest's evidence.
        let status=Command::new("cp").args(["--reflink=auto","--sparse=always"]).arg(path).arg(&clone).status().map_err(|e|e.to_string())?;
        if !status.success(){return Err("ext4 oracle clone failed".into());}
        let output=Command::new("e2fsck").args(["-fy","-E","journal_only"]).arg(&clone).output().map_err(|e|e.to_string())?;
        fs::write(path.with_file_name("ext4-after-recovery.log"),[output.stdout,output.stderr].concat()).map_err(|e|e.to_string())?;
        if !matches!(output.status.code(),Some(0|1)){return Err("ext4 oracle recovery failed".into());}
        clone
    } else {path.to_path_buf()};
    if replay {
        let output=Command::new("debugfs").args(["-R","cat /extent-probe"]).arg(&checked).output().map_err(|e|e.to_string())?;
        let mut content=fs::read(path.with_file_name("ext4-input.bin")).map_err(|e|e.to_string())?;
        content[..4096].fill(b'R');
        if finish {content[113..2824].fill(b'X');content.extend_from_slice(&[b'Z';4096]);}
        if !output.status.success() || output.stdout!=content {return Err("ext4 recovered whole-file mismatch".into());}
    }
    let output=Command::new("e2fsck").arg("-fn").arg(&checked).output().map_err(|e|e.to_string())?;
    fs::write(path.with_file_name("ext4-after-fsck.stdout"),&output.stdout).map_err(|e|e.to_string())?;
    fs::write(path.with_file_name("ext4-after-fsck.stderr"),&output.stderr).map_err(|e|e.to_string())?;
    if !output.status.success(){return Err("ext4 post-run e2fsck failed".into());}
    Ok(())
}
pub fn drive(path: &Path, readonly: bool) -> String {
    format!(
        "if=none,id=native_block,format=raw,cache=directsync,aio=threads,readonly={},file={}",
        if readonly { "on" } else { "off" },
        path.display()
    )
}
pub fn authenticate_sources(root: &Path) -> Result<(), String> {
    authenticate_sources_for_arch(root, crate::Arch::Aarch64)
}
pub fn authenticate_sources_for_arch(root: &Path, arch: crate::Arch) -> Result<(), String> {
    for (path, hash) in [
        (
            match arch {
                crate::Arch::Aarch64=>"toolchains/firmware/arm/evidence/source-excerpts/OvmfPkg/VirtioBlkDxe/VirtioBlk.c",
                crate::Arch::X86_64=>"toolchains/firmware/evidence/binding-source/OvmfPkg/VirtioBlkDxe/VirtioBlk.c",
            },
            "08502d1e84b1d786a9e38e231c3dfd1044e48eb6c548a63eff2d7ad4cc904b06",
        ),
        (
            "toolchains/firmware/arm/qemu-evidence/source/hw/block/virtio-blk.c",
            "9a772b903cca961b780ca1da49a990dc6b55651900606b5a7abf7fb6ba1ecc9a",
        ),
    ] {
        let path = root.join(path);
        if !fs::symlink_metadata(&path)
            .map_err(|e| e.to_string())?
            .is_file()
        {
            return Err("nonregular block handoff source".into());
        }
        let out = Command::new("sha256sum")
            .arg(path)
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success()
            || String::from_utf8_lossy(&out.stdout)
                .split_whitespace()
                .next()
                != Some(hash)
        {
            return Err("block firmware/QEMU source hash mismatch".into());
        }
    }
    Ok(())
}
pub fn classify(serial: &str, readonly: bool) -> Result<(), String> {
    classify_io(serial, readonly, true)
}
fn classify_io(serial: &str, readonly: bool, terminal: bool) -> Result<(), String> {
    let wanted = if readonly {
        "AluminOS: BLOCK readonly write=rejected before-submit"
    } else {
        "AluminOS: BLOCK write lba=17 submitted=512 busy=preserved completed=512"
    };
    let markers = vec![
        "AluminOS: BLOCK handoff initial-status=0 reset-readback=0 boot1001=unclaimed".to_owned(),
        format!("AluminOS: BLOCK geometry sectors=128 bytes=512 readonly={readonly}"),
        "AluminOS: BLOCK read lba=0 bytes=512 pattern=verified".into(),
        "AluminOS: BLOCK read lba=127 bytes=512 pattern=verified".into(),
        "AluminOS: BLOCK bounds end=rejected overflow=rejected".into(),
        wanted.into(),
    ];
    let mut next = 0;
    for marker in markers
        .iter()
        .map(String::as_str)
        .chain((!readonly).then_some("AluminOS: BLOCK reread lba=17 bytes=512 pattern=verified"))
        .chain(["AluminOS: BLOCK PASS"])
        .chain(terminal.then_some("AluminOS: TEST PASS"))
    {
        let matches: Vec<_> = serial
            .lines()
            .enumerate()
            .filter(|(_, line)| *line == marker)
            .collect();
        if matches.len() != 1 || matches[0].0 < next {
            return Err("missing/duplicate/out-of-order block evidence".into());
        }
        next = matches[0].0 + 1;
    }
    if serial.contains("BLOCK FAIL")
        || (!readonly && serial.contains("BLOCK readonly"))
        || (readonly && serial.contains("BLOCK write lba="))
    {
        return Err("conflicting block evidence".into());
    }
    Ok(())
}

/// Diagnostic-only rejection of observations made after real DMA reads. This
/// does not establish that QEMU itself produced corrupt metadata or timed out.
pub fn classify_fault(serial: &str, kind: &str) -> Result<(), String> {
    classify_fault_io(serial, kind, true)
}
fn classify_fault_io(serial: &str, kind: &str, terminal: bool) -> Result<(), String> {
    let (actual, observed, error) = match kind {
        "short-used" => (513, 512, "Device"),
        "bad-used-id" => (0, 1, "Device"),
        "timeout" => (1, 0, "Timeout"),
        _ => return Err("unknown block observation fault".into()),
    };
    let lines: Vec<_> = serial
        .lines()
        .filter(|line| line.starts_with("AluminOS: BLOCK ") || (terminal && line.starts_with("AluminOS: TEST ")))
        .collect();
    if lines.len() != 6 + usize::from(terminal) {
        return Err("missing/extra block fault evidence".into());
    }
    let max_count = if kind == "timeout" { 4_000_000 } else { 100_000 };
    let count = lines[2]
        .rsplit_once(" count=")
        .and_then(|(_, n)| n.parse::<u32>().ok())
        .filter(|n| (1..=max_count).contains(n))
        .ok_or("invalid observation count")?;
    let frames = lines[4]
        .strip_prefix("AluminOS: BLOCK quarantine frames-before=")
        .and_then(|s| s.split_once(' '))
        .and_then(|(n, _)| n.parse::<u64>().ok())
        .filter(|n| *n > 0)
        .ok_or("invalid retained frame count")?;
    let expected = [
        "AluminOS: BLOCK handoff initial-status=0 reset-readback=0 boot1001=unclaimed".to_owned(),
        "AluminOS: BLOCK geometry sectors=128 bytes=512 readonly=true".into(),
        format!(
            "AluminOS: BLOCK injected-observation kind={kind} actual={actual} observed={observed} count={count}"
        ),
        format!("AluminOS: BLOCK rejected error={error} sticky=true"),
        format!(
            "AluminOS: BLOCK quarantine frames-before={frames} frames-after={frames} retained=true"
        ),
        "AluminOS: BLOCK PASS".into(),
        "AluminOS: TEST PASS".into(),
    ];
    if lines
        .iter()
        .copied()
        .ne(expected[..lines.len()].iter().map(String::as_str))
    {
        return Err("wrong scalar/identity/order/retirement fault evidence".into());
    }
    Ok(())
}

pub fn classify_ext4(serial:&str) -> Result<(),String> { classify_ext4_records(serial,false,true) }
pub fn classify_ext4_replay(serial:&str) -> Result<(),String> { classify_ext4_records(serial,true,true) }
fn classify_ext4_records(serial:&str,replay:bool,terminal:bool)->Result<(),String>{
    let lines:Vec<_>=serial.lines().filter(|line|line.starts_with("AluminOS: EXT4 ") || line.starts_with("AluminOS: TEST ") || line.starts_with("AluminOS: BLOCK FAIL")).collect();
    let mut expected=if replay { vec![
        "AluminOS: EXT4 replay blocks=2 flush=completed dirty=preserved",
        "AluminOS: EXT4 recovery journal=empty super=clean flushes=3 file=verified positional=verified handles=2 mount=verified paths=verified",
        "AluminOS: EXT4 overwrite offset=113 bytes=2711 data=journaled inode=journaled checkpoint=verified",
        "AluminOS: EXT4 append bytes=4096 size=73728 allocation=journaled checkpoint=verified",
        "AluminOS: EXT4 writable handles=3 directories=1 aliases=coherent mutations=2 syncs=3 release=clean",
        "AluminOS: EXT4 orphans=2 close=non-lifo aliases=coherent release=clean",
        "AluminOS: EXT4 PASS"
    ] } else { vec![
        "AluminOS: EXT4 read path=/lost+found/nested bytes=69632 chunks=17 holes=8 content=verified",
        "AluminOS: EXT4 PASS"
    ] };
    if terminal { expected.push("AluminOS: TEST PASS"); }
    if lines != expected { return Err("missing/conflicting ext4 fixture evidence".into()); }
    Ok(())
}

pub fn classify_ext4_namespace(serial:&str)->Result<(),String>{
    classify_ext4_namespace_boot(serial,false)
}
pub fn classify_ext4_namespace_boot(serial:&str,persisted:bool)->Result<(),String>{
    classify_namespace_records(serial,persisted,true)
}
pub fn classify_namespace_records(serial:&str,persisted:bool,terminal:bool)->Result<(),String>{
    let serial = if terminal {serial} else {
        let start = "AluminOS: GPT root identity=verified copies=consistent scope=partition";
        let end = "AluminOS: EXT4 browser root=mounted";
        if serial.matches(start).count() != 1 || serial.matches(end).count() != 1 {
            return Err("missing or duplicate fixture/desktop root admission".into());
        }
        let (_, diagnostic) = serial.split_once(start).ok_or("missing namespace fixture start")?;
        diagnostic.split_once(end).ok_or("missing desktop after namespace fixture")?.0
    };
    let lines:Vec<_>=serial.lines().filter(|line|line.starts_with("AluminOS: EXT4 ")||line.starts_with("AluminOS: TEST ")||line.starts_with("AluminOS: BLOCK FAIL")).collect();
    let mut required=vec!["AluminOS: EXT4 SMP owner=0 clients=1,2 rounds=32 lock-conflict=verified lock-handoff=verified restored=true joined=2","AluminOS: EXT4 parallel reads=4 payloads=verified close-barrier=verified",if persisted {"AluminOS: EXT4 persistence reboot=verified contents=verified metadata=verified links=verified owner=verified reopen=verified"} else {"AluminOS: EXT4 namespace create=verified move=verified links=verified rmdir=verified cycles=rejected listing=verified stat=verified lstat=verified owner=barriers mailbox=verified task-wait=verified client-api=verified client-directory=verified client-relative=verified client-stat=verified native-stat=verified native-file=verified native-append=verified native-directory=verified nofollow=verified open-kind=verified native-namespace=verified libc-descriptors=verified deferred-close=verified reopen=verified"},"AluminOS: EXT4 PASS"];
    if terminal {required.push("AluminOS: TEST PASS");}
    if lines!=required {return Err("missing/conflicting ext4 namespace evidence".into())}
    if !terminal {return Ok(());}
    let mut expected:Vec<String>=(0..4).map(|cpu|format!("AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true")).collect();
    expected.push("AluminOS: SMP PASS cpus=4".into());
    let observed:Vec<_>=serial.lines().filter(|line|line.starts_with("AluminOS: SMP ")).collect();
    if observed!=expected{return Err("ext4 per-CPU SMP retirement missing or conflicting".into())}Ok(())
}

/// Only collect measurements after the native component and volume owner have
/// retired. Host disk/content verification remains a separate required gate.
pub fn program_metrics(serial:&str)->Result<serde_json::Value,String>{
    let prefix="AluminOS: EXT4 workload ";
    let lines:Vec<_>=serial.lines().filter_map(|line|line.strip_prefix(prefix)).collect();
    if lines.len()!=1 || serial.lines().filter(|line|*line=="AluminOS: EXT4 C program owner=stopped mount=clean").count()!=1{
        return Err("missing or duplicate ext4 workload/retirement evidence".into())
    }
    let fields=["component_ns","retirement_ns","device_reads","device_read_bytes","device_writes","device_write_bytes","read_hits","cache_hit_bytes","flushes","peak_clean_bytes","peak_dirty_bytes","peak_device_writes"];
    let mut values=std::collections::BTreeMap::new();
    for word in lines[0].split_whitespace(){
        let (key,value)=word.split_once('=').ok_or("malformed ext4 workload field")?;
        if !(fields.contains(&key)||["peak_device_reads","cache_shared_bytes","cache_assembly_bytes","cache_adopted_bytes"].contains(&key)) || values.insert(key,value.parse::<u64>().map_err(|_|"invalid ext4 workload number")?).is_some(){return Err("unknown or duplicate ext4 workload field".into())}
    }
    if !fields.iter().all(|field|values.contains_key(field)){return Err("incomplete ext4 workload measurements".into())}
    if values["component_ns"]==0 || values["retirement_ns"]==0 || values["flushes"]==0
        || values["peak_clean_bytes"]>65536 || values["peak_dirty_bytes"]>65536 || values["peak_device_writes"]>64{
        return Err("ext4 workload exceeded configured bounds or did not retire".into())
    }
    for (count,bytes) in [("device_reads","device_read_bytes"),("device_writes","device_write_bytes"),("read_hits","cache_hit_bytes")]{
        if values[bytes]%512!=0 || (values[count]==0)!=(values[bytes]==0) || values[count].checked_mul(512).is_none_or(|minimum|values[bytes]<minimum){return Err("inconsistent ext4 workload byte counts".into())}
    }
    Ok(serde_json::json!({"version":1,"measurements":values,
        "scope":"guest monotonic wall time for component setup, constructors, workload (including captured stdout and fixture cleanup) and finalizers; separate owner retirement; device submissions include mount and metadata; completed FLUSH count; not CPU time, Linux parity or an application throughput benchmark",
        "cache_payload_limit_bytes":131072,"cache_active_transfer_extra":true,"transport_dma_separately_bounded":true}))
}
