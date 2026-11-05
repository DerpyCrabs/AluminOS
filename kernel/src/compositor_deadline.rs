//! Combine the renderer's monotonic timer with GPU completion polling.
pub fn next(now: u64, renderer: u64) -> Option<u64> {
    let completion = now.checked_add(4_000_000)?;
    Some(if renderer == 0 { completion } else { completion.min(renderer.max(now)) })
}
