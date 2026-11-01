use xtask::{Arch,ImageCase,x86_wall_clock::*};
use std::time::Duration;
fn argv()->Vec<String>{
    let mut a=Vec::new();
    for(k,v)in[("-machine","pc-q35-8.2,acpi=on"),("-accel","kvm"),("-cpu",CPU),("-m","8192M"),("-smp","1"),("-display","none"),("-monitor","none"),("-nic","none"),("-serial","none"),("-vga","none"),("-netdev","user,id=net0"),("-chardev","stdio,id=uart"),("-name","AluminOS mind isolated UX"),("-L","/bundle/roms"),("-acpitable","file=/run/spcr.bin"),("-qmp","unix:/run/qmp,server=on,wait=off"),("-vnc","unix:/run/vnc")]{a.extend([k.into(),v.into()]);}
    a.extend(["-S".into(),"-no-reboot".into()]);
    for v in ["isa-debug-exit,iobase=0xf4,iosize=0x04","virtio-blk-pci,drive=esp","virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off,xres=1024,yres=768","virtio-keyboard-pci,disable-legacy=on,disable-modern=off","virtio-tablet-pci,disable-legacy=on,disable-modern=off","virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=","isa-serial,chardev=uart,iobase=0x3f8,irq=4"]{a.extend(["-device".into(),v.into()]);}
    for v in ["if=pflash,format=raw,readonly=on,file=/bundle/firmware/CODE.fd","if=pflash,format=raw,file=/run/VARS.fd","if=none,id=esp,format=raw,readonly=on,file=fat:ro:/run/fat"]{a.extend(["-drive".into(),v.into()]);}a
}
#[test]fn selection_is_exact_build_only_and_never_changes_legacy(){
 assert_eq!(select("build",Arch::X86_64,Some(ImageCase::BrowserGpu),Some(SELECTOR),true,true,false).unwrap(),Some(FEATURE));
 assert_eq!(select("run",Arch::Aarch64,None,None,false,false,true).unwrap(),None);
 for(action,arch,case,value,shell,input,local)in[("run",Arch::X86_64,ImageCase::BrowserGpu,SELECTOR,true,true,false),("build",Arch::Aarch64,ImageCase::BrowserGpu,SELECTOR,true,true,false),("build",Arch::X86_64,ImageCase::BrowserGpu,"1",true,true,false),("build",Arch::X86_64,ImageCase::BrowserGpu,SELECTOR,false,true,false),("build",Arch::X86_64,ImageCase::BrowserGpu,SELECTOR,true,false,false),("build",Arch::X86_64,ImageCase::BrowserGpu,SELECTOR,true,true,true),("build",Arch::X86_64,ImageCase::BrowserGpuSmp,SELECTOR,true,true,false)]{assert!(select(action,arch,Some(case),Some(value),shell,input,local).is_err());}
 assert_eq!(xtask::network::BROWSER_CLOCK_BUDGET_SECONDS,450);
 let dates=[[900,3000];2];assert!(xtask::network::validate_browser_clock_window(Duration::from_secs(1000),Duration::from_secs(1451),Duration::from_secs(451),&dates).is_err());
}
#[test]fn complete_topology_rejects_changed_or_extra_options(){
 let a=argv();validate_topology(&a,BUNDLE).unwrap();assert!(validate_topology(&a,"wrong").is_err());
 for(key,value)in[("-smp","2"),("-cpu","max"),("-accel","tcg"),("-m","16384M")]{let mut b=a.clone();let i=b.iter().position(|x|x==key).unwrap();b[i+1]=value.into();assert!(validate_topology(&b,BUNDLE).is_err());}
 for extra in [vec!["-S".into()],vec!["-device".into(),"virtio-rng-pci".into()],vec!["-rtc".into(),"base=localtime".into()]]{let mut b=a.clone();b.extend(extra);assert!(validate_topology(&b,BUNDLE).is_err());}
}
fn records()->Vec<Record>{vec![Record{unix_ns:1000_000_000_000,paired_ns:7_000_000_000,received_ns:7_000_000_002,origin_ns:7_000_000_000,reason:1},Record{unix_ns:1450_000_000_000,paired_ns:457_000_000_000,received_ns:457_000_000_001,origin_ns:7_000_000_000,reason:2}]}
fn observe(r:&[Record])->Vec<Observation>{r.iter().map(|sample|Observation{sample:*sample,before:Duration::from_nanos(sample.unix_ns),after:Duration::from_nanos(sample.unix_ns+1_000_000_000)}).collect()}
fn validate(r:&[Record])->Result<(),String>{validate_window(Duration::from_secs(1000),Duration::from_secs(1477),Duration::from_secs(477),&[[900,2000];2],&observe(r),&argv(),BUNDLE)}
#[test]fn actual_sample_records_required_instead_of_env_or_elapsed_waiver(){
 validate(&records()).unwrap();assert!(validate(&[]).is_err());assert!(validate(&records()[..1]).is_err());
 for change in 0..8{let mut r=records();match change{0=>r[1].reason=4,1=>r[1].reason=0,2=>r[1].unix_ns=r[0].unix_ns,3=>r[1].origin_ns=8,4=>r[1].received_ns=r[1].paired_ns-1,5=>r[1].paired_ns=r[0].paired_ns-1,6=>r[1].paired_ns-=1,7=>r[1].unix_ns=1478_000_000_000,_=>unreachable!()};assert!(validate(&r).is_err(),"mutation{change}");}
 assert!(validate_window(Duration::from_secs(1000),Duration::from_secs(1480),Duration::from_secs(477),&[[900,2000];2],&observe(&records()),&argv(),BUNDLE).is_err());
 assert!(validate_window(Duration::from_secs(1000),Duration::from_secs(1477),Duration::from_secs(477),&[[900,1477];2],&observe(&records()),&argv(),BUNDLE).is_err());
}
#[test]fn parser_rejects_unsuccessful_or_forged_shape(){
 let line="AluminOS-kvm-wall-clock source=kvm-clock-pairing status=0 unix-ns=1450000000000 paired-ns=457000000000 received-ns=457000000001 origin-ns=7000000000 reason=2";
 assert_eq!(parse_record(line).unwrap(),Some(records()[1]));assert!(parse_record("unrelated").unwrap().is_none());
 for bad in [line.replace("status=0","status=95"),line.replace("kvm-clock-pairing","stamp"),format!("{line} reason=2"),line.replace("origin-ns=7000000000 ","")]{assert!(parse_record(&bad).is_err());}
}

#[test]fn initial_and_later_wall_samples_have_separate_admission(){
 let mut r=records();r[0].unix_ns=1301_000_000_000;r[1].unix_ns=1751_000_000_000;
 assert!(validate_window(Duration::from_secs(1000),Duration::from_secs(2000),Duration::from_secs(1000),&[[900,3000];2],&observe(&r),&argv(),BUNDLE).is_err());
 r[0].unix_ns=1300_000_000_000;r[1].unix_ns=1750_000_000_000;
 validate_window(Duration::from_secs(1000),Duration::from_secs(2000),Duration::from_secs(1000),&[[900,3000];2],&observe(&r),&argv(),BUNDLE).unwrap();
 let mut a=argv();let i=a.iter().position(|v|v=="-vnc").unwrap();a[i+1]="unix:/run/vnc,share=force-shared".into();assert!(validate_topology(&a,BUNDLE).is_err());
}

#[test]fn per_record_host_brackets_reject_stale_utc_and_unowned_wide_windows(){
 let mut seen=observe(&records());seen[1].sample.unix_ns-=100_000_000_000;
 assert!(validate_window(Duration::from_secs(1000),Duration::from_secs(1477),Duration::from_secs(477),&[[900,2000];2],&seen,&argv(),BUNDLE).is_err());
 seen=observe(&records());seen[1].before=Duration::from_secs(1400);
 assert!(validate_window(Duration::from_secs(1000),Duration::from_secs(1477),Duration::from_secs(477),&[[900,2000];2],&seen,&argv(),BUNDLE).is_err());
}
