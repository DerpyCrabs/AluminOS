#[path = "../../kernel/src/input_device.rs"]
mod input_device;
use aluminos_virtio::{Error, Width};
use input_device::{queue_read, queue_write};

#[test]
fn ordered_halves_preserve_little_endian_u32() {
    let mut offsets = Vec::new();
    let value = queue_read(4, Width::U32, 8, |o| {
        offsets.push(o);
        Ok(if o == 4 { 0x5678 } else { 0x1234 })
    })
    .unwrap();
    assert_eq!(value, 0x12345678);
    assert_eq!(offsets, [4, 6]);
    let mut writes = Vec::new();
    queue_write(4, Width::U32, 8, value, |o, v| {
        writes.push((o, v));
        Ok(())
    })
    .unwrap();
    assert_eq!(writes, [(4, 0x5678), (6, 0x1234)]);
}
#[test]
fn invalid_access_never_touches_first_half() {
    for (offset, width, length, value) in [
        (0, Width::U8, 8, 1),
        (2, Width::U32, 8, 1),
        (4, Width::U32, 6, 1),
        (usize::MAX - 3, Width::U32, usize::MAX, 1),
        (0, Width::U16, 2, 65536),
        (0, Width::U32, 4, 1u64 << 32),
    ] {
        let mut touched = false;
        assert_eq!(
            queue_write(offset, width, length, value, |_, _| {
                touched = true;
                Ok(())
            }),
            Err(Error::Bounds)
        );
        assert!(!touched);
    }
    for (offset, width, length) in [(0, Width::U8, 8), (2, Width::U32, 8), (4, Width::U32, 6)] {
        assert_eq!(
            queue_read(offset, width, length, |_| panic!("invalid read")),
            Err(Error::Bounds)
        );
    }
}
#[test]
fn native_errors_stop_ordered_access() {
    let mut offsets = Vec::new();
    assert_eq!(
        queue_read(0, Width::U32, 4, |o| {
            offsets.push(o);
            Err(Error::Backend)
        }),
        Err(Error::Backend)
    );
    assert_eq!(offsets, [0]);
    let mut offsets = Vec::new();
    assert_eq!(
        queue_write(0, Width::U32, 4, 7, |o, _| {
            offsets.push(o);
            Err(Error::Backend)
        }),
        Err(Error::Backend)
    );
    assert_eq!(offsets, [0]);
}
#[test]
fn u16_does_not_access_neighbor() {
    assert_eq!(
        queue_read(2, Width::U16, 4, |o| {
            assert_eq!(o, 2);
            Ok(0xabcd)
        }),
        Ok(0xabcd)
    );
    let mut count = 0;
    queue_write(2, Width::U16, 4, 0xabcd, |o, v| {
        count += 1;
        assert_eq!((o, v), (2, 0xabcd));
        Ok(())
    })
    .unwrap();
    assert_eq!(count, 1);
}
#[test]
fn rejects_live_msi_msix_and_capability_cycles() {
    use input_device::interrupts_disabled;
    for (kind, control) in [(5, 1), (0x11, 0x8000)] {
        assert_eq!(
            interrupts_disabled(|o, _| Ok(match o {
                6 => 0x10,
                0x34 => 0x40,
                0x40 => kind,
                0x42 => control,
                _ => 0,
            })),
            Err(Error::Status)
        );
    }
    let mut reads = 0;
    assert_eq!(
        interrupts_disabled(|o, _| {
            reads += 1;
            Ok(match o {
                6 => 0x10,
                0x34 | 0x41 => 0x40,
                _ => 0,
            })
        }),
        Err(Error::Capability)
    );
    assert!(reads < 10);
    assert_eq!(
        interrupts_disabled(|o, _| Ok(if o == 6 {
            0x10
        } else if o == 0x34 {
            0xff
        } else {
            0
        })),
        Err(Error::Capability)
    );
    assert_eq!(
        interrupts_disabled(|_, _| Err(Error::Backend)),
        Err(Error::Backend)
    );
}
#[test]
fn permits_disabled_interrupt_capabilities() {
    assert_eq!(
        input_device::interrupts_disabled(|o, _| Ok(match o {
            6 => 0x10,
            0x34 => 0x40,
            0x40 => 5,
            0x41 => 0x50,
            0x50 => 0x11,
            _ => 0,
        })),
        Ok(())
    );
}
