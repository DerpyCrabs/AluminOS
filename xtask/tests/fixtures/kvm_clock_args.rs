use xtask::x86_wall_clock::CPU;
pub fn argv()->Vec<String>{
    let mut a=Vec::new();
    for(k,v)in[("-machine","pc-q35-8.2,acpi=on"),("-accel","kvm"),("-cpu",CPU),("-m","8192M"),("-smp","1"),("-display","none"),("-monitor","none"),("-nic","none"),("-serial","none"),("-vga","none"),("-netdev","user,id=net0"),("-chardev","stdio,id=uart"),("-name","AluminOS mind isolated UX"),("-L","/bundle/roms"),("-acpitable","file=/run/spcr.bin"),("-qmp","unix:/run/qmp,server=on,wait=off"),("-vnc","unix:/run/vnc")]{a.extend([k.into(),v.into()]);}
    a.extend(["-S".into(),"-no-reboot".into()]);
    for v in ["isa-debug-exit,iobase=0xf4,iosize=0x04","virtio-blk-pci,drive=esp","virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off,xres=1024,yres=768","virtio-keyboard-pci,disable-legacy=on,disable-modern=off","virtio-tablet-pci,disable-legacy=on,disable-modern=off","virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=","isa-serial,chardev=uart,iobase=0x3f8,irq=4"]{a.extend(["-device".into(),v.into()]);}
    for v in ["if=pflash,format=raw,readonly=on,file=/bundle/firmware/CODE.fd","if=pflash,format=raw,file=/run/VARS.fd","if=none,id=esp,format=raw,readonly=on,file=fat:ro:/run/fat"]{a.extend(["-drive".into(),v.into()]);}a
}
