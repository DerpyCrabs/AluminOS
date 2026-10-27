//! Closed bootstrap launch contract. This is trusted harness provenance, not
//! hardware attestation and not a substitute for guest ACPI/domain validation.
use crate::Arch;
use std::collections::BTreeMap;
pub fn validate_base(arch:Arch,args:&[String])->Result<(), &'static str> {
    let mut values=BTreeMap::<&str,Vec<&str>>::new();
    let mut i=0;
    while i<args.len() {
        let key=args[i].as_str();
        if key=="-no-reboot" { values.entry(key).or_default().push(""); i+=1; continue; }
        if !["-machine","-accel","-cpu","-device","-m","-smp","-display","-serial","-monitor","-nic","-drive","-vga"].contains(&key) {return Err("unreviewed launch option");}
        let value=args.get(i+1).ok_or("missing option value")?;
        values.entry(key).or_default().push(value); i+=2;
    }
    let mut exact=|key:&str,expected:&str|->Result<(), &'static str> {
        if values.remove(key).as_deref()!=Some(&[expected]) {return Err("changed launch contract");} Ok(())
    };
    for (key,value) in [("-m","512M"),("-smp","1"),("-display","none"),("-serial","stdio"),("-monitor","none"),("-nic","none"),("-no-reboot","")] {exact(key,value)?;}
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

/// Validate the separate x86 network launch. This checks arguments only; the
/// caller must independently authenticate artifacts, boot media and history.
/// In particular, success does not mint a guest network handoff proof.
pub fn validate_network(arch: Arch, args: &[String]) -> Result<(), &'static str> {
    if arch != Arch::X86_64 {
        return Err("network launch requires x86_64");
    }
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
        } else if key == "-cpu" {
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
    validate_base(arch, &base)
}

/// Exact v3 bytes for the separately authenticated x86 network image.
/// Existing contract(arch) deliberately continues returning v2.
pub fn network_contract() -> &'static [u8] {
    include_bytes!("../../board/qemu-q35/network-launch-contract.txt")
}
