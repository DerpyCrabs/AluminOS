//! Production BAR transaction with fault-injected configuration, never hardware.
use crate::pci_device as device;
use aluminos_acpi::{
    host::{HostError, Result},
    pci::{ResourceKind, Window},
};
use device::*;
struct MsixConfig { bytes: [u8; 256], writes: Vec<(usize, u32)>, ignore_write: bool }
impl MsixConfig {
    fn new() -> Self {
        let mut c = Self { bytes: [0; 256], writes: vec![], ignore_write: false };
        c.put(4, 0x406); c.put(6, 0x10); c.bytes[0x34] = 0x40;
        c.bytes[0x40] = 0x11; c.put(0x42, 2);
        c.put(0x44, 0x100); c.put(0x48, 0x200);
        c
    }
    fn put(&mut self, offset: usize, value: u32) { self.bytes[offset..offset+4].copy_from_slice(&value.to_le_bytes()); }
}
impl Configuration for MsixConfig {
    fn read8(&mut self, offset: usize) -> Result<u8> { self.bytes.get(offset).copied().ok_or(HostError::Invalid) }
    fn read(&mut self, offset: usize, short: bool) -> Result<u32> {
        let mut value = [0; 4]; let n = if short { 2 } else { 4 };
        value[..n].copy_from_slice(self.bytes.get(offset..offset+n).ok_or(HostError::Invalid)?);
        Ok(u32::from_le_bytes(value))
    }
    fn write(&mut self, offset: usize, short: bool, value: u32) -> Result<()> {
        self.writes.push((offset, value));
        let n=if short {2}else{4};
        if !self.ignore_write { self.bytes[offset..offset+n].copy_from_slice(&value.to_le_bytes()[..n]); }
        Ok(())
    }
}
#[test]
fn polling_bus_master_requires_quiet_msix_and_command_readback() {
    let mut config = MsixConfig::new();
    config.put(4, 2);
    config.put(6, 0x10);
    config.put(0x42, 0x8002);
    assert_eq!(admit_bus_master(&mut config), Err(HostError::Denied));
    assert!(config.writes.is_empty());
    config.put(0x42, 2);
    config.ignore_write = true;
    assert_eq!(admit_bus_master(&mut config), Err(HostError::Mapping));
    config.ignore_write = false;
    assert_eq!(admit_bus_master(&mut config), Ok(()));
    assert_eq!(config.read(4, true), Ok(0x406));
}
#[test]
fn msi_preparation_accepts_unmasked_intx_only_without_an_interrupt_pin() {
    let mut c = MsixConfig::new();
    c.put(4, 6);
    c.put(6, 0x10);
    c.bytes[0x3d] = 1;
    assert!(prepare_msix(&mut c, [Some(0x1000), None, None, None, None, None]).is_err());
    c.bytes[0x3d] = 0;
    assert!(prepare_msix(&mut c, [Some(0x1000), None, None, None, None, None]).is_ok());
}
#[test]
fn msix_prepare_masks_before_table_and_activation_checks_state() {
    let mut c = MsixConfig::new();
    let layout = prepare_msix(&mut c, [Some(0x1000), None, None, None, None, None]).unwrap();
    assert_eq!((layout.table_bar, layout.table_offset, layout.entries), (0, 0x100, 3));
    assert_eq!(c.writes, [(0x42, 0xc002)]);
    activate_msix(&mut c, &layout).unwrap();
    assert_eq!(c.writes, [(0x42, 0xc002), (0x42, 0x8002)]);
    assert!(activate_msix(&mut c, &layout).is_err());
    assert_eq!(c.writes.len(), 2);
}
#[test]
fn msix_rejects_bad_extents_aliases_and_capabilities_before_mutation() {
    for case in 0..10 {
        let mut c = MsixConfig::new();
        match case {
            0 => c.put(0x44, 0xff0), // table overrun
            1 => c.put(0x48, 0x1000), // PBA overrun
            2 => c.put(0x48, 0x108), // PBA/table overlap
            3 => c.put(0x44, 0x107), // invalid BAR
            4 => c.put(0x42, 0x8002), // already enabled
            5 => c.bytes[0x41] = 0x40, // cycle
            6 => { c.bytes[0x41] = 0x50; c.bytes[0x50] = 0x11; }
            7 => { c.bytes[0x41] = 0x50; c.bytes[0x50] = 5; c.bytes[0x52] = 1; }
            8 => {
                c.bytes[0x41] = 0x50; c.bytes[0x50] = 9; c.bytes[0x52] = 16; c.bytes[0x53] = 1;
                c.put(0x58, 0x110); c.put(0x5c, 16); // virtio common/table overlap
            }
            9 => c.bytes[4] = 2, // missing bus master and INTx disable
            _ => unreachable!(),
        }
        assert!(prepare_msix(&mut c, [Some(0x1000), None, None, None, None, None]).is_err(), "case {case}");
        assert!(c.writes.is_empty(), "case {case}");
    }
}
#[test]
fn msix_requires_configuration_write_readback_at_both_transitions() {
    let bars = [Some(0x1000), None, None, None, None, None];
    let mut c = MsixConfig::new(); c.ignore_write = true;
    assert!(prepare_msix(&mut c, bars).is_err());
    let mut c = MsixConfig::new(); let layout = prepare_msix(&mut c, bars).unwrap();
    c.ignore_write = true;
    assert!(activate_msix(&mut c, &layout).is_err());
}
struct Config {
    command: u16,
    bars: [u32; 6],
    masks: [u32; 6],
    writes: Vec<(usize, u32)>,
    fail: Option<usize>,
}
impl Config {
    fn new() -> Self {
        Self {
            command: 3,
            bars: [0x80000000, 0, 0, 0, 0, 0],
            masks: [0xfffff000, 0, 0, 0, 0, 0],
            writes: vec![],
            fail: None,
        }
    }
}
impl Configuration for Config {
    fn read(&mut self, offset: usize, short: bool) -> Result<u32> {
        if short {
            assert_eq!(offset, 4);
            return Ok(self.command as u32);
        }
        let n = (offset - 16) / 4;
        Ok(if self.bars[n] == u32::MAX {
            self.masks[n]
        } else {
            self.bars[n]
        })
    }
    fn write(&mut self, offset: usize, short: bool, value: u32) -> Result<()> {
        self.writes.push((offset, value));
        if self.fail == Some(self.writes.len()) {
            return Err(HostError::Mapping);
        }
        if short {
            self.command = value as u16;
        } else {
            assert_eq!(self.command & 7, 0);
            self.bars[(offset - 16) / 4] = value;
        }
        Ok(())
    }
}
#[test]
fn pci_device_sizes_and_restores() {
    let mut c = Config::new();
    let saved = c.bars;
    let bars = size_bars(&mut c).unwrap();
    assert_eq!(
        bars[0],
        Some(SizedBar {
            bus: 0x80000000,
            bytes: 4096
        })
    );
    assert!(bars[1..].iter().all(Option::is_none));
    assert_eq!(c.bars, saved);
    assert_eq!(c.command, 3);
}
#[test]
fn pci_device_pairs_and_unassigned() {
    let mut c = Config::new();
    c.bars[0] = 4;
    c.bars[1] = 2;
    c.masks[0] = 0xffffc004;
    c.masks[1] = u32::MAX;
    assert_eq!(
        size_bars(&mut c).unwrap()[0],
        Some(SizedBar {
            bus: 0x200000000,
            bytes: 16384
        })
    );
    assert_eq!(c.bars[0], 4);
    assert_eq!(c.bars[1], 2);
    let mut c = Config::new();
    c.bars[0] = 0;
    assert_eq!(size_bars(&mut c), Err(HostError::Denied));
    assert_eq!(c.command & 7, 0);
}
#[test]
fn pci_device_faults_never_reenable_decode() {
    for failure in 1..=27 {
        let mut c = Config::new();
        c.fail = Some(failure);
        let result = size_bars(&mut c);
        if result.is_err() {
            assert_eq!(c.command & 7, 0, "failure {failure}");
        }
    }
    let mut c = Config::new();
    c.command = 7;
    assert_eq!(size_bars(&mut c), Err(HostError::Denied));
    assert!(c.writes.is_empty());
}
#[test]
fn pci_device_rejects_malformed_masks_and_pair_tail() {
    let mut c = Config::new();
    c.masks[0] = 0xff00f000;
    assert_eq!(size_bars(&mut c), Err(HostError::Invalid));
    let mut c = Config::new();
    c.bars[5] = 4;
    assert_eq!(size_bars(&mut c), Err(HostError::Unsupported));
}
#[test]
fn pci_device_full_translation_and_bounds() {
    let w = Window {
        kind: ResourceKind::Memory,
        bus_start: 0x80000000,
        length: 0x2000,
        translation: 0x100000000,
    };
    let b = SizedBar {
        bus: 0x80001000,
        bytes: 4096,
    };
    assert_eq!(translate(b, [w].into_iter()), Ok(0x180001000));
    assert!(translate(SizedBar { bytes: 8192, ..b }, [w].into_iter()).is_err());
    assert!(translate(b, [w, w].into_iter()).is_err());
    assert!(bounds(16, 12, 4).is_ok());
    assert!(bounds(16, 13, 4).is_err());
    assert!(bounds(16, 16, 1).is_err());
    assert!(bounds(16, usize::MAX, 8).is_err());
}

use crate::acpi_host as host_policy;
#[test]
fn pci_device_claim_blocks_ecam_bar_and_unknown_extents_on_failure() {
    use host_policy::{DeviceBar, FunctionClaim, Span};
    let mut claim = FunctionClaim {
        parent: None,
        config: Span::new(0x100000, 4096).unwrap(),
        lease: core::num::NonZeroUsize::new(1).unwrap(),
        bars: [None; 6],
        quarantine_windows: [None; aluminos_acpi::pci::CRS_WINDOWS],
        healthy: true, runtime_transferred: false, memory_enabled: false,
        borrowed_bars: 0,
    };
    claim.bars[0] = Some(DeviceBar { prefetchable:false,
        physical: Span::new(0x80000000, 4096).unwrap(),
        lease: None,
    });
    claim.quarantine_windows[0] = Some(Span::new(0x80000000, 0x100000).unwrap());
    assert!(claim.conflicts(Span::new(0x100004, 2).unwrap()));
    assert!(claim.conflicts(Span::new(0x80000fff, 2).unwrap()));
    assert!(!claim.conflicts(Span::new(0x80001000, 4).unwrap()));
    assert_eq!(claim.borrow_bar(0), Ok(4096));
    assert_eq!(claim.borrow_bar(0), Err(HostError::Denied));
    assert_eq!(claim.borrow_bar(1), Err(HostError::Invalid));
    claim.release_bar(0);
    assert_eq!(claim.borrow_bar(0), Ok(4096));
    claim.healthy = false;
    claim.release_bar(0);
    assert_eq!(claim.borrow_bar(0), Err(HostError::Denied));
    assert!(claim.conflicts(Span::new(0x80001000, 4).unwrap()));
    assert!(!claim.conflicts(Span::new(0x90000000, 4).unwrap()));
}
#[test]
fn pci_device_partial_ambiguous_translation_is_denied() {
    let a = Window {
        kind: ResourceKind::Memory,
        bus_start: 0x80000000,
        length: 0x4000,
        translation: 0,
    };
    let b = Window {
        bus_start: 0x80001800,
        length: 0x4000,
        ..a
    };
    assert_eq!(
        translate(
            SizedBar {
                bus: 0x80001000,
                bytes: 0x1000
            },
            [a, b].into_iter()
        ),
        Err(HostError::Denied)
    );
    assert!(
        translate(
            SizedBar {
                bus: u64::MAX - 15,
                bytes: 32
            },
            [a].into_iter()
        )
        .is_err()
    );
}

#[test]
fn pci_device_read_and_applied_write_faults_restore_or_quarantine() {
    struct Fault {
        c: Config,
        reads: usize,
        fail_read: usize,
        fail_after_write: usize,
        ignore_write: usize,
    }
    impl Configuration for Fault {
        fn read(&mut self, o: usize, s: bool) -> Result<u32> {
            self.reads += 1;
            if self.reads == self.fail_read {
                return Err(HostError::Mapping);
            }
            self.c.read(o, s)
        }
        fn write(&mut self, o: usize, s: bool, v: u32) -> Result<()> {
            if self.c.writes.len() + 1 == self.ignore_write {
                self.c.writes.push((o, v));
                return Ok(());
            }
            self.c.write(o, s, v)?;
            if self.c.writes.len() == self.fail_after_write {
                return Err(HostError::Mapping);
            }
            Ok(())
        }
    }
    let make = || Fault {
        c: Config::new(),
        reads: 0,
        fail_read: 0,
        fail_after_write: 0,
        ignore_write: 0,
    };
    let mut success = make();
    size_bars(&mut success).unwrap();
    for fail in 1..=success.reads {
        let mut c = make();
        c.fail_read = fail;
        assert!(size_bars(&mut c).is_err());
        assert_eq!(c.c.bars, [0x80000000, 0, 0, 0, 0, 0]);
        if !c.c.writes.is_empty() {
            assert_eq!(c.c.command & 7, 0);
        }
    }
    for fail in 1..=success.c.writes.len() {
        let mut c = make();
        c.fail_after_write = fail;
        assert!(size_bars(&mut c).is_err());
        assert_eq!(c.c.command & 7, 0);
        assert_eq!(c.c.bars, [0x80000000, 0, 0, 0, 0, 0]);
    }
    // Silent failed disable, restore of the first BAR, and command restoration.
    for fail in [1, 3, success.c.writes.len()] {
        let mut c = make();
        c.ignore_write = fail;
        assert!(size_bars(&mut c).is_err());
        assert_eq!(c.c.command & 7, 0);
    }
}

#[test]
fn pci_device_live_a_revoked_when_b_decode_cleanup_is_unverified() {
    use host_policy::{DeviceBar, FunctionClaim, Span, require_healthy_host};
    struct Cleanup { command: u32, fault: u8 }
    impl Configuration for Cleanup {
        fn owner(&self) -> Option<u32> {
            static OWNER: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
            Some(*OWNER.get_or_init(|| crate::derpl_bridge::pci_bus::claim(0, 0x200000, &[]).owner))
        }
        fn read(&mut self, offset:usize, short:bool)->Result<u32> {
            assert_eq!((offset,short),(4,true));
            if self.fault==2 {Err(HostError::Mapping)} else {Ok(self.command)}
        }
        fn write(&mut self, offset:usize, short:bool, value:u32)->Result<()> {
            assert_eq!((offset,short),(4,true));
            match self.fault {
                1=>Err(HostError::Mapping),
                3=>Ok(()), // Silently ignored: decode remains enabled.
                _=>{self.command=value;Ok(())}
            }
        }
    }
    for fault in 0..=3 {
        let mut a=FunctionClaim {
        parent: None,
            config:Span::new(0x100000,4096).unwrap(),
            lease:core::num::NonZeroUsize::new(1).unwrap(),
            bars:[None;6], quarantine_windows:[None;aluminos_acpi::pci::CRS_WINDOWS],healthy:true,runtime_transferred:false, memory_enabled:false,borrowed_bars:0,
        };
        a.bars[0]=Some(DeviceBar{prefetchable:false,physical:Span::new(0x80000000,4096).unwrap(),lease:None});
        // A already holds its live BAR before B enters failed-claim cleanup.
        assert_eq!(a.borrow_bar(0),Ok(4096));
        let mut poisoned=false;
        require_healthy_host(poisoned);
        let mut b=Cleanup{command:3,fault};
        quarantine_decode(&mut b,3,&mut poisoned);
        let admission=std::panic::catch_unwind(||require_healthy_host(poisoned));
        assert_eq!(admission.is_err(),fault!=0,"cleanup fault {fault}");
        // Revocation is Host-wide, not deletion/recycling of A's owner/backing.
        assert!(a.healthy);
        assert_eq!(a.borrowed_bars,1);
        assert!(a.bars[0].is_some());
    }
    // Successful cleanup must not clear a prior mapping/publication poison.
    let mut poisoned=true;
    quarantine_decode(&mut Cleanup{command:3,fault:0},3,&mut poisoned);
    assert!(poisoned);
}

#[test]
fn pci_device_reset_followed_by_bme_clear_sizing_never_restores_firmware_bme() {
    let mut c = Config::new();
    c.command = 6;
    clear_bus_master(&mut c).unwrap();
    assert_eq!(c.writes, [(4, 2)]);
    size_bars(&mut c).unwrap();
    assert_eq!(c.command, 2);
    assert!(c.writes.iter().filter(|w| w.0 == 4).all(|w| w.1 & 4 == 0));
}
#[test]
fn pci_device_bme_clear_write_failure_stops_before_sizing() {
    let mut c = Config::new(); c.command = 6; c.fail = Some(1);
    assert_eq!(clear_bus_master(&mut c), Err(HostError::Mapping));
    assert_eq!(c.writes, [(4, 2)]);
}

#[test]
fn transferred_claim_keeps_bar_reservations_and_alias_exclusion() {
    use host_policy::{DeviceBar, FunctionClaim, Span};
    let extent = Span::new(0x80000000, 4096).unwrap();
    let mut claim = FunctionClaim {
        parent: None,
        config: Span::new(0x100000, 4096).unwrap(),
        lease: core::num::NonZeroUsize::new(1).unwrap(),
        bars: [Some(DeviceBar { prefetchable:false, physical: extent, lease: None }), None, None, None, None, None],
        quarantine_windows: [None; aluminos_acpi::pci::CRS_WINDOWS], healthy: true,
        runtime_transferred: false, memory_enabled: false, borrowed_bars: 0,
    };
    assert_eq!(claim.borrow_bar(0), Ok(4096));
    claim.runtime_transferred = true;
    claim.release_bar(0);
    assert_eq!(claim.borrowed_bars, 1);
    assert_eq!(claim.borrow_bar(0), Err(HostError::Denied));
    assert!(claim.conflicts(extent));
    assert!(claim.conflicts(claim.config));
}

#[test]
fn wc_bar_window_requires_prefetchable_aligned_owned_extent() {
    use host_policy::{DeviceBar,Span};
    let bar=DeviceBar {physical:Span::new(0x4810000000,256<<20).unwrap(),lease:None,prefetchable:true};
    let span=bar.wc_span(2<<20,32<<20).unwrap();
    assert_eq!(span,Span::new(0x4810200000,32<<20).unwrap());
    for (offset,bytes) in [(0,0),(1,4096),(0,4097),(256<<20,4096),(0,257<<20),(u64::MAX-4095,4096)] {
        assert!(bar.wc_span(offset,bytes).is_err());
    }
    assert!(DeviceBar {prefetchable:false,..bar}.wc_span(0,4096).is_err());
}

#[test]
fn bar_access_requires_verified_decode_and_live_exclusive_claim() {
    use host_policy::{DeviceBar, FunctionClaim, Span};
    let span = Span::new(0x10000, 4096).unwrap();
    let mut claim = FunctionClaim {
        parent: None,
        config: span, lease: core::num::NonZeroUsize::new(1).unwrap(),
        bars: [Some(DeviceBar { prefetchable:false, physical: span, lease: core::num::NonZeroUsize::new(2) }), None, None, None, None, None],
        quarantine_windows: [None; aluminos_acpi::pci::CRS_WINDOWS], healthy: true, runtime_transferred: false,
        memory_enabled: false, borrowed_bars: 1,
    };
    assert!(claim.accessible_bar(0).is_err());
    claim.memory_enabled = true;
    let retained=claim.accessible_bar(0).unwrap().lease.unwrap();
    assert_eq!(retained.get(),2);
    assert_ne!(retained,claim.lease);
    for index in [1, 5, 6, 255] { assert!(claim.accessible_bar(index).is_err()); }
    claim.borrowed_bars = 0;
    assert!(claim.accessible_bar(0).is_err());
    claim.borrowed_bars = 1;
    claim.runtime_transferred = true;
    assert!(claim.accessible_bar(0).is_err());
    claim.runtime_transferred = false;
    claim.healthy = false;
    assert!(claim.accessible_bar(0).is_err());
}

struct FlrConfig {
    inner: MsixConfig,
    clock: std::rc::Rc<std::cell::Cell<u64>>,
    reset_at: Option<u64>,
    stuck: bool,
}
impl FlrConfig {
    fn new() -> Self {
        let mut c=MsixConfig::new();
        c.put(0,0x253110de); c.put(4,7); c.put(6,0x10);
        c.put(0x40,0x00020010); c.put(0x44,1<<28); c.put(0x48,0);
        Self {inner:c,clock:Default::default(),reset_at:None,stuck:false}
    }
}
impl Configuration for FlrConfig {
    fn read8(&mut self,o:usize)->Result<u8>{self.inner.read8(o)}
    fn read(&mut self,o:usize,short:bool)->Result<u32>{
        if let Some(t)=self.reset_at { assert!(self.clock.get()-t>=100_000_000,"configuration read before FLR delay"); }
        self.inner.read(o,short)
    }
    fn write(&mut self,o:usize,short:bool,v:u32)->Result<()>{
        if o==0x48 && v&0x8000!=0 {
            assert_eq!(self.inner.read(4,true)?&7,0);
            self.reset_at=Some(self.clock.get());
            self.inner.write(o,short,if self.stuck {v} else {v & !0x8000})
        } else { self.inner.write(o,short,v) }
    }
}
#[test]
fn nvidia_flr_waits_without_configuration_access_and_contains_decode() {
    let mut c=FlrConfig::new(); let clock=c.clock.clone();
    function_reset(&mut c,|| { let t=clock.get()+10_000_000;clock.set(t);Ok(t) }).unwrap();
    assert_eq!(c.inner.writes,[(4,0),(0x48,0)]);
    assert!(c.reset_at.is_some());
}
#[test]
fn nvidia_flr_rejects_unsupported_pending_and_broken_completion() {
    for case in 0..7 {
        let mut c=FlrConfig::new();
        match case {
            0=>c.inner.put(0x44,0),
            1=>c.inner.bytes[0x41]=0x40,
            2=>c.inner.put(0x4a,0x20),
            3=>c.inner.ignore_write=true,
            4=>c.stuck=true,
            5=>c.inner.put(0x4a,0x20),
            6=>c.inner.put(0x40,0x00420010),
            _=>unreachable!(),
        }
        let clock=c.clock.clone();
        let result=function_reset(&mut c,||{let t=clock.get()+10_000_000;clock.set(t);Ok(if case==5 {100_000_000-t} else {t})});
        assert!(result.is_err(),"case {case}");
        if case!=4 {assert!(c.reset_at.is_none(),"case {case}");}
    }
}
#[test]
fn nvidia_memory_sizing_preserves_io_assignment_without_enabling_it() {
    let mut c=Config::new(); c.bars[5]=0x6001;
    assert!(size_bars(&mut c).is_err());
    let mut c=Config::new(); c.bars[5]=0x6001;
    let bars=size_memory_bars(&mut c).unwrap();
    assert!(bars[5].is_none()); assert_eq!(c.bars[5],0x6001);
    assert_eq!(c.command,2); assert!(c.writes.iter().all(|(o,_)|*o!=0x24));
    let mut c=Config::new();c.bars[5]=0x6001;c.fail=Some(3);
    assert!(size_memory_bars(&mut c).is_err());
    assert_eq!(c.command & 7,0);assert_eq!(c.bars[5],0x6001);
    assert!(c.writes.iter().all(|(o,_)|*o!=0x24));
}
#[test]
fn nvidia_bridge_windows_check_full_64bit_extent_and_decode() {
    let mut c=MsixConfig::new(); c.put(0x20,0x81f08100);
    bridge_covers(&mut c,SizedBar{bus:0x81000000,bytes:0x1000000},false).unwrap();
    assert!(bridge_covers(&mut c,SizedBar{bus:0x81000000,bytes:0x1000001},false).is_err());
    c.put(0x24,0x11f10001);c.put(0x28,0x380);c.put(0x2c,0x380);
    bridge_covers(&mut c,SizedBar{bus:0x38000000000,bytes:0x12000000},true).unwrap();
    assert!(bridge_covers(&mut c,SizedBar{bus:0x38000000000,bytes:0x12000001},true).is_err());
    c.put(4,0);assert!(bridge_covers(&mut c,SizedBar{bus:0x81000000,bytes:4096},false).is_err());
}

#[test]
fn nvidia_flr_accepts_legacy_endpoint() {
    let mut c=FlrConfig::new(); c.inner.put(0x40,0x00120010);let clock=c.clock.clone();
    function_reset(&mut c,||{let t=clock.get()+100_000_000;clock.set(t);Ok(t)}).unwrap();
}
#[test]
fn reset_bars_restore_only_changed_assignments_with_decode_off() {
    let mut c=MsixConfig::new();
    c.put(4,0);
    let bars=[0x1000000c,0x50,0xc,0x40,0,0];
    restore_reset_bars(&mut c,&bars).unwrap();
    let writes=c.writes.len();
    restore_reset_bars(&mut c,&bars).unwrap();
    assert_eq!(c.writes.len(),writes);
    c.put(4,2);
    assert!(restore_reset_bars(&mut c,&bars).is_err());
}

#[test]
fn flr_admits_integrated_intel_endpoint_but_no_bridge_or_event_collector() {
    for kind in 0..16 {
        let mut c=FlrConfig::new();c.inner.put(0,0x7d518086);
        c.inner.put(0x40,(kind<<20)|0x00020010);let clock=c.clock.clone();
        let result=function_reset(&mut c,||{let t=clock.get()+100_000_000;clock.set(t);Ok(t)});
        assert_eq!(result.is_ok(),matches!(kind,0|1|9),"PCIe type {kind}");
        if !matches!(kind,0|1|9) {assert!(c.inner.writes.is_empty());}
    }
}
struct ExtendedConfig([u32;1024]);
impl Configuration for ExtendedConfig {
    fn read(&mut self,o:usize,short:bool)->Result<u32>{
        assert!(!short); if o%4!=0{return Err(HostError::Invalid);}
        self.0.get(o/4).copied().ok_or(HostError::Invalid)
    }
    fn write(&mut self,_:usize,_:bool,_:u32)->Result<()> {panic!("read-only preflight")}
}
#[test]
fn nvidia_extended_list_accepts_backwards_links_rejects_cycles_and_translation() {
    let mut c=ExtendedConfig([0;1024]);
    c.0[0x100/4]=0x25800001;c.0[0x258/4]=0x1280001e;c.0[0x128/4]=0x00010004;
    translation_off(&mut c).unwrap();
    c.0[0x128/4]=0x10010004;assert!(translation_off(&mut c).is_err());
    for (id,enabled) in [(0xf,1<<31),(0x13,1),(0x1b,1<<16)] {
        c.0[0x128/4]=0x00010000|id;c.0[0x12c/4]=enabled;
        assert_eq!(active_translation(&mut c),Ok(Some(ActiveTranslation{offset:0x128,capability:id as u16,control:enabled})));
        assert_eq!(translation_off(&mut c),Err(HostError::Denied));
        c.0[0x12c/4]=0;translation_off(&mut c).unwrap();
    }
    for link in [0x80,0x102,0x100] {
        c.0[0x100/4]=(link<<20)|1;assert!(translation_off(&mut c).is_err());
    }
}

#[test]
fn translation_diagnostic_rejects_truncated_controls_without_out_of_bounds_read() {
    for id in [0xf,0x13,0x1b] {
        let mut c=ExtendedConfig([0;1024]);
        c.0[0x100/4]=(0xffc<<20)|1;c.0[0xffc/4]=0x10000|id;
        assert_eq!(active_translation(&mut c),Err(HostError::Invalid));
        c.0[0x100/4]=(0xff8<<20)|1;c.0[0xff8/4]=0x10000|id;
        c.0[0xffc/4]=0;
        assert_eq!(active_translation(&mut c),Ok(None));
    }
}

#[test]
fn msi_single_vector_programs_address_before_enable_and_disables() {
    for control in [0,0x80,0x100,0x180] {
        let mut c=MsixConfig::new();c.bytes[0x40]=5;c.put(0x42,control);
        let layout=prepare_msi(&mut c).unwrap();assert!(c.writes.is_empty());
        activate_msi(&mut c,&layout,0xfee01000,0xa0).unwrap();
        assert_eq!(c.writes[0],(0x44,0xfee01000));
        assert_eq!(c.writes.last(),Some(&(0x42,control|1)));
        assert!(activate_msi(&mut c,&layout,0xfee01000,0xa0).is_err());
        disable_msi(&mut c,&layout).unwrap();
        assert_eq!(c.read(0x42,true).unwrap(),control);
    }
}
#[test]
fn msi_rejects_malformed_or_active_capabilities_without_writes() {
    for case in 0..8 {
        let mut c=MsixConfig::new();c.bytes[0x40]=5;c.put(0x42,0x80);
        match case {
            0=>c.put(0x42,0x81),
            1=>c.put(0x42,0x90),
            2=>c.bytes[0x41]=0x40,
            3=>{c.bytes[0x41]=0x60;c.bytes[0x60]=5;},
            4=>{c.bytes[0x41]=0x60;c.bytes[0x60]=0x11;c.put(0x62,0x8000);},
            5=>{c.bytes[0x34]=0xf4;c.bytes[0xf4]=5;c.put(0xf6,0x80);},
            6=>{c.bytes[0x41]=0x48;c.bytes[0x48]=1;},
            7=>c.put(4,2),
            _=>unreachable!(),
        }
        assert!(prepare_msi(&mut c).is_err(),"case {case}");assert!(c.writes.is_empty());
    }
}
#[test]
fn msi_readback_failure_never_reaches_enable() {
    let mut c=MsixConfig::new();c.bytes[0x40]=5;c.put(0x42,0x80);
    let layout=prepare_msi(&mut c).unwrap();c.ignore_write=true;
    assert!(activate_msi(&mut c,&layout,0xfee00000,0xa0).is_err());
    assert_eq!(c.writes,[(0x44,0xfee00000)]);
}

#[test]
fn idle_endpoint_admission_rejects_active_dma_without_mutating_config() {
    for case in 0..7 {
        let mut c=MsixConfig::new();
        c.bytes[4]=2; c.put(0x40,0x10); // PCIe endpoint, no FLR capability.
        c.put(0x48,0);
        match case {
            0=>{},
            1=>c.bytes[4]=6,
            2=>c.bytes[0x4a]=0x20,
            3=>c.bytes[0x41]=0x40,
            4=>c.bytes[0x40]=5,
            5=>c.bytes[0x42]=0x40, // root port instead of endpoint
            6=>{c.bytes[0x41]=0x60;c.put(0x60,0x10);},
            _=>unreachable!(),
        }
        assert_eq!(idle_pcie_function(&mut c).is_ok(),case==0,"case {case}");
        assert!(c.writes.is_empty());
    }
}

#[test]
fn sibling_bridge_authority_requires_exact_healthy_function_and_retained_parent() {
    use host_policy::{FunctionClaim,Span};
    let config=Span::new(0x100000,4096).unwrap();
    let parent=core::num::NonZeroUsize::new(7).unwrap();
    let mut claim=FunctionClaim {parent:Some(parent),config,
        lease:core::num::NonZeroUsize::new(8).unwrap(),bars:[None;6],
        quarantine_windows:[None;aluminos_acpi::pci::CRS_WINDOWS],healthy:true,runtime_transferred:false,
        memory_enabled:false,borrowed_bars:0};
    assert_eq!(claim.retained_parent(config),Ok(parent));
    assert_eq!(claim.retained_parent(Span::new(0x101000,4096).unwrap()),Err(HostError::Denied));
    claim.healthy=false;
    assert_eq!(claim.retained_parent(config),Err(HostError::Denied));
    claim.healthy=true;claim.parent=None;
    assert_eq!(claim.retained_parent(config),Err(HostError::Denied));
}

#[test]
fn hda_global_reset_requires_readback_and_link_reset_interval() {
    struct Registers(MsixConfig);
    impl Configuration for Registers {
        fn read8(&mut self, offset: usize) -> Result<u8> {
            assert_eq!(offset, 3);
            self.0.read8(offset)
        }
        fn read(&mut self, offset: usize, short: bool) -> Result<u32> {
            assert_eq!((offset, short), (8, false));
            self.0.read(offset, short)
        }
        fn write(&mut self, offset: usize, short: bool, value: u32) -> Result<()> {
            assert_eq!((offset, short), (8, false));
            self.0.write(offset, short, value)
        }
    }
    for ignored in [false,true] {
        let mut mmio=MsixConfig::new();mmio.put(0,1<<24);mmio.put(8,0x101);
        mmio.ignore_write=ignored;
        let mut ns=0;
        let mut mmio=Registers(mmio);
        let result=reset_hda(&mut mmio,||{ns+=10_000;Ok(ns)});
        assert_eq!(result,if ignored{Err(HostError::Timeout)}else{Ok(())});
        assert_eq!(mmio.0.writes,[(8,0)]);assert!(ns>=100_000);
    }
    let mut mmio=MsixConfig::new();
    assert_eq!(reset_hda(&mut mmio,||Ok(0)),Err(HostError::Unsupported));
    assert!(mmio.writes.is_empty());
}

#[test]
fn xhci_handoff_must_halt_then_reset_before_resource_sizing() {
    struct Reset {cmd:u32,status:u32,ignore:bool,writes:Vec<(usize,u32)>}
    impl Configuration for Reset {
        fn read(&mut self,o:usize,_:bool)->Result<u32> {Ok(match o{0=>0x0100_0040,0x40=>self.cmd,0x44=>self.status,_=>0})}
        fn write(&mut self,o:usize,_:bool,v:u32)->Result<()> {
            self.writes.push((o,v));
            if !self.ignore {self.cmd=if v==2{0}else{v};self.status=1;}
            Ok(())
        }
    }
    for ignore in [false,true] {
        let mut r=Reset{cmd:1,status:0,ignore,writes:Vec::new()};let mut now=0;
        let result=reset_xhci(&mut r,0x8086,||{now+=100_000_000;Ok(now)});
        if ignore {assert_eq!(result,Err(HostError::Timeout));assert_eq!(r.writes,[(0x40,0)]);}
        else {assert_eq!(result,Ok(()));assert_eq!(r.writes,[(0x40,0),(0x40,2)]);}
    }
}

#[test]
fn intel_xhci_is_not_polled_during_its_reset_quiet_period() {
    use core::cell::Cell;
    struct Intel<'a> { clock: &'a Cell<u64>, reset: Option<u64> }
    impl Configuration for Intel<'_> {
        fn read(&mut self, offset:usize, _:bool)->Result<u32> {
            if let Some(at)=self.reset { assert!(self.clock.get()-at>=1_000_000); }
            Ok(match offset {0=>0x0100_0040,0x44=>1,0x40=>0,_=>unreachable!()})
        }
        fn write(&mut self, offset:usize, _:bool, value:u32)->Result<()> {
            assert_eq!(offset,0x40);
            if value==2 {self.reset=Some(self.clock.get());}
            Ok(())
        }
    }
    let clock=Cell::new(0);
    let mut controller=Intel{clock:&clock,reset:None};
    reset_xhci(&mut controller,0x8086,||{clock.set(clock.get()+10_000);Ok(clock.get())}).unwrap();
    assert!(controller.reset.is_some());
}

#[test]
fn xhci_waits_for_firmware_reset_before_writing_operational_registers() {
    struct Controller { busy_reads: usize, writes: Vec<u32> }
    impl Configuration for Controller {
        fn read(&mut self, offset: usize, _: bool) -> Result<u32> {
            Ok(match offset {
                0 => 0x0100_0040,
                0x44 if self.busy_reads > 0 => {
                    self.busy_reads -= 1;
                    1 << 11
                }
                0x44 => 1,
                0x40 => 0,
                _ => unreachable!(),
            })
        }
        fn write(&mut self, offset: usize, _: bool, value: u32) -> Result<()> {
            assert_eq!(offset, 0x40);
            assert_eq!(self.busy_reads, 0);
            self.writes.push(value);
            Ok(())
        }
    }
    for (busy_reads, expected) in [(3, Ok(())), (usize::MAX, Err(HostError::Timeout))] {
        let mut controller = Controller { busy_reads, writes: Vec::new() };
        let mut ns = 0;
        assert_eq!(reset_xhci(&mut controller,0x8086, || { ns += 100_000_000; Ok(ns) }), expected);
        assert_eq!(controller.writes.as_slice(), if expected.is_ok() { &[0, 2][..] } else { &[] });
    }
}

#[test]
fn nvme_handoff_requires_accepted_disable_and_drained_ready_before_sizing() {
    struct Reset {cc:u32,status:u32,ignore:bool,stuck:bool,reads:usize,writes:Vec<(usize,u32)>}
    impl Configuration for Reset {
        fn read(&mut self,o:usize,_:bool)->Result<u32> {
            Ok(match o {0=>0,4=>1<<5,0x14=>self.cc,0x1c=>{
                self.reads+=1;
                if !self.stuck && self.cc==0 && self.reads>=3 {self.status&=!1;}
                self.status
            },_=>0})
        }
        fn write(&mut self,o:usize,_:bool,v:u32)->Result<()> {
            self.writes.push((o,v));if o==0x14 && !self.ignore {self.cc=v;}Ok(())
        }
    }
    for (ignore,stuck,status) in [(false,false,1),(false,false,3),(true,false,0),(false,true,1)] {
        let mut r=Reset{cc:1,status,ignore,stuck,reads:0,writes:vec![]};let mut ns=0;
        let result=reset_nvme(&mut r,||{ns+=100_000_000;Ok(ns)});
        assert_eq!(result,if ignore {Err(HostError::Denied)}else if stuck{Err(HostError::Timeout)}else{Ok(())});
        assert_eq!(r.writes,[(0x0c,u32::MAX),(0x14,0)]);
        if !ignore && !stuck {assert!(r.reads>=3);assert_eq!(r.status&1,0);}
    }
    let mut r=Reset{cc:1,status:1,ignore:false,stuck:true,reads:0,writes:vec![]};
    let mut ns=100;
    assert_eq!(reset_nvme(&mut r,||{ns-=1;Ok(ns)}),Err(HostError::Internal));
    let mut absent=MsixConfig::new();
    assert_eq!(reset_nvme(&mut absent,||Ok(0)),Err(HostError::Unsupported));
    assert!(absent.writes.is_empty());
}

#[test]
fn reset_window_extension_preserves_va_and_rejects_aliases_or_other_allocations() {
    use host_policy::{Span,mapping_extension};
    let old=Span::new(0x10000,4096).unwrap();let new=Span::new(0x10000,0x4000).unwrap();
    let (physical,virtual_span)=mapping_extension(old,new,0x60000000,0x60001000).unwrap();
    assert_eq!(physical,Span::new(0x11000,0x3000).unwrap());
    assert_eq!(virtual_span,Span::new(0x60001000,0x3000).unwrap());
    for (new,next) in [(new,0x60002000),(old,0x60001000),(Span::new(0xf000,0x4000).unwrap(),0x60001000),(Span::new(0x10000,0x4001).unwrap(),0x60001000)] {
        assert_eq!(mapping_extension(old,new,0x60000000,next),Err(HostError::Denied));
    }
}

#[test]
fn flr_handoff_clears_only_inherited_interrupt_enables() {
    let mut c = MsixConfig::new();
    c.bytes[0x41] = 0xd0;
    c.put(0x42, 0xc01f);
    c.bytes[0xd0] = 5;
    c.put(0xd2, 0x81);
    assert!(clear_reset_interrupts(&mut c).is_err());
    assert!(c.writes.is_empty());
    c.bytes[4] &= !4;
    clear_reset_interrupts(&mut c).unwrap();
    assert_eq!(c.writes, [(0x42, 0x401f), (0xd2, 0x80)]);
    c.put(0x42, 0x801f);
    c.ignore_write = true;
    assert!(clear_reset_interrupts(&mut c).is_err());
}

#[test]
fn lpss_i2c_wake_d0_and_reset_quiesce_contract() {
    let mut cfg = MsixConfig::new();
    cfg.put(6, 0x10); // Capabilities List present
    cfg.bytes[0x34] = 0x80;
    cfg.put(0x80, 0x0001); // PCI PM cap ID = 0x01, next = 0
    cfg.put(0x84, 0x000b); // D3hot (bits 1:0 = 3) + NoSoftRst (bit 3)
    let mut ns = 0u64;
    wake_pm_d0(&mut cfg, || { ns += 1_000_000; Ok(ns) }).unwrap();
    assert_eq!(cfg.read(0x84, true).unwrap(), 0x0008); // D0, NoSoftRst preserved

    struct LpssMmio {
        resets: u32,
        comp_type: u32,
        writes: Vec<(usize, u32)>,
    }
    impl Configuration for LpssMmio {
        fn read8(&mut self, _: usize) -> Result<u8> { Ok(0) }
        fn read(&mut self, o: usize, _: bool) -> Result<u32> {
            Ok(match o { 0x204 => self.resets, 0xfc => self.comp_type, _ => 0 })
        }
        fn write(&mut self, o: usize, _: bool, v: u32) -> Result<()> {
            self.writes.push((o, v));
            if o == 0x204 { self.resets = v; }
            Ok(())
        }
    }
    let mut mmio = LpssMmio { resets: 0, comp_type: 0x4457_0140, writes: vec![] };
    let mut t = 0u64;
    reset_lpss_i2c(&mut mmio, || { t += 100_000; Ok(t) }).unwrap();
    assert_eq!(mmio.writes, [(0x204, 0), (0x204, 7), (0x6c, 0), (0x30, 0)]);

    let mut bad = LpssMmio { resets: 0, comp_type: 0xdead_beef, writes: vec![] };
    assert_eq!(reset_lpss_i2c(&mut bad, || { t += 100_000; Ok(t) }), Err(HostError::Unsupported));
}
