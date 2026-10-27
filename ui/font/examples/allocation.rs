//! Native-host measurement only. Unsafe is confined to forwarding the System
//! allocator contract; this example is never part of the no_std library.
use aluminos_font::Font;
use aluminos_scene::Color;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

struct Counted;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
// SAFETY: allocation layouts and returned pointers are forwarded unchanged to
// System. Counters never dereference storage or participate in allocation.
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            let live = LIVE.fetch_add(layout.size(), SeqCst) + layout.size();
            PEAK.fetch_max(live, SeqCst);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) };
        LIVE.fetch_sub(layout.size(), SeqCst);
    }
}
#[global_allocator]
static ALLOC: Counted = Counted;
fn main() {
    println!(
        "Requested live/peak heap bytes; excludes allocator metadata, stacks and embedded rodata."
    );
    let baseline = LIVE.load(SeqCst);
    PEAK.store(baseline, SeqCst);
    let font = Font::embedded().unwrap();
    let resident = LIVE.load(SeqCst) - baseline;
    let parse_peak = PEAK.load(SeqCst) - baseline;
    println!(
        "font_resident={resident} parse_peak={parse_peak} embedded_bytes={}",
        aluminos_font::EMBEDDED_FONT.len()
    );
    PEAK.store(LIVE.load(SeqCst), SeqCst);
    let line = font
        .draw_line("Hello, café!", 20, Color::rgba(240, 240, 240, 255), 640)
        .unwrap();
    let line_live = LIVE.load(SeqCst) - baseline;
    let line_peak = PEAK.load(SeqCst) - baseline;
    println!(
        "font_plus_line_live={line_live} draw_peak={line_peak} frame_bytes={}",
        line.frame.bytes().len()
    );
    drop(line);
    PEAK.store(LIVE.load(SeqCst), SeqCst);
    let cjk = font
        .draw_line(
            "你好，中国！ café",
            24,
            Color::rgba(240, 240, 240, 255),
            640,
        )
        .unwrap();
    println!(
        "cjk_frame_bytes={} cjk_draw_peak={}",
        cjk.frame.bytes().len(),
        PEAK.load(SeqCst) - baseline
    );
    drop(cjk);
    assert_eq!(LIVE.load(SeqCst) - baseline, resident);
    let text = "W".repeat(1024);
    PEAK.store(LIVE.load(SeqCst), SeqCst);
    for _ in 0..10 {
        let line = font
            .draw_line(&text, 48, Color::rgba(255, 255, 255, 255), 4096)
            .unwrap();
        drop(line.frame.freeze().unwrap());
    }
    let stress_peak = PEAK.load(SeqCst) - baseline;
    drop(text);
    let retained = LIVE.load(SeqCst) - baseline;
    println!("ten_max_lines_peak={stress_peak} after_lines_live={retained}");
    assert_eq!(
        retained, resident,
        "draw/freeze/drop must release per-line allocation"
    );
    drop(font);
    assert_eq!(LIVE.load(SeqCst), baseline);
    println!("font_drop_returns_to_baseline=true");
}
