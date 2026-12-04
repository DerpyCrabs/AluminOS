//! Actual native I/O on the explicit disposable modern test disk only.
use crate::{browser_diagnostics::BlockMode, virtio_device::Backend};
use aluminos_block::{BlockDevice, Completion, Error};
use aluminos_virtio::block::Driver;
use core::fmt::Write;
fn initial(sector: u64, index: usize) -> u8 {
    ((sector * 29 + index as u64 * 7 + 13) % 251) as u8
}
fn read(d: &mut Driver<Backend>, sector: u64) -> Result<[u8; 512], &'static str> {
    d.try_read(sector, 1).map_err(|_| "read submit")?;
    match d.wait_completion(100_000).map_err(|_| "read completion")? {
        Completion::Read { sector: done, data } if done == sector => data.try_into().map_err(|_| "read length"),
        _ => Err("read identity"),
    }
}
pub fn run(
    d: Driver<Backend>,
    mode: BlockMode,
    frames: &crate::frame_owner::Frames,
    out: &mut impl Write,
) -> Result<(), &'static str> {
    let (initial_status, reset_readback) =
        crate::input_handoff::block_status_observation().ok_or("missing actual handoff status")?;
    if (initial_status, reset_readback) != (0, 0) {
        return Err("block handoff status");
    }
    writeln!(out,"AluminOS: BLOCK handoff initial-status={initial_status} reset-readback={reset_readback} boot1001=unclaimed").map_err(|_|"console")?;
    let geometry = d.geometry();
    if geometry.sectors != 128 || geometry.read_only != (mode != BlockMode::ReadWrite) {
        return Err("test disk geometry");
    }
    writeln!(
        out,
        "AluminOS: BLOCK geometry sectors={} bytes=512 readonly={}",
        geometry.sectors, geometry.read_only
    )
    .map_err(|_| "console")?;
    match mode {
        BlockMode::Fault(kind) => run_fault(d, frames, out, kind),
        _ => run_normal(d, out),
    }
}
fn run_normal(mut d: Driver<Backend>, out: &mut impl Write) -> Result<(), &'static str> {
    let geometry = d.geometry();
    for sector in [0, geometry.sectors - 1] {
        let data = read(&mut d, sector)?;
        if data
            .iter()
            .enumerate()
            .any(|(i, &b)| b != initial(sector, i))
        {
            return Err("initial sector bytes");
        }
        writeln!(
            out,
            "AluminOS: BLOCK read lba={sector} bytes=512 pattern=verified"
        )
        .map_err(|_| "console")?;
    }
    d.try_read(0, 8).map_err(|_| "range submit")?;
    match d.wait_completion(100_000).map_err(|_| "range completion")? {
        Completion::Read { sector: 0, data } if data.len() == 4096 => {
            if data.iter().enumerate().any(|(i, &b)| b != initial((i / 512) as u64, i % 512)) {
                return Err("range content");
            }
        }
        _ => return Err("range identity"),
    }
    writeln!(out, "AluminOS: BLOCK range sectors=8 bytes=4096 verified=true").map_err(|_| "console")?;
    // Exercise the native owned-DMA bulk copy across many pages, including
    // bytes beyond the first cache line/page; the host fixture stays unchanged.
    let sectors=(geometry.sectors.min(u64::from(d.max_transfer_sectors()))) as u32;
    d.try_read(0,sectors).map_err(|_|"bulk range submit")?;
    match d.wait_completion(100_000).map_err(|_|"bulk range completion")? {
        Completion::Read{sector:0,data} if data.len()==sectors as usize*512 => {
            if data.iter().enumerate().any(|(i,&b)|b!=initial((i/512) as u64,i%512)){return Err("bulk range content")}
        },_=>return Err("bulk range identity"),
    }
    writeln!(out,"AluminOS: BLOCK bulk range verified=true").map_err(|_|"console")?;
    let depth = d.queue_depth();
    for sector in 0..depth { d.try_read(sector as u64, 1).map_err(|_| "queue submit")?; }
    if d.try_read(depth as u64, 1) != Err(Error::Busy) { return Err("queue bound"); }
    let mut seen = 0u64;
    for _ in 0..depth {
        match d.wait_completion(100_000).map_err(|_| "queue completion")? {
            Completion::Read { sector, data } if sector < depth as u64 && data.len() == 512 => {
                if seen & (1 << sector) != 0 || data.iter().enumerate().any(|(i,&b)| b != initial(sector,i)) {
                    return Err("queue identity or content");
                }
                seen |= 1 << sector;
            }
            _ => return Err("queue identity"),
        }
    }
    writeln!(out, "AluminOS: BLOCK queued depth={depth} identity=verified").map_err(|_| "console")?;
    if d.try_read(geometry.sectors, 1) != Err(Error::Bounds)
        || d.try_read(u64::MAX, 1) != Err(Error::Bounds)
    {
        return Err("capacity bounds");
    }
    writeln!(out, "AluminOS: BLOCK bounds end=rejected overflow=rejected")
        .map_err(|_| "console")?;
    let mut input = [0u8; 512];
    for (i, b) in input.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(13).wrapping_add(109);
    }
    if geometry.read_only {
        if d.try_write(17, &input) != Err(Error::ReadOnly) || d.poll() != Ok(None) {
            return Err("read-only mutation");
        }
        let data = read(&mut d, 17)?;
        if data.iter().enumerate().any(|(i, &b)| b != initial(17, i)) {
            return Err("read-only disk changed");
        }
        writeln!(out, "AluminOS: BLOCK readonly write=rejected before-submit")
            .map_err(|_| "console")?;
    } else {
        d.try_write(17, &input).map_err(|_| "write submit")?;
        input.fill(0xcc);
        if d.try_write(17, &input) != Err(Error::Busy) {
            return Err("pending write overwritten");
        }
        if d.wait_completion(100_000).map_err(|_| "write completion")?
            != (Completion::Write { sector: 17, sectors: 1 })
        {
            return Err("write identity");
        }
        writeln!(
            out,
            "AluminOS: BLOCK write lba=17 submitted=512 busy=preserved completed=512"
        )
        .map_err(|_| "console")?;
        if !d.supports_flush() { return Err("flush not negotiated"); }
        d.try_flush().map_err(|_| "flush submit")?;
        if d.wait_completion(100_000).map_err(|_| "flush completion")? != Completion::Flush {
            return Err("flush identity");
        }
        writeln!(out, "AluminOS: BLOCK flush negotiated=true completed=true").map_err(|_| "console")?;
        let data = read(&mut d, 17)?;
        if data
            .iter()
            .enumerate()
            .any(|(i, &b)| b != (i as u8).wrapping_mul(13).wrapping_add(109))
        {
            return Err("reread bytes");
        }
        writeln!(
            out,
            "AluminOS: BLOCK reread lba=17 bytes=512 pattern=verified"
        )
        .map_err(|_| "console")?;
    }
    writeln!(out, "AluminOS: BLOCK PASS").map_err(|_| "console")?;
    Ok(())
}

fn run_fault(
    mut d: Driver<Backend>,
    frames: &crate::frame_owner::Frames,
    out: &mut impl Write,
    kind: crate::block_fault::Kind,
) -> Result<(), &'static str> {
    let before = frames.availability();
    d.try_read(0, 1).map_err(|_| "fault read submit")?;
    let max_polls: usize = if matches!(kind, crate::block_fault::Kind::Timeout) {
        4_000_000
    } else {
        100_000
    };
    let result = d.wait_completion(max_polls);
    let expected = if matches!(kind, crate::block_fault::Kind::Timeout) {
        Error::Timeout
    } else {
        Error::Device
    };
    if result != Err(expected) {
        return Err("injected observation was accepted as success");
    }
    if d.try_read(1, 1) != Err(Error::Device) || d.poll() != Err(Error::Device) {
        return Err("fault was not sticky");
    }
    let (actual, observed, count) =
        crate::block_fault::observation().ok_or("no actual DMA fault observation")?;
    let expected_pair = match kind {
        crate::block_fault::Kind::ShortUsed => (513, 512),
        crate::block_fault::Kind::BadId => (0, 1),
        crate::block_fault::Kind::Timeout => (1, 0),
    };
    if (actual, observed) != expected_pair || count == 0 || (count as usize) > max_polls {
        return Err("wrong actual/observed scalar");
    }
    drop(d);
    let after = frames.availability();
    if before != after {
        return Err("live DMA frames reclaimed after fault/drop");
    }
    writeln!(out,"AluminOS: BLOCK injected-observation kind={} actual={actual} observed={observed} count={count}",kind.name()).map_err(|_|"console")?;
    writeln!(
        out,
        "AluminOS: BLOCK rejected error={expected:?} sticky=true"
    )
    .map_err(|_| "console")?;
    writeln!(
        out,
        "AluminOS: BLOCK quarantine frames-before={} frames-after={} retained=true",
        before.1, after.1
    )
    .map_err(|_| "console")?;
    writeln!(out, "AluminOS: BLOCK PASS").map_err(|_| "console")?;
    Ok(())
}
