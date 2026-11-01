//! Explicit build selection and fresh-sample qualification, separate from450s legacy.
use crate::{Arch,ImageCase};
use std::{collections::BTreeMap,time::Duration};
pub const SELECTOR:&str="kvm-pairing-v1";
pub const FEATURE:&str="native-x86-kvm-wall-clock";
pub const CONTRACT:&[u8]=include_bytes!("../../board/qemu-q35/browser-kvm-clock-launch-contract.txt");
pub const BUNDLE:&str="2a5db285a31d70b6b43a8e9c47dce6c0eb4980d2a94c35379c355d64c53b4cdd";
pub const CPU:&str="host,migratable=off,invtsc=on,vmware-cpuid-freq=on,tsc-deadline=on,enforce";
pub const BOUNDARY_NS:u64=450_000_000_000;
/// Build-only until the separately reviewed mind harness consumes this validator.
/// An environment value can select code, never waive runtime evidence/admission.
pub fn select(action:&str,arch:Arch,case:Option<ImageCase>,value:Option<&str>,shell:bool,input:bool,local:bool)->Result<Option<&'static str>,String>{
    let Some(value)=value else{return Ok(None)};
    if value!=SELECTOR || action!="build" || arch!=Arch::X86_64 || case!=Some(ImageCase::BrowserGpu) || !shell || !input || local {return Err("fresh wall clock requires explicit build-only x86 single-CPU browser-gpu/shell-input policy".into());}
    Ok(Some(FEATURE))
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct Record{pub unix_ns:u64,pub paired_ns:u64,pub received_ns:u64,pub origin_ns:u64,pub reason:u64}
pub fn parse_record(line:&str)->Result<Option<Record>,String>{
    let Some(text)=line.strip_prefix("AluminOS-kvm-wall-clock ")else{return Ok(None)};
    let mut fields=BTreeMap::new();
    for word in text.split_whitespace(){let(k,v)=word.split_once('=').ok_or("malformed fresh clock record")?;if fields.insert(k,v).is_some(){return Err("duplicate clock field".into());}}
    if fields.len()!=7 || fields.get("source")!=Some(&"kvm-clock-pairing") || fields.get("status")!=Some(&"0"){return Err("actual successful KVM clock source required".into());}
    let number=|key|fields.get(key).ok_or("missing clock field")?.parse::<u64>().map_err(|_|"numeric clock field required");
    Ok(Some(Record{unix_ns:number("unix-ns")?,paired_ns:number("paired-ns")?,received_ns:number("received-ns")?,origin_ns:number("origin-ns")?,reason:number("reason")?}))
}
/// Complete fixed BrowserGpu argv grammar. Bundle bytes must first be verified
/// by the existing owned bundle verifier; the supplied digest binds that proof.
pub fn validate_topology(args:&[String],verified_bundle:&str)->Result<(),String>{
    if verified_bundle!=BUNDLE{return Err("authenticated mind bundle required".into());}
    let mut fields:BTreeMap<&str,Vec<&str>>=BTreeMap::new();let mut i=0;
    while i<args.len(){let key=args[i].as_str();let flag=matches!(key,"-S"|"-no-reboot");
        if !matches!(key,"-machine"|"-accel"|"-cpu"|"-m"|"-smp"|"-display"|"-monitor"|"-nic"|"-serial"|"-device"|"-drive"|"-netdev"|"-vga"|"-L"|"-qmp"|"-vnc"|"-chardev"|"-acpitable"|"-name"|"-S"|"-no-reboot"){return Err("unrecognized KVM clock launch option".into());}
        let value=if flag{""}else{args.get(i+1).ok_or("missing launch value")?.as_str()};fields.entry(key).or_default().push(value);i+=if flag{1}else{2};
    }
    for(key,value)in[("-machine","pc-q35-8.2,acpi=on"),("-accel","kvm"),("-cpu",CPU),("-m","8192M"),("-smp","1"),("-display","none"),("-monitor","none"),("-nic","none"),("-serial","none"),("-vga","none"),("-netdev","user,id=net0"),("-chardev","stdio,id=uart"),("-name","AluminOS mind isolated UX"),("-S",""),("-no-reboot","")]{if fields.remove(key)!=Some(vec![value]){return Err(format!("changed fresh clock topology {key}"));}}
    let expected=["isa-debug-exit,iobase=0xf4,iosize=0x04","virtio-blk-pci,drive=esp","virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off,xres=1024,yres=768","virtio-keyboard-pci,disable-legacy=on,disable-modern=off","virtio-tablet-pci,disable-legacy=on,disable-modern=off","virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=","isa-serial,chardev=uart,iobase=0x3f8,irq=4"];
    if fields.remove("-device").as_deref()!=Some(expected.as_slice()){return Err("changed fresh clock devices/order".into());}
    let paths=[("-L","","/roms"),("-acpitable","file=","/spcr.bin"),("-qmp","unix:",",server=on,wait=off"),("-vnc","unix:","")];
    for(key,prefix,suffix)in paths{let values=fields.remove(key).ok_or("missing owned runtime path")?;if values.len()!=1 || !values[0].starts_with(&format!("{prefix}/")) || !values[0].ends_with(suffix){return Err("changed runtime path".into());}
        let path=values[0].strip_prefix(prefix).and_then(|v|v.strip_suffix(suffix)).ok_or("runtime path shape")?;
        if path.contains([',','\n','\0']) || path.split('/').any(|p|p==".."||p==".") || (key=="-vnc" && !path.ends_with("/vnc") && !path.ends_with("/vnc.sock")) || (key=="-qmp" && !path.ends_with("/qmp") && !path.ends_with("/qmp.sock")){return Err("changed runtime endpoint path".into());}}
    let drives=fields.remove("-drive").ok_or("missing drives")?;
    for(index,(prefix,suffix))in[("if=pflash,format=raw,readonly=on,file=","/firmware/CODE.fd"),("if=pflash,format=raw,file=","/VARS.fd"),("if=none,id=esp,format=raw,readonly=on,file=fat:ro:","/fat")].iter().enumerate(){let value=drives.get(index).ok_or("missing owned drive")?;if !value.starts_with(&format!("{prefix}/")) || !value.ends_with(suffix)||value.strip_prefix(prefix).is_none_or(|p|p.contains([',','\n','\0'])||p.split('/').any(|p|p==".."||p==".")){return Err("changed owned drive".into());}}
    if drives.len()!=3 || !fields.is_empty(){return Err("extra runtime inputs".into());}Ok(())
}
#[derive(Clone,Copy,Debug)]
pub struct Observation {pub sample:Record,pub before:Duration,pub after:Duration}
/// Paired host bracket; actual samples and topology are mandatory even for a
/// long runtime. Legacy network::ClockWindow is unchanged and still expires.
pub fn validate_window(start:Duration,finish:Duration,elapsed:Duration,dates:&[[u64;2];2],records:&[Observation],args:&[String],bundle:&str)->Result<(),String>{
    validate_topology(args,bundle)?;
    let expected=start.checked_add(elapsed).ok_or("host clock overflow")?;
    if finish.abs_diff(expected)>Duration::from_secs(2) || finish<start{return Err("host clock divergence".into());}
    let upper=finish.as_secs().checked_add(1).ok_or("clock window overflow")?;
    if dates.iter().any(|[a,b]|*a>start.as_secs()||*b<upper){return Err("leaf/CA does not cover actual fresh window".into());}
    let first=&records.first().ok_or("fresh clock evidence required")?.sample;
    if first.reason&1==0{return Err("initial actual sample required".into());}
    let start_ns=u64::try_from(start.as_nanos()).map_err(|_|"UTC overflow")?;let finish_ns=u64::try_from(finish.as_nanos()).map_err(|_|"UTC overflow")?;
    if first.unix_ns.checked_sub(start_ns).ok_or("initial UTC before admission")?>300_000_000_000{return Err("initial fresh timestamp admission exceeded".into());}
    let mut previous=None;let mut boundary=false;
    for observed in records{
        let sample=&observed.sample;
        if observed.before>observed.after || observed.after-observed.before>Duration::from_secs(2) || observed.before<start || observed.after>finish{return Err("owned bounded host observation required".into());}
        let before=u64::try_from(observed.before.as_nanos()).map_err(|_|"host UTC overflow")?;
        let after=u64::try_from(observed.after.as_nanos()).map_err(|_|"host UTC overflow")?;
        if sample.unix_ns<before.saturating_sub(2_000_000_000) || sample.unix_ns>after.saturating_add(2_000_000_000){return Err("actual UTC outside host observation bracket".into());}
        if sample.reason==0 || sample.reason&!7!=0 || sample.origin_ns!=first.origin_ns || sample.paired_ns<sample.origin_ns || sample.received_ns<sample.paired_ns || sample.received_ns-sample.paired_ns>1_000_000_000 || sample.unix_ns<start_ns || sample.unix_ns>finish_ns{return Err("invalid actual fresh sample".into());}
        if let Some(last)=previous{if sample.paired_ns<last{return Err("counter regression".into());}}previous=Some(sample.paired_ns);
        let elapsed=sample.paired_ns.checked_sub(first.paired_ns).ok_or("counter regression")?;
        let predicted=first.unix_ns.checked_add(elapsed).ok_or("clock prediction overflow")?;
        if sample.unix_ns.abs_diff(predicted)>300_000_000_000{return Err("fresh sample drift".into());}
        if sample.reason&2!=0 {if sample.paired_ns-sample.origin_ns<BOUNDARY_NS{return Err("premature boundary record".into());}boundary=true;}
    }
    if !boundary{return Err("actual first-after450s sample required".into());}Ok(())
}
