use aluminos_pci::*;
use std::collections::BTreeMap;

#[derive(Default)]
struct Config {
    functions: BTreeMap<(u16, u8, u8, u8), [u8; 256]>,
    reads: Vec<(Address, usize, Width)>,
    fail: Option<(u8, usize)>,
}
impl Config {
    fn function(&mut self, bus: u8, dev: u8, fun: u8, header: u8) -> &mut [u8; 256] {
        let b = self.functions.entry((7, bus, dev, fun)).or_insert([0; 256]);
        b[0..4].copy_from_slice(&[0xf4, 0x1a, 0x41, 0x10]);
        b[0xe] = header;
        b
    }
    fn bridge(&mut self, bus: u8, dev: u8, secondary: u8, subordinate: u8) {
        let b = self.function(bus, dev, 0, 1);
        b[0xb] = 6;
        b[0xa] = 4;
        b[0x18] = bus;
        b[0x19] = secondary;
        b[0x1a] = subordinate;
    }
}
impl ConfigRead for Config {
    type Error = &'static str;
    fn read(&mut self, a: Address, o: usize, w: Width) -> Result<u32, Self::Error> {
        self.reads.push((a, o, w));
        if self.fail == Some((a.bus, o)) {
            return Err("read failed");
        }
        assert_eq!(o % w.bytes(), 0);
        assert!(o + w.bytes() <= 256);
        let Some(b) = self
            .functions
            .get(&(a.segment, a.bus, a.device(), a.function()))
        else {
            return Ok(u32::MAX);
        };
        Ok((0..w.bytes()).fold(0, |v, i| v | ((b[o + i] as u32) << (i * 8))))
    }
}
fn run(c: &mut Config) -> (Vec<Function>, Result<Summary, Failure<&'static str>>) {
    let windows = [BusWindow::new(16, 31).unwrap()];
    let roots = [Root::new(7, 16, &windows).unwrap()];
    let mut functions = Vec::new();
    let result = enumerate(c, &roots, Limits::default(), |f| functions.push(*f));
    (functions, result)
}
#[test]
fn typed_addresses_and_windows() {
    assert!(Address::new(0, 0, 32, 0).is_err());
    assert!(Address::new(0, 0, 0, 8).is_err());
    assert!(BusWindow::new(8, 7).is_err());
    assert!(Root::new(0, 0, &[BusWindow::new(1, 3).unwrap()]).is_err());
    assert!(
        Root::new(
            0,
            1,
            &[BusWindow::new(1, 3).unwrap(), BusWindow::new(3, 4).unwrap()]
        )
        .is_err()
    );
}
#[test]
fn follows_bridges_and_multifunction_only() {
    let mut c = Config::default();
    c.bridge(16, 0, 20, 25);
    c.bridge(20, 0, 21, 22);
    c.function(21, 2, 0, 0x80);
    c.function(21, 2, 3, 0);
    c.function(16, 4, 1, 0); // Absent function zero: never probe function one.
    let (f, r) = run(&mut c);
    assert_eq!(r.unwrap().functions, 4);
    assert_eq!(f.len(), 4);
    assert!(
        c.reads
            .iter()
            .all(|(a, _, _)| [16, 20, 21].contains(&a.bus))
    );
    assert!(
        !c.reads
            .iter()
            .any(|(a, _, _)| a.bus == 16 && a.device() == 4 && a.function() == 1)
    );
}
#[test]
fn capabilities_virtio_and_msix_are_descriptors() {
    let mut c = Config::default();
    let b = c.function(16, 0, 0, 0);
    b[4] = 7;
    b[6] = 0x10;
    b[0x34] = 0x40;
    b[0x40..0x48].copy_from_slice(&[9, 0x54, 20, 2, 0, 0, 0, 0]);
    b[0x48..0x4c].copy_from_slice(&0x100u32.to_le_bytes());
    b[0x4c..0x50].copy_from_slice(&0x40u32.to_le_bytes());
    b[0x50..0x54].copy_from_slice(&4u32.to_le_bytes());
    b[0x54..0x60].copy_from_slice(&[0x11, 0, 3, 0xc0, 0, 0x20, 0, 0, 0, 0x30, 0, 0]);
    let (f, r) = run(&mut c);
    r.unwrap();
    let f = &f[0];
    assert_eq!(f.command, 7);
    assert_eq!(f.modern_virtio_device_type(), Some(1));
    assert_eq!(f.capabilities().len(), 2);
    let CapabilityKind::Virtio(v) = f.capabilities()[0].kind else {
        panic!()
    };
    assert_eq!(
        (v.cfg_type, v.bar, v.offset, v.length, v.notify_multiplier),
        (2, 0, 0x100, 0x40, Some(4))
    );
    let CapabilityKind::Msix(m) = f.capabilities()[1].kind else {
        panic!()
    };
    assert_eq!(
        (
            m.table_size,
            m.table.bar,
            m.table.offset,
            m.enabled,
            m.function_mask
        ),
        (4, 0, 0x2000, true, true)
    );
    assert_eq!(f.bar_count, 6); // Values only, never size or ownership.
}
#[test]
fn capability_cycles_and_bad_pointers_fail_without_publishing_function() {
    for next in [0x40, 0x41, 0x3c, 0xff] {
        let mut c = Config::default();
        let b = c.function(16, 0, 0, 0);
        b[6] = 0x10;
        b[0x34] = 0x40;
        b[0x40] = 1;
        b[0x41] = next;
        let (f, r) = run(&mut c);
        assert!(r.is_err());
        assert!(f.is_empty());
        assert!(c.reads.len() < 100);
    }
}
#[test]
fn bridge_escape_loop_and_sibling_overlap_rejected() {
    for (secondary, subordinate) in [(16, 20), (32, 33), (22, 21)] {
        let mut c = Config::default();
        c.bridge(16, 0, secondary, subordinate);
        assert!(run(&mut c).1.is_err());
        assert!(c.reads.iter().all(|(a, _, _)| a.bus == 16));
    }
    let mut c = Config::default();
    c.bridge(16, 0, 20, 25);
    c.bridge(16, 1, 24, 27);
    assert!(run(&mut c).1.is_err());
    let mut c = Config::default();
    c.bridge(16, 0, 20, 25);
    c.bridge(20, 0, 21, 26);
    assert!(run(&mut c).1.is_err());
}
#[test]
fn read_failure_preserves_only_completed_prefix() {
    let mut c = Config::default();
    c.function(16, 0, 0, 0);
    c.bridge(16, 1, 20, 20);
    c.fail = Some((20, 0));
    let (f, r) = run(&mut c);
    let e = r.unwrap_err();
    assert_eq!(f.len(), 2);
    assert_eq!(e.completed.functions, 2);
    assert_eq!(e.address.unwrap().bus, 20);
    assert!(matches!(e.error, Error::Read("read failed")));
}
#[test]
fn budgets_and_root_overlap_fail_explicitly() {
    let mut c = Config::default();
    c.function(16, 0, 0, 0);
    c.function(16, 1, 0, 0);
    let w = [BusWindow::new(16, 31).unwrap()];
    let root = Root::new(7, 16, &w).unwrap();
    let mut n = 0;
    let e = enumerate(
        &mut c,
        &[root],
        Limits {
            functions: 1,
            ..Limits::default()
        },
        |_| n += 1,
    )
    .unwrap_err();
    assert_eq!(n, 1);
    assert!(matches!(e.error, Error::Limit));
    c.reads.clear();
    assert!(enumerate(&mut c, &[root, root], Limits::default(), |_| {}).is_err());
    assert!(c.reads.is_empty());
}
#[test]
fn truncated_vendor_and_msix_capabilities_are_errors() {
    for (id, offset, len) in [(9, 0xf0, 20), (0x11, 0xf8, 0), (9, 0x40, 15)] {
        let mut c = Config::default();
        let b = c.function(16, 0, 0, 0);
        b[6] = 0x10;
        b[0x34] = offset;
        b[offset as usize] = id;
        b[offset as usize + 2] = len;
        b[offset as usize + 3] = 1;
        assert!(run(&mut c).1.is_err());
    }
}
#[test]
fn capability_overlap_limit_and_reserved_virtio_fields() {
    let mut c = Config::default();
    let b = c.function(16, 0, 0, 0);
    b[6] = 0x10;
    b[0x34] = 0x40;
    b[0x40..0x44].copy_from_slice(&[9, 0x44, 16, 1]);
    assert!(matches!(
        run(&mut c).1.unwrap_err().error,
        Error::CapabilityOverlap(0x44)
    ));
    let b = c.functions.get_mut(&(7, 16, 0, 0)).unwrap();
    b[0x41] = 0;
    b[0x44] = 7;
    let (f, r) = run(&mut c);
    r.unwrap();
    assert_eq!(f[0].capabilities()[0].kind, CapabilityKind::Other);
    let b = c.functions.get_mut(&(7, 16, 0, 0)).unwrap();
    b[0x43] = 0xff;
    assert!(run(&mut c).1.is_ok());
    let w = [BusWindow::new(16, 31).unwrap()];
    let roots = [Root::new(7, 16, &w).unwrap()];
    assert!(matches!(
        enumerate(
            &mut c,
            &roots,
            Limits {
                capabilities: 0,
                ..Limits::default()
            },
            |_| {}
        )
        .unwrap_err()
        .error,
        Error::Limit
    ));
}
#[test]
fn full_conventional_list_terminates_and_nonvirtio_vendor_is_opaque() {
    let mut c = Config::default();
    let b = c.function(16, 0, 0, 0);
    b[6] = 0x10;
    b[0x34] = 0x40;
    for o in (0x40..=0xfc).step_by(4) {
        b[o] = 1;
        b[o + 1] = if o == 0xfc { 0 } else { (o + 4) as u8 };
    }
    let (f, r) = run(&mut c);
    r.unwrap();
    assert_eq!(f[0].capabilities().len(), 48);
    let b = c.functions.get_mut(&(7, 16, 0, 0)).unwrap();
    b[0] = 0x34;
    b[1] = 0x12;
    b[0x40..0x44].copy_from_slice(&[9, 0xb0, 4, 1]);
    b[0xb0..0xb4].copy_from_slice(&[9, 0, 0, 1]);
    let (f, r) = run(&mut c);
    r.unwrap();
    assert_eq!(f[0].capabilities()[1].kind, CapabilityKind::Other);
    assert_eq!(f[0].capabilities()[1].offset, 0xb0);
}
#[test]
fn window_gaps_unconfigured_bridge_and_read_budget() {
    let mut c = Config::default();
    c.bridge(16, 0, 20, 25);
    let w = [
        BusWindow::new(16, 20).unwrap(),
        BusWindow::new(22, 31).unwrap(),
    ];
    let roots = [Root::new(7, 16, &w).unwrap()];
    assert!(matches!(
        enumerate(&mut c, &roots, Limits::default(), |_| {})
            .unwrap_err()
            .error,
        Error::InvalidBridge
    ));
    c.bridge(16, 0, 0, 0);
    let (f, r) = run(&mut c);
    assert_eq!(r.unwrap().unconfigured_bridges, 1);
    assert_eq!(f.len(), 1);
    let e = enumerate(
        &mut c,
        &roots,
        Limits {
            reads: 2,
            ..Limits::default()
        },
        |_| {},
    )
    .unwrap_err();
    assert_eq!(e.completed.reads, 2);
    assert_eq!(e.completed.functions, 0);
}
#[test]
fn crs_and_cardbus_are_explicit_errors() {
    let mut c = Config::default();
    c.function(16, 0, 0, 2);
    assert!(matches!(
        run(&mut c).1.unwrap_err().error,
        Error::UnsupportedHeader(2)
    ));
    let b = c.functions.get_mut(&(7, 16, 0, 0)).unwrap();
    b[0] = 1;
    b[1] = 0;
    assert!(matches!(run(&mut c).1.unwrap_err().error, Error::NotReady));
}

#[test]
fn direct_bridge_attachment_checks_all_bus_numbers() {
    let bridge = Bridge { primary: 4, secondary: 7, subordinate: 12 };
    assert_eq!(bridge.bus_register(), 0x0c0704);
    assert!(bridge.directly_connects(4, 7));
    assert!(!bridge.directly_connects(4, 9));
    assert!(!bridge.directly_connects(0, 7));
    assert!(!Bridge { subordinate: 6, ..bridge }.directly_connects(4, 7));
}

#[test]
fn dense_bus_exceeds_128_functions_and_preserves_partial_failure_count() {
    let mut config = Config::default();
    for device in 0..32 {
        for function in 0..8 {
            config.function(16, device, function, if function == 0 { 0x80 } else { 0 });
        }
    }
    let (found, summary) = run(&mut config);
    assert_eq!(found.len(), 256);
    assert_eq!(summary.unwrap().functions, 256);

    let windows = [BusWindow::new(16, 16).unwrap()];
    let roots = [Root::new(7, 16, &windows).unwrap()];
    let failure = try_enumerate(&mut config, &roots, Limits::default(), |function| {
        if function.address.device() == 17 { Err(Error::VisitorCapacity) } else { Ok(()) }
    }).unwrap_err();
    assert_eq!(failure.error, Error::VisitorCapacity);
    assert_eq!(failure.completed.functions, 17 * 8);
}
