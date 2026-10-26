use aluminos_display::{Error, RawFramebuffer, ValidatedBootDisplay, present_words};
use aluminos_memory::{MemoryKind, Permissions, PhysAddr, PhysRange};
use aluminos_scene::{Color, Content, CpuRenderer, Frame, Node, Point, Renderer, Scene};

const HHDM: u64 = 0xffff_8000_0000_0000;
fn raw() -> RawFramebuffer {
    RawFramebuffer {
        base: HHDM + 0x2004,
        width: 2,
        height: 2,
        pitch: 12,
        bpp: 32,
        memory_model: 1,
        red_size: 8,
        red_shift: 16,
        green_size: 8,
        green_shift: 8,
        blue_size: 8,
        blue_shift: 0,
    }
}
fn region() -> PhysRange {
    PhysRange::new(PhysAddr::new(0x2000), 4096).unwrap()
}
fn validate(raw: RawFramebuffer) -> Result<ValidatedBootDisplay, Error> {
    ValidatedBootDisplay::new(raw, HHDM, region())
}

#[test]
fn exact_numeric_geometry_and_page_envelope() {
    let display = validate(raw()).unwrap();
    let copy = display;
    assert_eq!(copy.virtual_base(), HHDM + 0x2004);
    assert_eq!(copy.physical_base(), 0x2004);
    assert_eq!(copy.byte_len(), 24);
    assert_eq!(copy.info().width(), 2);
    assert_eq!(copy.info().height(), 2);
    assert_eq!(copy.info().pitch(), 12);
    assert_eq!(copy.info().shifts(), [16, 8, 0]);
    let mapping = copy.page_mapping();
    assert_eq!(mapping.physical_range(), region());
    assert_eq!(mapping.virtual_range().start().get(), HHDM + 0x2000);
    assert_eq!(mapping.virtual_range().page_count(), 1);
    assert_eq!(mapping.permissions(), Permissions::ReadWrite);
    assert!(!mapping.permissions().executable());
    assert_eq!(mapping.kind(), MemoryKind::BootFramebuffer);
}

#[test]
fn rejects_bad_geometry_and_format() {
    for change in [
        |r: &mut RawFramebuffer| r.width = 0,
        |r: &mut RawFramebuffer| r.height = 0,
        |r: &mut RawFramebuffer| r.pitch = 4,
        |r: &mut RawFramebuffer| r.pitch = 10,
        |r: &mut RawFramebuffer| r.base += 1,
    ] {
        let mut r = raw();
        change(&mut r);
        assert_eq!(validate(r).unwrap_err(), Error::InvalidGeometry);
    }
    for change in [
        |r: &mut RawFramebuffer| r.bpp = 24,
        |r: &mut RawFramebuffer| r.memory_model = 0,
        |r: &mut RawFramebuffer| r.red_size = 7,
        |r: &mut RawFramebuffer| r.green_size = 0,
        |r: &mut RawFramebuffer| r.blue_size = 9,
        |r: &mut RawFramebuffer| r.red_shift = 25,
        |r: &mut RawFramebuffer| r.green_shift = 16,
        |r: &mut RawFramebuffer| r.blue_shift = 7,
    ] {
        let mut r = raw();
        change(&mut r);
        assert_eq!(validate(r).unwrap_err(), Error::UnsupportedFormat);
    }
}

#[test]
fn rejects_arithmetic_and_address_overflows() {
    for change in [
        |r: &mut RawFramebuffer| r.width = u64::MAX,
        |r: &mut RawFramebuffer| r.height = u64::MAX,
        |r: &mut RawFramebuffer| r.pitch = u64::MAX - 3,
        |r: &mut RawFramebuffer| r.base = HHDM - 4,
        |r: &mut RawFramebuffer| r.base = u64::MAX - 3,
    ] {
        let mut r = raw();
        change(&mut r);
        assert_eq!(validate(r).unwrap_err(), Error::Overflow);
    }
    // The visible bytes fit; rounding the page envelope does not.
    let mut r = raw();
    r.base = u64::MAX - 4095;
    r.width = 1;
    r.height = 1;
    r.pitch = 4;
    assert_eq!(validate(r).unwrap_err(), Error::Overflow);
}

#[test]
fn requires_complete_containing_region_and_matching_page_offsets() {
    let mut r = raw();
    r.base = HHDM + 0x2ffc;
    assert_eq!(validate(r).unwrap_err(), Error::OutsideFramebuffer);
    r.base = HHDM + 0x1ffc;
    assert_eq!(validate(r).unwrap_err(), Error::OutsideFramebuffer);
    assert_eq!(
        ValidatedBootDisplay::new(raw(), HHDM + 4, region()).unwrap_err(),
        Error::InvalidGeometry
    );
    let mut r = raw();
    r.base = HHDM + 0x2fe8;
    assert!(validate(r).is_ok()); // Exactly ends at the page boundary.
    r.pitch = 16;
    assert_eq!(validate(r).unwrap_err(), Error::OutsideFramebuffer);
}

#[test]
fn channel_order_black_compositing_and_both_paddings() {
    let mut frame = Frame::new(2, 2, 16).unwrap();
    frame.bytes_mut().fill(0xee); // Source padding is never consumed.
    frame.bytes_mut()[0..8].copy_from_slice(&[128, 32, 7, 128, 0, 0, 0, 0]);
    frame.bytes_mut()[16..24].copy_from_slice(&[1, 2, 3, 255, 255, 254, 253, 255]);
    for (shifts, expected) in [
        ([16, 8, 0], [0x802007, 0, 0x010203, 0xfffefd]),
        ([0, 8, 16], [0x072080, 0, 0x030201, 0xfdfeff]),
        ([24, 12, 0], [0x80020007, 0, 0x01002003, 0xff0fe0fd]),
    ] {
        let mut r = raw();
        [r.red_shift, r.green_shift, r.blue_shift] = shifts;
        let mut output = [0xdeadbeef; 6];
        let mut offsets = Vec::new();
        present_words(validate(r).unwrap().info(), &frame, |offset, word| {
            assert_eq!(offset % 4, 0);
            offsets.push(offset);
            output[offset / 4] = word;
        })
        .unwrap();
        assert_eq!(offsets, [0, 4, 12, 16]);
        assert_eq!(
            output,
            [
                expected[0],
                expected[1],
                0xdeadbeef,
                expected[2],
                expected[3],
                0xdeadbeef
            ]
        );
    }
}

#[test]
fn invalid_frames_produce_no_partial_writes() {
    let info = validate(raw()).unwrap().info();
    for (width, height) in [(1, 2), (2, 1), (3, 2), (2, 3), (0, 0)] {
        let frame = Frame::new(width, height, width as usize * 4).unwrap();
        assert_eq!(
            present_words(info, &frame, |_, _| panic!("write")),
            Err(Error::InvalidFrame)
        );
    }
    let mut frame = Frame::new(2, 2, 8).unwrap();
    frame.bytes_mut()[12..16].copy_from_slice(&[2, 0, 0, 1]);
    assert_eq!(
        present_words(info, &frame, |_, _| panic!("write")),
        Err(Error::InvalidFrame)
    );
}

#[test]
fn retained_update_reuses_owned_frame_and_changes_output() {
    let mut scene = Scene::new();
    let node = |color| Node {
        position: Point { x: 0, y: 0 },
        clip: None,
        content: Content::Solid {
            width: 2,
            height: 2,
            color,
        },
    };
    let id = scene
        .insert(None, node(Color::rgba(255, 0, 0, 255)))
        .unwrap();
    let mut frame = Frame::new(2, 2, 8).unwrap();
    let allocation = frame.bytes().as_ptr();
    let info = validate(raw()).unwrap().info();
    for (color, expected) in [
        (Color::rgba(255, 0, 0, 255), 0xff0000),
        (Color::rgba(0, 255, 0, 128), 0x008000),
    ] {
        scene.update(id, node(color)).unwrap();
        CpuRenderer.render(&scene, &mut frame);
        let mut count = 0;
        present_words(info, &frame, |_, word| {
            assert_eq!(word, expected);
            count += 1;
        })
        .unwrap();
        assert_eq!(count, 4);
        assert_eq!(frame.bytes().as_ptr(), allocation);
    }
}
