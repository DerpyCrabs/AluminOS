//! Xe3LPD (Display 30 / Panther Lake) Display Microcontroller (DMC) loader,
//! DC5/DC6 enablement, and DMC wakelock protocol.
//!
//! Hardware reference: Intel MIT Linux `intel_dmc.c` / `intel_dmc_wl.c` (7.3.x).
//! Loads Main DMC (`0x80000`) and Pipe A DMC (`0x90000`) from the authenticated
//! `xe3lpd-dmc-2.36.bin` firmware package so full-frame eDP Panel Replay at
//! 120 Hz can enter DC5/DC6 and unlock Package C10.
#![forbid(unsafe_code)]

use super::intel_guc_upload::Bus;

const CSS_HEADER_BYTES: usize = 128;
const DMC_HEADER_V3_BYTES: usize = 256;
const DMC_V3_SIGNATURE: [u8; 4] = *b">>@@";
const MAX_MMIO_PAIRS: usize = 20;

pub const DMC_ID_MAIN: u8 = 0;
pub const DMC_ID_PIPE_A: u8 = 1;

pub const PIPEDMC_CONTROL: u32 = 0x45250;
pub const DC_STATE_EN: u32 = 0x45504;
pub const DC_STATE_EN_UPTO_DC6: u32 = 0x2;
const DC_MASK: u32 = (1 << 30) | 0xb;

pub const CHICKEN_DCPR_1: u32 = 0x46430;
pub const CHICKEN_DCPR_2: u32 = 0x46434;
const CHICKEN_DCPR_1_BITS: u32 = 0x0000_2008;
const CHICKEN_DCPR_2_VALUE: u32 = 0x0000_0016;

pub const DMC_DC5_COUNT: u32 = 0x8f054;
pub const DMC_WAKELOCK1_CTL: u32 = 0x8f140;
pub const DMC_WAKELOCK_CFG: u32 = 0x8f1b0;
pub const DMC_WAKELOCK_CFG_ENABLE: u32 = 1 << 31;
pub const DMC_WAKELOCK_CTL_REQ: u32 = 1 << 31;
pub const DMC_WAKELOCK_CTL_ACK: u32 = 1 << 15;

const DMC_EVT_CTL_INITIAL: u32 = 0x0003_0100;
const DMC_EVT_CTL_DISABLED_FALSE: u32 = 0x8003_0100;

#[derive(Debug, PartialEq, Eq)]
pub struct Section<'a> {
    pub start_mmioaddr: u32,
    pub mmio_count: usize,
    pub mmio_addrs: [u32; MAX_MMIO_PAIRS],
    pub mmio_values: [u32; MAX_MMIO_PAIRS],
    pub payload: &'a [u8],
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Parse a wildcard (`**`) section for `dmc_id` from a v2 DMC firmware package
/// carrying `intel_dmc_header_v3` headers.
pub fn parse_section(image: &[u8], dmc_id: u8) -> Option<Section<'_>> {
    if image.len() < CSS_HEADER_BYTES + 16 {
        return None;
    }
    let pkg = &image[CSS_HEADER_BYTES..];
    let pkg_header_len = usize::from(pkg[0]).checked_mul(4)?;
    let pkg_header_ver = pkg[1];
    if pkg_header_ver != 2 || pkg_header_len < 16 || CSS_HEADER_BYTES + pkg_header_len > image.len()
    {
        return None;
    }
    let num_entries = read_u32_le(pkg, 12)? as usize;
    let mut fw_offset_dwords = None;
    for index in 0..num_entries {
        let off = 16usize.checked_add(index.checked_mul(12)?)?;
        if off + 12 > pkg_header_len {
            break;
        }
        let entry_id = pkg[off + 1];
        let stepping = pkg[off + 2];
        let substepping = pkg[off + 3];
        if entry_id == dmc_id && stepping == b'*' && substepping == b'*' {
            fw_offset_dwords = Some(read_u32_le(pkg, off + 4)? as usize);
            break;
        }
    }
    let hdr_off = CSS_HEADER_BYTES
        .checked_add(pkg_header_len)?
        .checked_add(fw_offset_dwords?.checked_mul(4)?)?;
    let hdr = image.get(hdr_off..hdr_off.checked_add(DMC_HEADER_V3_BYTES)?)?;
    if hdr[0..4] != DMC_V3_SIGNATURE || hdr[4] != 64 || hdr[5] != 3 {
        return None;
    }
    let fw_size_dwords = read_u32_le(hdr, 12)? as usize;
    let start_mmioaddr = read_u32_le(hdr, 20)?;
    let mmio_count = read_u32_le(hdr, 92)? as usize;
    if fw_size_dwords == 0 || mmio_count > MAX_MMIO_PAIRS {
        return None;
    }
    let mut mmio_addrs = [0u32; MAX_MMIO_PAIRS];
    let mut mmio_values = [0u32; MAX_MMIO_PAIRS];
    for i in 0..mmio_count {
        mmio_addrs[i] = read_u32_le(hdr, 96 + i * 4)?;
        mmio_values[i] = read_u32_le(hdr, 176 + i * 4)?;
    }
    let payload_start = hdr_off.checked_add(DMC_HEADER_V3_BYTES)?;
    let payload_bytes = fw_size_dwords.checked_mul(4)?;
    let payload = image.get(payload_start..payload_start.checked_add(payload_bytes)?)?;
    Some(Section {
        start_mmioaddr,
        mmio_count,
        mmio_addrs,
        mmio_values,
        payload,
    })
}

fn acquire_wakelock_raw<B: Bus>(bus: &mut B) -> Result<bool, B::Fault> {
    bus.write(DMC_WAKELOCK1_CTL, DMC_WAKELOCK_CTL_REQ)?;
    let start = bus.now_ns();
    for _ in 0..50_000 {
        let value = bus.read(DMC_WAKELOCK1_CTL)?;
        if value != u32::MAX && (value & DMC_WAKELOCK_CTL_ACK) != 0 {
            return Ok(true);
        }
        if bus.now_ns().wrapping_sub(start) >= 5_000_000 {
            break;
        }
        bus.relax();
    }
    Ok(false)
}

fn clear_dc_state<B: Bus>(bus: &mut B) -> Result<(), B::Fault> {
    let cur = bus.read(DC_STATE_EN)?;
    if cur == u32::MAX {
        return Ok(());
    }
    let target = cur & !DC_MASK;
    bus.write(DC_STATE_EN, target)?;
    let mut stable = 0u32;
    for _ in 0..100 {
        let observed = bus.read(DC_STATE_EN)?;
        if observed == target {
            stable += 1;
            if stable == 7 {
                break;
            }
        } else {
            stable = 0;
            bus.write(DC_STATE_EN, target)?;
        }
    }
    Ok(())
}

/// Upload Xe3LPD Main + Pipe A DMC firmware, enable DMC wakelock protection,
/// and hold the wakelock until Panel Replay enables DC6.
pub fn load_xe3lpd<B: Bus>(bus: &mut B, image: &[u8]) -> Result<bool, B::Fault> {
    let (Some(main), Some(pipe_a)) = (
        parse_section(image, DMC_ID_MAIN),
        parse_section(image, DMC_ID_PIPE_A),
    ) else {
        return Ok(false);
    };
    if main.start_mmioaddr != 0x80000 || pipe_a.start_mmioaddr != 0x90000 {
        return Ok(false);
    }
    // Keep Pipe A DMC halted while updating event tables and program RAM.
    bus.write(PIPEDMC_CONTROL, 0)?;
    for reg in (0x8f034u32..=0x8f050u32).step_by(4) {
        bus.write(reg, DMC_EVT_CTL_INITIAL)?;
    }
    for reg in (0x5f034u32..=0x5f050u32).step_by(4) {
        bus.write(reg, DMC_EVT_CTL_INITIAL)?;
    }
    for (index, chunk) in main.payload.chunks_exact(4).enumerate() {
        let word = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        bus.write(main.start_mmioaddr + (index as u32) * 4, word)?;
    }
    for i in 0..main.mmio_count {
        bus.write(main.mmio_addrs[i], main.mmio_values[i])?;
    }
    for (index, chunk) in pipe_a.payload.chunks_exact(4).enumerate() {
        let word = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        bus.write(pipe_a.start_mmioaddr + (index as u32) * 4, word)?;
    }
    for i in 0..pipe_a.mmio_count {
        let reg = pipe_a.mmio_addrs[i];
        // Match Linux intel_dmc.c: disable unused Pipe A flipq/vblank event handlers
        // with one-shot FALSE events while keeping HTP and SSP_BASE verbatim.
        let val = if (0x5f034..=0x5f050).contains(&reg) {
            DMC_EVT_CTL_DISABLED_FALSE
        } else {
            pipe_a.mmio_values[i]
        };
        bus.write(reg, val)?;
    }
    bus.write(PIPEDMC_CONTROL, 1)?;
    let dcpr1 = bus.read(CHICKEN_DCPR_1)?;
    if dcpr1 != u32::MAX {
        bus.write(CHICKEN_DCPR_1, dcpr1 | CHICKEN_DCPR_1_BITS)?;
    }
    bus.write(CHICKEN_DCPR_2, CHICKEN_DCPR_2_VALUE)?;
    let wl_cfg = bus.read(DMC_WAKELOCK_CFG)?;
    if wl_cfg == u32::MAX {
        return Ok(false);
    }
    bus.write(DMC_WAKELOCK_CFG, wl_cfg | DMC_WAKELOCK_CFG_ENABLE)?;
    let _ = acquire_wakelock_raw(bus)?;
    Ok(true)
}

/// Allow DMC to enter DC5/DC6 when Panel Replay enters SLEEP by enabling
/// `DC_STATE_EN_UPTO_DC6` and releasing the DMC wakelock.
#[allow(dead_code, reason = "Direct DC6 enablement exercised by host DMC unit tests")]
pub fn enable_dc6<B: Bus>(bus: &mut B) -> Result<bool, B::Fault> {
    if !enable_dc6_held(bus)? {
        return Ok(false);
    }
    bus.write(DMC_WAKELOCK1_CTL, 0)?;
    Ok(true)
}

/// Enable `DC_STATE_EN_UPTO_DC6` while keeping the DMC wakelock held until the
/// current in-flight page flip latches and calls `release_wakelock`.
pub fn enable_dc6_held<B: Bus>(bus: &mut B) -> Result<bool, B::Fault> {
    let wl_cfg = bus.read(DMC_WAKELOCK_CFG)?;
    if wl_cfg == u32::MAX || (wl_cfg & DMC_WAKELOCK_CFG_ENABLE) == 0 {
        return Ok(false);
    }
    bus.write(DC_STATE_EN, DC_STATE_EN_UPTO_DC6)?;
    Ok(true)
}

/// Acquire the DMC wakelock if Display 30 DC5/DC6 is active and the wakelock is
/// not already held. Caller pairs this with `release_wakelock` once the flip
/// latches so DMC never races with an in-flight `PLANE_SURF` commit.
pub fn acquire_wakelock<B: Bus>(bus: &mut B, display30: bool) -> Result<(), B::Fault> {
    if !display30 {
        return Ok(());
    }
    let wl_cfg = bus.read(DMC_WAKELOCK_CFG)?;
    if wl_cfg == u32::MAX || (wl_cfg & DMC_WAKELOCK_CFG_ENABLE) == 0 {
        return Ok(());
    }
    let ctl = bus.read(DMC_WAKELOCK1_CTL)?;
    if ctl != u32::MAX && (ctl & DMC_WAKELOCK_CTL_REQ) == 0 {
        let _ = acquire_wakelock_raw(bus)?;
    }
    Ok(())
}

/// Release the DMC wakelock after a flip latches if DC5/DC6 is enabled.
pub fn release_wakelock<B: Bus>(bus: &mut B, display30: bool) -> Result<(), B::Fault> {
    if !display30 {
        return Ok(());
    }
    let wl_cfg = bus.read(DMC_WAKELOCK_CFG)?;
    if wl_cfg == u32::MAX || (wl_cfg & DMC_WAKELOCK_CFG_ENABLE) == 0 {
        return Ok(());
    }
    let dc = bus.read(DC_STATE_EN)?;
    if dc != u32::MAX && (dc & 0x3) != 0 {
        bus.write(DMC_WAKELOCK1_CTL, 0)?;
        let start = bus.now_ns();
        for _ in 0..50_000 {
            let v = bus.read(DMC_WAKELOCK1_CTL)?;
            if v == u32::MAX || (v & DMC_WAKELOCK_CTL_ACK) == 0 || bus.now_ns().wrapping_sub(start) >= 5_000_000 {
                break;
            }
            bus.relax();
        }
    }
    Ok(())
}

/// Temporarily disable DC5/DC6 while keeping DMC loaded and the wakelock held
/// (used across stream retiming / refresh rate switches).
pub fn suspend_dc6<B: Bus>(bus: &mut B) -> Result<(), B::Fault> {
    let wl_cfg = bus.read(DMC_WAKELOCK_CFG)?;
    if wl_cfg == u32::MAX || (wl_cfg & DMC_WAKELOCK_CFG_ENABLE) == 0 {
        return Ok(());
    }
    let ctl = bus.read(DMC_WAKELOCK1_CTL)?;
    if ctl != u32::MAX && (ctl & DMC_WAKELOCK_CTL_REQ) == 0 {
        let _ = acquire_wakelock_raw(bus)?;
    }
    clear_dc_state(bus)
}

/// Fully retire DC5/DC6 and DMC wakelock before releasing display power wells.
pub fn shutdown<B: Bus>(bus: &mut B) -> Result<(), B::Fault> {
    suspend_dc6(bus)?;
    let wl_cfg = bus.read(DMC_WAKELOCK_CFG)?;
    if wl_cfg != u32::MAX && (wl_cfg & DMC_WAKELOCK_CFG_ENABLE) != 0 {
        bus.write(PIPEDMC_CONTROL, 0)?;
        bus.write(DMC_WAKELOCK1_CTL, 0)?;
        bus.write(DMC_WAKELOCK_CFG, wl_cfg & !DMC_WAKELOCK_CFG_ENABLE)?;
    }
    Ok(())
}

/// Execute `f` with the DMC wakelock held whenever Display 30 DC5/DC6 is active
/// and the wakelock is currently released. Releases the wakelock afterward only
/// if DC5/DC6 remains enabled.
pub fn with_wakelock<B: Bus, T>(bus: &mut B, display30: bool, f: impl FnOnce(&mut B) -> T) -> T {
    if !display30 {
        return f(bus);
    }
    let need = bus
        .read(DMC_WAKELOCK_CFG)
        .is_ok_and(|v| v != u32::MAX && (v & DMC_WAKELOCK_CFG_ENABLE) != 0)
        && bus
            .read(DC_STATE_EN)
            .is_ok_and(|v| v != u32::MAX && (v & 0x3) != 0)
        && bus
            .read(DMC_WAKELOCK1_CTL)
            .is_ok_and(|v| v != u32::MAX && (v & DMC_WAKELOCK_CTL_REQ) == 0);
    if need {
        let _ = acquire_wakelock_raw(bus);
    }
    let out = f(bus);
    if need
        && bus
            .read(DC_STATE_EN)
            .is_ok_and(|v| v != u32::MAX && (v & 0x3) != 0)
    {
        let _ = bus.write(DMC_WAKELOCK1_CTL, 0);
    }
    out
}
