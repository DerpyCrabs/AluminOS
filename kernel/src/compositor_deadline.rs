//! Combine the renderer's monotonic timer with GPU completion polling.
pub fn next(now: u64, renderer: u64) -> Option<u64> {
    next_with_poll(now, renderer, 4_000_000)
}
pub fn next_with_poll(now: u64, renderer: u64, poll_ns: u64) -> Option<u64> {
    let completion = now.checked_add(poll_ns)?;
    Some(if renderer == 0 { completion } else { completion.min(renderer.max(now)) })
}
