use aluminos_display::{DisplayOutput, RawFramebuffer, ValidatedBootDisplay};
use aluminos_memory::{PhysAddr, PhysRange};
use aluminos_scene::Frame;

// Host-only owner shell: production claim/present/borrow methods are inserted
// verbatim by verify-spark.py. This does not simulate takeover or page tables.
mod memory {
    #[derive(Debug)]
    pub enum Error { Input(&'static str) }
    impl From<&'static str> for Error {
        fn from(s: &'static str) -> Self { Self::Input(s) }
    }
    pub struct Active {
        pub(super) display: Option<super::display::Resource>,
        pub(super) display_claimed: bool,
        pub(super) _tables: Option<()>,
    }
    impl Active {
        // PRODUCTION_METHODS
    }
}
mod display;
use memory::Active;

fn fixture() -> (Active, Box<[u32; 8]>) {
    let mut pixels = Box::new([0xdeadbeef; 8]);
    let base = pixels.as_mut_ptr() as u64;
    let page = base & !4095;
    let end = (base + 32 + 4095) & !4095;
    let display = ValidatedBootDisplay::new(RawFramebuffer {
        base, width: 2, height: 2, pitch: 12, bpp: 32, memory_model: 1,
        red_size: 8, red_shift: 16, green_size: 8, green_shift: 8,
        blue_size: 8, blue_shift: 0,
    }, 0, PhysRange::new(PhysAddr::new(page), end - page).unwrap()).unwrap();
    (Active { display: Some(display::Resource::prepare(display)),
        display_claimed: false, _tables: Some(()) }, pixels)
}
fn frame(red: u8) -> Frame {
    let mut f = Frame::new(2, 2, 8).unwrap();
    for p in f.bytes_mut().chunks_exact_mut(4) { p.copy_from_slice(&[red, 0, 0, 255]); }
    f
}
#[test]
fn redraw_after_external_claim_preserves_padding_and_one_shot() {
    let (mut a, pixels) = fixture();
    a.claim_display().unwrap().present(&frame(1)).unwrap();
    a.present_display(&frame(2)).unwrap();
    a.present_display(&frame(3)).unwrap();
    assert_eq!(*pixels, [0x30000, 0x30000, 0xdeadbeef, 0x30000, 0x30000,
        0xdeadbeef, 0xdeadbeef, 0xdeadbeef]);
    assert!(matches!(a.claim_display(), Err(memory::Error::Input("display already claimed"))));
}
#[test]
fn scoped_present_does_not_consume_external_claim() {
    let (mut a, _pixels) = fixture();
    a.present_display(&frame(2)).unwrap();
    assert!(!a.display_claimed);
    a.claim_display().unwrap();
    a.present_display(&frame(3)).unwrap();
}
#[test]
fn missing_resource_fails_without_consuming_claim() {
    let (mut a, pixels) = fixture();
    a.display = None;
    assert!(matches!(a.present_display(&frame(1)), Err(memory::Error::Input("no owned display"))));
    assert!(a.claim_display().is_err());
    assert!(!a.display_claimed);
    assert_eq!(*pixels, [0xdeadbeef; 8]);
}
#[test]
fn poison_blocks_both_paths_even_after_claim() {
    let (mut a, pixels) = fixture();
    a.claim_display().unwrap();
    a._tables = None;
    assert!(matches!(a.present_display(&frame(1)), Err(memory::Error::Input("x86 mapping owner poisoned"))));
    assert!(matches!(a.claim_display(), Err(memory::Error::Input("x86 mapping owner poisoned"))));
    assert_eq!(*pixels, [0xdeadbeef; 8]);
}
#[test]
fn invalid_frame_writes_nothing_and_releases_scoped_borrow() {
    let (mut a, pixels) = fixture();
    a.claim_display().unwrap();
    assert!(matches!(a.present_display(&Frame::new(1, 1, 4).unwrap()),
        Err(memory::Error::Input("display presentation failed"))));
    assert_eq!(*pixels, [0xdeadbeef; 8]);
    a.present_display(&frame(7)).unwrap();
    assert_eq!(pixels[0], 0x70000);
}
