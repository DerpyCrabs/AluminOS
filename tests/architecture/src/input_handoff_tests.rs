#[path = "../../../kernel/src/input_handoff.rs"]
mod handoff;
use crate::pci_device::{Configuration, SizedBar};
use aluminos_acpi::host::{HostError, Result};
use aluminos_pci::{Address, ConfigRead, Width, Function};
struct Config {
    bytes: [u8; 256],
    status: u8,
    stuck: bool,
    ignore_window: bool,
    writes: Vec<(usize, usize, u32)>,
}
impl Config {
    fn new() -> Self {
        let mut s = Self { bytes: [0; 256], status: 0, stuck: false, ignore_window: false, writes: vec![] };
        s.put(0, 4, 0x1052_1af4); s.put(4, 2, 6); s.put(6, 2, 0x10); s.bytes[8] = 1;
        s.put(0x20, 4, 0x80000004); // BAR4 low; BAR5 high
        s.bytes[0x34] = 0x40;
        s.put(0x40, 4, 0x0110_5009); s.bytes[0x44] = 4; s.put(0x4c, 4, 56);
        s.put(0x50, 4, 0x0514_0009);
        s
    }
    fn put(&mut self, o: usize, n: usize, v: u32) { self.bytes[o..o+n].copy_from_slice(&v.to_le_bytes()[..n]); }
    fn get(&self, o: usize, n: usize) -> u32 {
        let mut v=[0;4]; v[..n].copy_from_slice(&self.bytes[o..o+n]); u32::from_le_bytes(v)
    }
    fn inventory(&mut self) -> Function {
        let windows=[aluminos_pci::BusWindow::new(0,0).unwrap()];
        let root=aluminos_pci::Root::new(0,0,&windows).unwrap();
        let mut f=None;
        aluminos_pci::enumerate(self,&[root],Default::default(),|v|f=Some(*v)).unwrap();
        f.unwrap()
    }
    fn write(&mut self, o: usize, n: usize, v: u32) -> Result<()> {
        self.writes.push((o,n,v));
        assert!(o>=0x54, "reset must not write PCI command/BAR/other registers");
        if o==0x60 {
            assert_eq!((n,v),(1,0));
            assert_eq!(self.bytes[0x54],4);
            assert_eq!(self.get(0x58,4),20);
            assert_eq!(self.get(0x5c,4),1);
            if self.stuck {self.status=1;} else {self.status=0;}
        } else if !self.ignore_window { self.put(o,n,v); }
        Ok(())
    }
}
impl ConfigRead for Config {
    type Error=();
    fn read(&mut self,a:Address,o:usize,w:Width)->core::result::Result<u32,()> {
        if a.device()!=0 || a.function()!=0 {return Ok(0xffff_ffff);}
        Ok(self.get(o,match w {Width::U8=>1,Width::U16=>2,Width::U32=>4}))
    }
}
impl Configuration for Config {
    fn read(&mut self,o:usize,short:bool)->Result<u32>{Ok(self.get(o,if short {2}else{4}))}
    fn read8(&mut self,o:usize)->Result<u8>{Ok(if o==0x60 {self.status}else{self.bytes[o]})}
    fn write(&mut self,o:usize,short:bool,v:u32)->Result<()>{self.write(o,if short {2}else{4},v)}
    fn write8(&mut self,o:usize,v:u8)->Result<()>{self.write(o,1,v as u32)}
}
#[test]
fn input_handoff_idle_bme_on_resets_without_command_or_bar_mutation() {
    let mut c=Config::new(); let f=c.inventory();
    handoff::reset(&mut c,&f).unwrap();
    assert_eq!(c.get(4,2),6);
    assert_eq!(c.writes,[(0x54,1,4),(0x58,4,20),(0x5c,4,1),(0x60,1,0)]);
}
#[test]
fn input_handoff_unconnected_zero_command_resets_via_pci_cfg() {
    use aluminos_virtio::pci::DeviceKind;
    let mut c=Config::new();
    c.put(0, 4, 0x1041_1af4);
    c.put(4, 2, 0);
    let f=c.inventory();
    handoff::reset_for(&mut c, &f, DeviceKind::Network).unwrap();
    assert_eq!(c.get(4,2), 0);
    assert_eq!(c.writes,[(0x54,1,4),(0x58,4,20),(0x5c,4,1),(0x60,1,0)]);
}
#[test]
fn input_handoff_nonzero_initial_status_is_not_reset() {
    let mut c=Config::new(); let f=c.inventory(); c.status=4;
    assert_eq!(handoff::reset(&mut c,&f),Err(HostError::Denied));
    assert!(!c.writes.iter().any(|w|w.0==0x60)); assert_eq!(c.get(4,2),6);
}
#[test]
fn input_handoff_reset_timeout_and_ignored_window_fail_closed() {
    for stuck in [false,true] {
        let mut c=Config::new(); let f=c.inventory(); c.stuck=stuck; c.ignore_window=!stuck;
        assert!(handoff::reset(&mut c,&f).is_err()); assert_eq!(c.get(4,2),6);
    }
}
#[test]
fn input_handoff_stale_live_capability_identity_and_bar_fail_before_writes() {
    for o in [0,4,0x20,0x34,0x40,0x44,0x48,0x4c,0x50,0x54,0x58,0x5c] {
        let mut c=Config::new(); let f=c.inventory(); c.bytes[o]^=4;
        assert!(handoff::reset(&mut c,&f).is_err(),"offset {o:x}"); assert!(c.writes.is_empty());
    }
}
#[test]
fn input_handoff_high_half_unassigned_short_and_missing_caps_denied() {
    for (o,n,v) in [(0x44,1,5),(0x20,4,0),(0x4c,4,20),(0x43,1,3),(0x53,1,3)] {
        let mut c=Config::new(); c.put(o,n,v); let f=c.inventory();
        assert!(handoff::reset(&mut c,&f).is_err()); assert!(c.writes.is_empty());
    }
}
#[test]
fn input_handoff_actual_sizing_must_contain_common_configuration() {
    let mut c=Config::new(); let f=c.inventory(); let mut bars=[None;6];
    bars[4]=Some(SizedBar{bus:0x80000000,bytes:32});
    assert!(handoff::validate_sized(&f,&bars).is_err());
    bars[4].as_mut().unwrap().bytes=4096;
    handoff::validate_sized(&f,&bars).unwrap();
}
#[test]
fn modern_block_handoff_requires_initial_reset_and_excludes_legacy_boot(){
    use aluminos_virtio::pci::DeviceKind;
    let mut c=Config::new();c.put(0,4,0x1042_1af4);let f=c.inventory();
    handoff::reset_for(&mut c,&f,DeviceKind::Block).unwrap();assert_eq!(c.status,0);
    let mut active=Config::new();active.put(0,4,0x1042_1af4);active.status=4;let f=active.inventory();assert!(handoff::reset_for(&mut active,&f,DeviceKind::Block).is_err());
    let mut boot=Config::new();boot.put(0,4,0x1001_1af4);let f=boot.inventory();assert!(handoff::reset_for(&mut boot,&f,DeviceKind::Block).is_err());assert!(boot.writes.is_empty());
}

#[test]
fn desktop_input_admission_combines_controller_capabilities() {
    use aluminos_input::Capabilities;
    let keyboard=Capabilities{keyboard:true,..Capabilities::default()};
    for pointer in [Capabilities{relative_pointer:true,..Capabilities::default()},Capabilities{absolute_pointer:true,..Capabilities::default()}] {
        assert!(!keyboard.desktop_ready());assert!(!pointer.desktop_ready());
        assert!(keyboard.union(pointer).desktop_ready());assert!(pointer.union(keyboard).desktop_ready());
        assert!(keyboard.union(pointer).union(Capabilities::default()).desktop_ready());
    }
    assert!(!Capabilities::default().desktop_ready());
    assert!(!keyboard.union(keyboard).desktop_ready());
}
