//! Closed bootstrap launch contract. This is trusted harness provenance, not
//! hardware attestation and not a substitute for guest ACPI/domain validation.
use crate::{Arch, ImageCase};
use std::collections::BTreeMap;
/// ROM artifact identity has a stable schema independent of source snapshots.
pub const X86_ROM_SNAPSHOT: &str = include_str!("../../toolchains/qemu/slirp/rom-snapshot.py");
pub const X86_SMP_CPU: &str = "Nehalem-v1,tcg-tsc-deadline=on,tcg-tsc-deadline-smp=on,tsc-deadline=on,tsc-frequency=1000000000,enforce";
/// Focused cold-boot profile only. Actual count remains recorded in QEMU argv
/// and must match the independently validated per-CPU guest evidence.
pub fn audio_memory_value(value:&str)->Result<&'static str,&'static str>{
    match value {"2048"=>Ok("2048M"),"8192"=>Ok("8192M"),_=>Err("audio browser memory must be explicit2048 or8192MiB")}
}
pub fn audio_browser_memory()->Result<&'static str,&'static str>{
    audio_memory_value(&std::env::var("ALUMINOS_AUDIO_BROWSER_MEMORY").unwrap_or_else(|_|"2048".into()))
}
pub fn topology_cpus() -> Result<usize, &'static str> {
    let text=std::env::var("ALUMINOS_TOPOLOGY_CPUS").unwrap_or_else(|_|"2".into());
    let cpus=text.parse::<usize>().map_err(|_|"invalid topology CPU count")?;
    if !(2..=64).contains(&cpus) {return Err("topology CPU count exceeds supported ceiling");}
    Ok(cpus)
}
pub fn validate_base(arch:Arch,args:&[String])->Result<(), &'static str> {
    validate_base_memory(arch, args, "512M")
}
fn validate_base_memory(arch:Arch,args:&[String],memory:&str)->Result<(), &'static str> {
    validate_base_configuration(arch, args, memory, "4")
}
// Diagnostic pixel/input oracles are calibrated to this initial viewport.
// QEMU otherwise prefers1280x800, which the native driver now discovers.
pub const GPU_DEVICE: &str = "virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off,xres=1024,yres=768";
fn gpu_framebuffer_baseline(arch: Arch, args: &[String]) -> Result<Vec<String>, &'static str> {
        let mut baseline = args.to_vec();
        let gpu = baseline.iter().position(|arg| arg == GPU_DEVICE)
            .ok_or("missing GPU")?;
        if gpu == 0 || baseline[gpu - 1] != "-device" { return Err("invalid GPU option"); }
        if arch == Arch::Aarch64 { baseline[gpu] = "ramfb".into(); }
        else {
            baseline.drain(gpu - 1..=gpu);
            let vga = baseline.iter().position(|arg| arg == "-vga").ok_or("missing VGA exclusion")?;
            if baseline.get(vga + 1).map(String::as_str) != Some("none") { return Err("duplicate GPU"); }
            baseline[vga + 1] = "std".into();
        }
        Ok(baseline)
}
fn audio_baseline(args:&[String])->Result<Vec<String>, &'static str> {
    let mut baseline=args.to_vec();
    let index=baseline.iter().position(|v|v=="-audiodev").ok_or("missing WAV backend")?;
    let backend=baseline.get(index+1).ok_or("missing WAV value")?;
    if !backend.starts_with("wav,id=audio0,path=/") || !backend.ends_with("/audio.wav") || backend.matches(',').count()!=2 {return Err("changed WAV backend");}
    baseline.drain(index..index+2);
    let index=baseline.iter().position(|v|v=="virtio-sound-pci,streams=1,audiodev=audio0,disable-legacy=on,disable-modern=off").ok_or("missing sound device")?;
    if index==0 || baseline[index-1]!="-device" {return Err("invalid sound option");}
    baseline.drain(index-1..=index);
    Ok(baseline)
}
pub fn validate_base_for_case(arch: Arch, case: ImageCase, args: &[String]) -> Result<(), &'static str> {
    if case.is_block() {
        let mut base=Vec::new();let mut disk=0;let mut device=0;let mut i=0;
        while i<args.len(){
            if args[i]=="-no-reboot"{base.push(args[i].clone());i+=1;continue;}
            let value=args.get(i+1).ok_or("missing argument")?;
            if args[i]=="-device" && value==crate::block::DEVICE {device+=1;}
            else if args[i]=="-drive" && value.starts_with("if=none,id=native_block,") {
                let prefix=format!("if=none,id=native_block,format=raw,cache=directsync,aio=threads,readonly={},file=",if case.block_read_only(){"on"}else{"off"});
                let path=value.strip_prefix(&prefix).ok_or("changed test disk options")?;
                if !path.starts_with('/') || !path.ends_with("/block-test.raw") || path.contains([',','\n']) {return Err("invalid test disk path");}disk+=1;
            }else{base.extend_from_slice(&args[i..i+2]);}i+=2;
        }
        if disk!=1 || device!=1{return Err("exactly one modern test disk required");}
        if case==ImageCase::Ext4Namespace && arch==Arch::X86_64 {
            return validate_base_for_case(arch,ImageCase::SmpRuntime,&base);
        }
        return validate_base(arch,&base);
    }
    if case==ImageCase::Audio {
        let baseline=audio_baseline(args)?;
        return validate_base(arch,&baseline);
    }
    if case == ImageCase::Gpu {
        let baseline = gpu_framebuffer_baseline(arch, args)?;
        return validate_base(arch, &baseline);
    }
    if case.is_smp() {
        if arch == Arch::X86_64 {
            if !matches!(case,ImageCase::Smp|ImageCase::SmpMemory|ImageCase::SmpScheduler|ImageCase::SmpRuntime|ImageCase::BrowserDesktopMedia) { return Err("x86 SMP profile has no retained Host adapter"); }
            let mut base=args.to_vec();
            let accel=base.iter().position(|arg|arg=="-accel").ok_or("missing accelerator")?;
            if base.get(accel+1).map(String::as_str)!=Some("tcg,thread=single") {return Err("x86 SMP requires reviewed single-thread TCG");}
            base[accel+1]="tcg".into();
            let cpu=base.iter().position(|arg|arg=="-cpu").ok_or("missing CPU")?;
            if base.get(cpu+1).map(String::as_str)!=Some(X86_SMP_CPU) {return Err("changed SMP CPU");}
            base[cpu+1]="Nehalem-v1,tcg-tsc-deadline=on,tsc-deadline=on,tsc-frequency=1000000000,enforce".into();
            return validate_base_configuration(arch,&base,"512M","4");
        }
        let cpus=if matches!(case, ImageCase::SmpTopology | ImageCase::SmpRuntime | ImageCase::SmpDeadlines) {topology_cpus()?.to_string()} else {"4".into()};
        validate_base_configuration(arch, args, "512M", &cpus)
    } else { validate_base(arch, args) }
}
pub fn contract_for_case(arch: Arch, case: ImageCase) -> &'static [u8] {
    if case==ImageCase::Ext4Namespace && arch==Arch::X86_64 {
        return include_bytes!("../../board/qemu-q35/ext4-smp-launch-contract.txt");
    }
    if matches!(case,ImageCase::Nvidia|ImageCase::NvidiaRetained) {
        assert_eq!(arch, Arch::X86_64);
        return include_bytes!("../../board/qemu-q35/nvidia-launch-contract.txt");
    }
    if case==ImageCase::BlockShortUsed{return match arch {
        Arch::Aarch64=>include_bytes!("../../board/qemu-virt/block-short-used-launch-contract.txt"),
        Arch::X86_64=>include_bytes!("../../board/qemu-q35/block-short-used-launch-contract.txt"),
    };}
    if case==ImageCase::BlockBadId{return match arch {
        Arch::Aarch64=>include_bytes!("../../board/qemu-virt/block-bad-used-id-launch-contract.txt"),
        Arch::X86_64=>include_bytes!("../../board/qemu-q35/block-bad-used-id-launch-contract.txt"),
    };}
    if case==ImageCase::BlockTimeout{return match arch {
        Arch::Aarch64=>include_bytes!("../../board/qemu-virt/block-timeout-launch-contract.txt"),
        Arch::X86_64=>include_bytes!("../../board/qemu-q35/block-timeout-launch-contract.txt"),
    };}
    if case==ImageCase::Block{return match arch {
        Arch::Aarch64=>include_bytes!("../../board/qemu-virt/block-launch-contract.txt"),
        Arch::X86_64=>include_bytes!("../../board/qemu-q35/block-launch-contract.txt"),
    };}
    if case==ImageCase::Ext4Read{return match arch {
        Arch::Aarch64=>include_bytes!("../../board/qemu-virt/ext4-read-launch-contract.txt"),
        Arch::X86_64=>include_bytes!("../../board/qemu-q35/ext4-read-launch-contract.txt"),
    };}
    if matches!(case,ImageCase::Ext4Replay|ImageCase::Ext4Namespace){return match arch {
        Arch::Aarch64=>include_bytes!("../../board/qemu-virt/ext4-replay-launch-contract.txt"),
        Arch::X86_64=>include_bytes!("../../board/qemu-q35/ext4-replay-launch-contract.txt"),
    };}
    if case==ImageCase::BlockReadOnly{return match arch {
        Arch::Aarch64=>include_bytes!("../../board/qemu-virt/block-ro-launch-contract.txt"),
        Arch::X86_64=>include_bytes!("../../board/qemu-q35/block-ro-launch-contract.txt"),
    };}
    if case==ImageCase::Audio {return match arch {
        Arch::Aarch64=>include_bytes!("../../board/qemu-virt/audio-launch-contract.txt"),
        Arch::X86_64=>include_bytes!("../../board/qemu-q35/audio-launch-contract.txt"),
    };}
    if case == ImageCase::Gpu { return match arch {
        Arch::Aarch64 => include_bytes!("../../board/qemu-virt/gpu-launch-contract.txt"),
        Arch::X86_64 => include_bytes!("../../board/qemu-q35/gpu-launch-contract.txt"),
    }; }

    if matches!(case,ImageCase::Smp|ImageCase::SmpMemory|ImageCase::SmpScheduler|ImageCase::SmpRuntime|ImageCase::BrowserDesktopMedia) && arch == Arch::X86_64 { return include_bytes!("../../board/qemu-q35/smp-launch-contract.txt"); }
    if matches!(case, ImageCase::SmpTopology | ImageCase::SmpRuntime | ImageCase::SmpDeadlines) && arch==Arch::Aarch64 {
        include_bytes!("../../board/qemu-virt/smp-topology-launch-contract.txt")
    } else if case.is_smp() && arch == Arch::Aarch64 {
        include_bytes!("../../board/qemu-virt/smp-launch-contract.txt")
    } else { contract(arch) }
}
fn validate_base_configuration(arch:Arch,args:&[String],memory:&str,cpus:&str)->Result<(), &'static str> {
    let mut values=BTreeMap::<&str,Vec<&str>>::new();
    let mut i=0;
    while i<args.len() {
        let key=args[i].as_str();
        if key=="-no-reboot" { values.entry(key).or_default().push(""); i+=1; continue; }
        if !["-machine","-accel","-cpu","-device","-m","-smp","-display","-serial","-monitor","-nic","-drive","-vga","-boot"].contains(&key) {return Err("unreviewed launch option");}
        let value=args.get(i+1).ok_or("missing option value")?;
        values.entry(key).or_default().push(value); i+=2;
    }
    let mut exact=|key:&str,expected:&str|->Result<(), &'static str> {
        if values.remove(key).as_deref()!=Some(&[expected]) {return Err("changed launch contract");} Ok(())
    };
    for (key,value) in [("-m",memory),("-smp",cpus),("-display","none"),("-serial","stdio"),("-monitor","none"),("-nic","none"),("-boot","menu=on,splash-time=0"),("-no-reboot","")] {exact(key,value)?;}
    match arch {
        Arch::Aarch64=> {exact("-machine","virt-8.2,gic-version=3,acpi=on,secure=off,virtualization=off")?;exact("-accel","kvm")?;exact("-cpu","host")?;},
        Arch::X86_64=> {exact("-machine","pc-q35-8.2,acpi=on")?;exact("-accel","tcg")?;exact("-cpu","Nehalem-v1,tcg-tsc-deadline=on,tsc-deadline=on,tsc-frequency=1000000000,enforce")?;},
    }
    let drives=values.remove("-drive").ok_or("missing boot drives")?;
    let prefix=["if=pflash,format=raw,readonly=on,file=","if=pflash,format=raw,file=",if arch==Arch::Aarch64 {"format=raw,readonly=on,file=fat:ro:"} else {"if=none,id=esp,format=raw,readonly=on,file=fat:ro:"}];
    if drives.len()!=3 {return Err("unexpected drive");}
    for (drive,prefix) in drives.iter().zip(prefix) {
        let path=drive.strip_prefix(prefix).ok_or("changed drive configuration")?;
        if !path.starts_with('/') || path.contains(',') || path.contains('\n') {return Err("unsupported boot path");}
    }
    let mut devices=values.remove("-device").unwrap_or_default(); devices.sort_unstable();
    let desktop=devices.iter().any(|d|d.starts_with("virtio-keyboard-pci"));
    let mut expected=Vec::new();
    if arch==Arch::X86_64 {expected.extend(["isa-debug-exit,iobase=0xf4,iosize=0x04","virtio-blk-pci,drive=esp"]);}
    if desktop {
        expected.extend(["virtio-keyboard-pci,disable-legacy=on,disable-modern=off","virtio-tablet-pci,disable-legacy=on,disable-modern=off"]);
        match arch {Arch::Aarch64=>expected.push("ramfb"),Arch::X86_64=>{
            if values.remove("-vga").as_deref()!=Some(&["std"]) {return Err("changed display");}
        }}
    }
    expected.sort_unstable();
    if devices!=expected || !values.is_empty() {return Err("unreviewed device configuration");}
    Ok(())
}
pub fn contract(arch:Arch)->&'static [u8] {
    match arch {
        Arch::Aarch64=>include_bytes!("../../board/qemu-virt/launch-contract.txt"),
        Arch::X86_64=>include_bytes!("../../board/qemu-q35/launch-contract.txt"),
    }
}

/// Validate the separate network launch. This checks arguments only; the
/// caller must independently authenticate artifacts, boot media and history.
/// In particular, success does not mint a guest network handoff proof.
pub fn validate_network(arch: Arch, args: &[String]) -> Result<(), &'static str> {
    validate_network_memory(arch, args, "512M", "4")
}
/// Validate an explicitly selected network image and its exact memory budget.
/// Public SMP desktop and large ARM browser profiles use separate 8GiB contracts.
pub fn validate_network_for_case(arch: Arch, case: ImageCase, args: &[String]) -> Result<(), &'static str> {
    if matches!(case,ImageCase::BrowserExt4|ImageCase::ProfileExt4|ImageCase::CxxExt4|ImageCase::GitExt4){
        if arch!=Arch::X86_64{return Err("ext4 C program requires x86")}
        let mut base=Vec::new();let mut disks=0;let mut devices=0;let mut i=0;
        while i<args.len(){
            if args[i]=="-no-reboot"{base.push(args[i].clone());i+=1;continue}
            let value=args.get(i+1).ok_or("missing argument")?;
            if args[i]=="-device"&&value==crate::block::DEVICE{devices+=1;}
            else if args[i]=="-drive"&&value.starts_with("if=none,id=native_block,"){
                let path=value.strip_prefix("if=none,id=native_block,format=raw,cache=directsync,aio=threads,readonly=off,file=").ok_or("invalid ext4 disk options")?;
                if !path.starts_with('/')||!path.ends_with("/block-test.raw")||path.contains([',','\n']){return Err("invalid ext4 disk path")}disks+=1;
            }else{base.extend_from_slice(&args[i..i+2]);}i+=2;
        }
        if disks!=1||devices!=1{return Err("exactly one owned ext4 disk required")}
        return validate_network_framebuffer(arch,if case==ImageCase::BrowserExt4{ImageCase::BrowserGoogle}else{ImageCase::Cxx},&base)
    }

    if case.uses_browser_audio() {
        let base=audio_baseline(args)?;let base=gpu_framebuffer_baseline(arch,&base)?;
        return validate_network_framebuffer(arch,case,&base);
    }
    if case.uses_gpu() {
        let baseline = gpu_framebuffer_baseline(arch, args)?;
        return validate_network_framebuffer(arch, case, &baseline);
    }
    validate_network_framebuffer(arch, case, args)
}
fn validate_network_framebuffer(arch: Arch, case: ImageCase, args: &[String]) -> Result<(), &'static str> {
    if !case.uses_network() { return Err("non-network image case"); }
    let memory = if arch == Arch::X86_64 && matches!(case,ImageCase::Cxx|ImageCase::ProfileExt4|ImageCase::CxxExt4|ImageCase::GitExt4) { "1024M" }
    else if case==ImageCase::BrowserAudio {audio_browser_memory()?} else if case.uses_large_browser_profile() {
        if arch != Arch::Aarch64 && !matches!(case,ImageCase::BrowserExt4|ImageCase::BrowserGoogle|ImageCase::BrowserGpu|ImageCase::BrowserAudio|ImageCase::BrowserVideo|ImageCase::BrowserDesktopMedia) { return Err("unsupported large browser profile on x86"); }
        "8192M"
    } else { "512M" };
    if arch==Arch::X86_64&&matches!(case,ImageCase::BrowserSmp|ImageCase::BrowserDesktopMedia) {
        let mut baseline=args.to_vec();
        let i=baseline.iter().position(|a|a=="-accel").ok_or("missing accelerator")?;
        if baseline.get(i+1).map(String::as_str)!=Some("tcg,thread=single"){return Err("SMP network requires reviewed single-thread TCG");}baseline[i+1]="tcg".into();
        let i=baseline.iter().position(|a|a=="-cpu").ok_or("missing CPU")?;
        if baseline.get(i+1).map(String::as_str)!=Some(crate::network::SMP_CPU){return Err("changed SMP network CPU");}baseline[i+1]=crate::network::CPU.into();
        return validate_network_memory(arch,&baseline,"8192M","4");
    }
    validate_network_memory(arch, args, memory, "4")
}
fn validate_network_memory(arch: Arch, args: &[String], memory: &str, cpus: &str) -> Result<(), &'static str> {
    const NIC: &str = "virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=";
    let mut base = Vec::with_capacity(args.len());
    let (mut nics, mut backends) = (0, 0);
    let mut i = 0;
    while i < args.len() {
        let key = args[i].as_str();
        if key == "-no-reboot" {
            base.push(args[i].clone());
            i += 1;
            continue;
        }
        let value = args.get(i + 1).ok_or("missing option value")?;
        if key == "-netdev" {
            if value != "user,id=net0" {
                return Err("changed network backend");
            }
            backends += 1;
        } else if key == "-device" && value == NIC {
            nics += 1;
        } else if key == "-cpu" && arch == Arch::X86_64 {
            if value != crate::network::CPU { return Err("changed network CPU"); }
            base.extend(["-cpu".into(), "Nehalem-v1,tcg-tsc-deadline=on,tsc-deadline=on,tsc-frequency=1000000000,enforce".into()]);
        } else {
            base.extend_from_slice(&args[i..i + 2]);
        }
        i += 2;
    }
    if nics != 1 || backends != 1 {
        return Err("expected exactly one network device and backend");
    }
    // Preserve the complete v2 policy, including -nic none (suppresses default
    // NICs), fixed input/display/boot devices and rejection of all extra options.
    // Exact NIC/backend strings above also reject duplicate QEMU properties.
    validate_base_configuration(arch, &base, memory, cpus)
}

/// Exact v3 bytes for the separately authenticated x86 network image.
/// Existing contract(arch) deliberately continues returning v2.
pub fn network_contract() -> &'static [u8] {
    include_bytes!("../../board/qemu-q35/network-launch-contract.txt")
}

pub fn network_contract_for(arch: Arch) -> &'static [u8] {
    match arch {
        Arch::X86_64 => network_contract(),
        Arch::Aarch64 => include_bytes!("../../board/qemu-virt/network-launch-contract.txt"),
    }
}

/// Contract selection must be paired with validate_network_for_case. The old
/// network_contract_for API deliberately retains its fixed 512MiB v3 bytes.
pub fn network_contract_for_case(arch: Arch, case: ImageCase) -> &'static [u8] {
    if case==ImageCase::BrowserExt4{assert_eq!(arch,Arch::X86_64);return include_bytes!("../../board/qemu-q35/browser-ext4-launch-contract.txt");}
    if arch == Arch::X86_64 && case == ImageCase::BrowserGoogle {
        return include_bytes!("../../board/qemu-q35/google-launch-contract.txt");
    }
    if matches!(case,ImageCase::ProfileExt4|ImageCase::CxxExt4|ImageCase::GitExt4){assert_eq!(arch,Arch::X86_64);return include_bytes!("../../board/qemu-q35/cxx-ext4-launch-contract.txt");}
    if arch == Arch::X86_64 && matches!(case,ImageCase::Cxx|ImageCase::ProfileExt4|ImageCase::CxxExt4|ImageCase::GitExt4) {
        return include_bytes!("../../board/qemu-q35/cxx-launch-contract.txt");
    }
    if matches!(case,ImageCase::BrowserNvidia|ImageCase::MesaNvidia) {assert_eq!(arch,Arch::X86_64);return include_bytes!("../../board/qemu-q35/browser-nvidia-launch-contract.txt");}
    if case==ImageCase::BrowserDesktopMedia {return match arch {
        Arch::Aarch64=>include_bytes!("../../board/qemu-virt/browser-desktop-media-launch-contract.txt"),
        Arch::X86_64=>include_bytes!("../../board/qemu-q35/browser-desktop-media-launch-contract.txt"),
    };}
    if case==ImageCase::BrowserVideo {return match arch {
        Arch::Aarch64=>include_bytes!("../../board/qemu-virt/browser-audio-large-launch-contract.txt"),
        Arch::X86_64=>include_bytes!("../../board/qemu-q35/browser-audio-large-launch-contract.txt"),
    };}
    if case==ImageCase::BrowserAudio && arch==Arch::X86_64 {return if audio_browser_memory().expect("audio memory")=="8192M" {
        include_bytes!("../../board/qemu-q35/browser-audio-large-launch-contract.txt")
    } else {include_bytes!("../../board/qemu-q35/browser-audio-launch-contract.txt")};}
    if case==ImageCase::BrowserAudio {return if audio_browser_memory().expect("audio memory")=="8192M" {
        include_bytes!("../../board/qemu-virt/browser-audio-large-launch-contract.txt")
    } else {include_bytes!("../../board/qemu-virt/browser-audio-launch-contract.txt")};}
    if arch==Arch::X86_64&&case==ImageCase::BrowserSmp {return include_bytes!("../../board/qemu-q35/smp-network-launch-contract.txt");}
    if case == ImageCase::BrowserGpuSmp && arch == Arch::Aarch64 {
        return include_bytes!("../../board/qemu-virt/browser-gpu-smp-launch-contract.txt");
    }
    if case == ImageCase::BrowserGpu { return match arch {
        Arch::Aarch64 => include_bytes!("../../board/qemu-virt/browser-gpu-launch-contract.txt"),
        Arch::X86_64 => include_bytes!("../../board/qemu-q35/browser-gpu-launch-contract.txt"),
    }; }

    if arch == Arch::Aarch64 && case.is_smp_browser() {
        include_bytes!("../../board/qemu-virt/smp-network-launch-contract.txt")
    } else if arch == Arch::Aarch64 && case.uses_large_browser_profile() {
        include_bytes!("../../board/qemu-virt/google-launch-contract.txt")
    } else {
        network_contract_for(arch)
    }
}
