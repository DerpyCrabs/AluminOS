//! Exclusive native PCI ownership. Numeric BAR descriptions are never authority.
//! Claims and mapping backing are permanently retained by BootstrapHost (ADR0030).
use aluminos_acpi::{
    host::{HostError, Result},
    pci::{ResourceKind, Window},
};

/// Last claim operation attempted; diagnostics confer no device authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimStage {
    ConfigConflict { start:u64, owner_start:u64, owner_end:u64, device:bool },
    TranslationEnabled { offset: usize, capability: u16, control: u32 },
    ResetReadback { id:u32, command:u32 }, ResetTranslation, RestoreBars, Inventory, Header, RootConfig, ParentBridge, ConfigExclusivity, ConfigMap, Identity, FunctionReset,
    UsbWindow, UsbReset, NvmeWindow, NvmeReset, DmaOff, BusMasterEnabled, QuarantineWindows, InputReset, BlockReset, SoundReset, LpssReset, NetworkReset, GpuReset, BusMasterClear, BarSizing, BarTranslation,
    BarExclusions, BarMap, DmaAdmission, DmaRead, DmaWrite, DmaReset, DmaVerify, FirmwarePrepare, FirmwareUpload, FirmwareVerify, VbiosRead, VbiosParse, FwsecPrepare, FwsecUpload, FwsecRestore, GspPrepare, GspBoot, FwsecUnload, FwsecReset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SizedBar {
    pub bus: u64,
    pub bytes: u64,
}
/// Internal transaction seam; production accesses only the admitted Host ECAM lease.
pub(crate) trait Configuration {
    fn read(&mut self, offset: usize, short: bool) -> Result<u32>;
    fn read8(&mut self, _offset: usize) -> Result<u8> { Err(HostError::Unsupported) }
    fn write8(&mut self, _offset: usize, _value: u8) -> Result<()> { Err(HostError::Unsupported) }
    fn write(&mut self, offset: usize, short: bool, value: u32) -> Result<()>;
}
fn checked_write(c: &mut impl Configuration, offset: usize, short: bool, value: u32) -> Result<()> {
    c.write(offset, short, value)?;
    if c.read(offset, short)? != value {
        return Err(HostError::Mapping);
    }
    Ok(())
}
/// Validated offsets, not MMIO/configuration authority. Access still requires
/// the original Device and its exclusively borrowed BAR under CPU0 admission.
#[derive(Debug)]
pub(crate) struct MsixLayout {
    capability: usize,
    control: u32,
    pub(crate) table_bar: u8,
    pub(crate) table_offset: u64,
    pub(crate) entries: u16,
}
fn master_interrupts_contained(c: &mut impl Configuration, command: u32) -> Result<bool> {
    Ok(command & 7 == 6 && (command & 0x400 != 0 || c.read8(0x3d)? == 0))
}
pub(crate) fn prepare_msix(c: &mut impl Configuration, bars: [Option<u64>; 6]) -> Result<MsixLayout> {
    let command = c.read(4, true)?;
    if !master_interrupts_contained(c, command)? || c.read(6, true)? & 0x10 == 0 {
        return Err(HostError::Denied);
    }
    let mut next = c.read8(0x34)? as usize;
    let mut seen = [false; 256];
    let mut selected = None;
    let mut regions = [None; 64];
    let mut count = 0;
    while next != 0 {
        if !(0x40..=0xfc).contains(&next) || next % 4 != 0 || seen[next] {
            return Err(HostError::Invalid);
        }
        seen[next] = true;
        let kind = c.read8(next)?;
        if kind == 5 && c.read(next + 2, true)? & 1 != 0 { return Err(HostError::Denied); }
        if kind == 0x11 {
            if next > 0xf4 || selected.replace(next).is_some() { return Err(HostError::Invalid); }
        }
        if kind == 9 {
            let length = c.read8(next + 2)? as usize;
            let kind = c.read8(next + 3)?;
            if (1..=4).contains(&kind) {
                if length < 16 || next + length > 256 { return Err(HostError::Invalid); }
                let bar = c.read8(next + 4)?;
                let start = u64::from(c.read(next + 8, false)?);
                let length = u64::from(c.read(next + 12, false)?);
                regions[count] = Some((bar, start, length));
                count += 1;
            }
        }
        next = c.read8(next + 1)? as usize;
    }
    let capability = selected.ok_or(HostError::Unsupported)?;
    let control = c.read(capability + 2, true)?;
    if control & 0x8000 != 0 { return Err(HostError::Denied); }
    let entries = ((control & 0x7ff) + 1) as u16;
    let table = c.read(capability + 4, false)?;
    let pending = c.read(capability + 8, false)?;
    let ranges = [(table, u64::from(entries) * 16), (pending, u64::from(entries).div_ceil(64) * 8)];
    for (field, length) in ranges {
        let bar = (field & 7) as u8;
        let start = u64::from(field & !7);
        let end = start.checked_add(length).ok_or(HostError::Invalid)?;
        let limit = bars.get(bar as usize).copied().flatten().ok_or(HostError::Invalid)?;
        if end > limit { return Err(HostError::Invalid); }
        for &(other_bar, other_start, other_length) in regions[..count].iter().flatten() {
            let other_end = other_start.checked_add(other_length).ok_or(HostError::Invalid)?;
            if bar == other_bar && start < other_end && other_start < end { return Err(HostError::Denied); }
        }
        // Also exclude PBA/table overlap. Neither span may alias driver MMIO.
        regions[count] = Some((bar, start, length));
        count += 1;
    }
    let layout = MsixLayout { capability, control, table_bar: (table & 7) as u8,
        table_offset: u64::from(table & !7), entries };
    checked_write(c, capability + 2, true, control | 0xc000)?;
    Ok(layout)
}
/// Only after table/event readbacks and permanent destination acceptance.
pub(crate) fn activate_msix(c: &mut impl Configuration, layout: &MsixLayout) -> Result<()> {
    if c.read8(layout.capability)? != 0x11
        || c.read(layout.capability + 2, true)? != layout.control | 0xc000 {
        return Err(HostError::Denied);
    }
    checked_write(c, layout.capability + 2, true, (layout.control | 0x8000) & !0x4000)
}
/// Single-message MSI configuration, validated before any register mutation.
/// This value is only a layout; the exclusive Device remains the authority.
#[derive(Debug)]
pub(crate) struct MsiLayout { capability: usize, control: u32 }
pub(crate) fn prepare_msi(c: &mut impl Configuration) -> Result<MsiLayout> {
    let command = c.read(4, true)?;
    if !master_interrupts_contained(c, command)? || c.read(6,true)? & 0x10 == 0 {
        return Err(HostError::Denied);
    }
    let mut next=c.read8(0x34)? as usize;
    let mut seen=[false;256]; let mut selected=None;
    while next!=0 {
        if !(0x40..=0xfc).contains(&next) || next%4!=0 || seen[next] {return Err(HostError::Invalid);}
        seen[next]=true;
        let kind=c.read8(next)?;
        if kind==0x11 && c.read(next+2,true)?&0x8000!=0 {return Err(HostError::Denied);}
        if kind==5 {
            if selected.replace(next).is_some() {return Err(HostError::Invalid);}
        }
        next=c.read8(next+1)? as usize;
    }
    let capability=selected.ok_or(HostError::Unsupported)?;
    let control=c.read(capability+2,true)?;
    // Enabled MSI or multiple-message mode must not be silently redirected.
    if control&0x71!=0 {return Err(HostError::Denied);}
    let size=if control&0x100!=0 {if control&0x80!=0 {24}else{20}}
        else if control&0x80!=0 {14}else{10};
    if capability+size>256 || seen[capability+1..capability+size].iter().any(|v|*v) {
        return Err(HostError::Invalid);
    }
    Ok(MsiLayout {capability,control})
}
pub(crate) fn activate_msi(c:&mut impl Configuration,l:&MsiLayout,address:u64,data:u32)->Result<()> {
    let wide=l.control&0x80!=0;
    if address&3!=0 || (!wide && address>>32!=0) || data>u16::MAX as u32 {
        return Err(HostError::Invalid);
    }
    if c.read8(l.capability)?!=5 || c.read(l.capability+2,true)?!=l.control {
        return Err(HostError::Denied);
    }
    checked_write(c,l.capability+4,false,address as u32)?;
    if wide {checked_write(c,l.capability+8,false,(address>>32) as u32)?;}
    checked_write(c,l.capability+if wide {12}else{8},true,data)?;
    if l.control&0x100!=0 {
        // Only vector zero is enabled; preserve masks for unowned vectors.
        let offset=l.capability+if wide {16}else{12};
        let mask=c.read(offset,false)?;
        checked_write(c,offset,false,mask&!1)?;
    }
    checked_write(c,l.capability+2,true,l.control|1)
}
/// Release inherited message routing after exclusive FLR and DMA shutdown.
pub(crate) fn clear_reset_interrupts(c: &mut impl Configuration) -> Result<()> {
    if c.read(4, true)? & 4 != 0 { return Err(HostError::Denied); }
    if c.read(6, true)? & 0x10 == 0 { return Ok(()); }
    let mut next = usize::from(c.read8(0x34)?);
    let mut seen = [false; 256];
    while next != 0 {
        if !(0x40..=0xfc).contains(&next) || next % 4 != 0 || seen[next] {
            return Err(HostError::Invalid);
        }
        seen[next] = true;
        let enable = match c.read8(next)? {
            5 => 1,
            0x11 => 0x8000,
            _ => 0,
        };
        if enable != 0 {
            let control = c.read(next + 2, true)?;
            if control & enable != 0 {
                checked_write(c, next + 2, true, control & !enable)?;
            }
        }
        next = usize::from(c.read8(next + 1)?);
    }
    Ok(())
}
pub(crate) fn disable_msi(c:&mut impl Configuration,l:&MsiLayout)->Result<()> {
    if c.read8(l.capability)?!=5 || c.read(l.capability+2,true)?!=l.control|1 {
        return Err(HostError::Denied);
    }
    checked_write(c,l.capability+2,true,l.control)
}
#[cfg(not(test))]
pub(crate) struct MsiRoute {
    pub(crate) source:usize,
    pub(crate) layout:MsiLayout,
    pub(crate) binding:aluminos_platform::Binding,
}
/// Only a caller holding a device reset receipt may invoke this resource step.
/// A command readback is containment, not a substitute for device reset.
pub(crate) fn clear_bus_master(c: &mut impl Configuration) -> Result<()> {
    let command = c.read(4, true)?;
    checked_write(c, 4, true, command & !4)
}
/// Final failed-claim/enable cleanup; resources remain retained in all cases.
pub(crate) fn quarantine_decode(c: &mut impl Configuration, command: u32, poisoned: &mut bool) {
    // A failed/ignored write or failed/mismatched readback leaves B's decoded
    // extent uncertain. Root-window exclusion alone cannot revoke live A handles:
    // poison the shared Host admission, retaining every claim and mapping.
    if checked_write(c, 4, true, command & !7).is_err() {
        *poisoned = true;
    }
}
/// Snapshot first, disable I/O+memory decode and bus mastering, size pairs, restore.
/// Every mutation failure stays quarantined by the caller even if cleanup succeeds.
/// Error cleanup never re-enables decode. No BAR restoration if disabling cannot
/// be verified: touching addresses with live decode would compound the failure.
pub(crate) fn size_bars(c: &mut impl Configuration) -> Result<[Option<SizedBar>; 6]> {
    size_bars_inner(c, false)
}
/// Memory-only physical drivers retain exclusive configuration ownership and
/// permanently leave I/O decoding disabled. I/O BARs are never probed or mapped.
pub(crate) fn size_memory_bars(c: &mut impl Configuration) -> Result<[Option<SizedBar>; 6]> {
    size_bars_inner(c, true)
}
fn size_bars_inner(c: &mut impl Configuration, memory_only: bool) -> Result<[Option<SizedBar>; 6]> {
    let command = c.read(4, true)?;
    if command & 4 != 0 {
        return Err(HostError::Denied);
    }
    let disabled = command & !7;
    let mut saved = [0; 6];
    for (i, v) in saved.iter_mut().enumerate() {
        *v = c.read(16 + i * 4, false)?;
    }
    if let Err(e) = checked_write(c, 4, true, disabled) {
        let _ = checked_write(c, 4, true, disabled);
        return Err(e);
    }
    let mut io_slots = [false; 6];
    let mut slot = 0;
    while slot < 6 {
        io_slots[slot] = saved[slot] & 1 != 0;
        slot += if !io_slots[slot] && saved[slot] & 6 == 4 { 2 } else { 1 };
    }
    let probe = (|| {
        let mut result = [None; 6];
        let mut i = 0;
        while i < 6 {
            let low = saved[i];
            if memory_only && low & 1 != 0 { i += 1; continue; }
            if low & 1 != 0 || low & 6 == 2 || low & 6 == 6 {
                return Err(HostError::Unsupported);
            }
            let wide = low & 6 == 4;
            if wide && i == 5 {
                return Err(HostError::Unsupported);
            }
            c.write(16 + i * 4, false, u32::MAX)?;
            if wide {
                c.write(20 + i * 4, false, u32::MAX)?;
            }
            let mask_low = c.read(16 + i * 4, false)?;
            let mask_high = if wide { c.read(20 + i * 4, false)? } else { 0 };
            // Restore this BAR before continuing; paired halves with decode off.
            checked_write(c, 16 + i * 4, false, low)?;
            if wide {
                checked_write(c, 20 + i * 4, false, saved[i + 1])?;
            }
            if mask_low == 0 && !wide {
                if low != 0 {
                    return Err(HostError::Invalid);
                }
                i += 1;
                continue;
            }
            if mask_low & 15 != low & 15 {
                return Err(HostError::Invalid);
            }
            let mask = (mask_low & !15) as u64 | ((mask_high as u64) << 32);
            let bus = (low & !15) as u64 | if wide { (saved[i + 1] as u64) << 32 } else { 0 };
            let bytes = if wide {
                (!mask).checked_add(1)
            } else {
                Some((!mask as u32 as u64) + 1)
            }
            .filter(|n| *n >= 16 && n.is_power_of_two())
            .ok_or(HostError::Invalid)?;
            if bus == 0 || bus & (bytes - 1) != 0 || bus.checked_add(bytes).is_none() {
                return Err(HostError::Denied);
            }
            result[i] = Some(SizedBar { bus, bytes });
            i += if wide { 2 } else { 1 };
        }
        Ok(result)
    })();
    if probe.is_err() {
        // Continue all cleanup attempts, including a half-written 64-bit pair.
        for (i, v) in saved.iter().enumerate() {
            if memory_only && io_slots[i] { continue; }
            let _ = checked_write(c, 16 + i * 4, false, *v);
        }
        let _ = checked_write(c, 4, true, disabled);
        return probe;
    }
    if let Err(e) = checked_write(c, 4, true, if memory_only { command & !1 } else { command }) {
        let _ = checked_write(c, 4, true, disabled);
        return Err(e);
    }
    probe
}

/// xHCI halt followed by host-controller reset before BAR sizing.
/// The exclusive caller retains all unresolved root windows until this returns.
pub(crate) fn reset_xhci(mmio:&mut impl Configuration, vendor:u16, mut now:impl FnMut()->Result<u64>)->Result<()> {
    let cap=mmio.read(0,false)?;
    let op=(cap&255) as usize;
    if !(0x20..=0x100).contains(&op) || op%4!=0 || cap>>16<0x100 {return Err(HostError::Unsupported);}
    // Firmware may return while its controller reset is still completing.
    // USBCMD must remain untouched until USBSTS.CNR clears.
    let start = now()?;
    let mut ready = false;
    for _ in 0..1_000_000 {
        if mmio.read(op + 4, false)? & (1 << 11) == 0 {
            ready = true;
            break;
        }
        if now()?.saturating_sub(start) >= 1_000_000_000 { break; }
        core::hint::spin_loop();
    }
    if !ready { return Err(HostError::Timeout); }
    for (register,value,check,mask,expected) in [(op,0,op+4,1,1),(op,2,op,2,0)] {
        mmio.write(register,false,value)?;
        if value == 2 && vendor == 0x8086 {
            // Intel xHCI may hang the host on any register access immediately
            // after HCRST. Use the independent host clock during this interval.
            let start = now()?;
            let mut elapsed = false;
            for _ in 0..1_000_000 {
                if now()?.saturating_sub(start) >= 1_000_000 { elapsed = true; break; }
                core::hint::spin_loop();
            }
            if !elapsed { return Err(HostError::Timeout); }
        }
        let start=now()?;let mut complete=false;
        for _ in 0..1_000_000 {
            if mmio.read(check,false)?&mask==expected {complete=true;break;}
            if now()?.saturating_sub(start)>1_000_000_000 {break;}
            core::hint::spin_loop();
        }
        if !complete{return Err(HostError::Timeout);}
    }
    let start=now()?;
    for _ in 0..1_000_000 {
        if mmio.read(op+4,false)?&((1<<11)|1)==1 {return Ok(());}
        if now()?.saturating_sub(start)>1_000_000_000 {break;}
    }
    Err(HostError::Denied)
}

/// NVMe controller disable before BAR sizing or new DMA publication. Masking
/// interrupts/BME is not a DMA fence; both accepted EN=0 and RDY=0 are required.
pub(crate) fn reset_nvme(mmio:&mut impl Configuration, mut now:impl FnMut()->Result<u64>)->Result<()> {
    let cap=u64::from(mmio.read(0,false)?) | (u64::from(mmio.read(4,false)?)<<32);
    if cap==u64::MAX || cap & (1<<37)==0 {return Err(HostError::Unsupported);}
    let timeout=(((cap>>24)&255)+1)*500_000_000;
    mmio.write(0x0c,false,u32::MAX)?;
    mmio.write(0x14,false,0)?;
    if mmio.read(0x14,false)?&1!=0 {return Err(HostError::Denied);}
    let start=now()?;let mut previous=start;
    for _ in 0..1_000_000 {
        // A fatal controller still must be stopped. CFS does not invalidate a
        // successful reset, and must not bypass the RDY check either.
        if mmio.read(0x1c,false)?&1==0 {return Ok(());}
        let current=now()?;
        if current<previous {return Err(HostError::Internal);}
        if current-start>=timeout {return Err(HostError::Timeout);}
        previous=current;core::hint::spin_loop();
    }
    Err(HostError::Timeout)
}

/// HDA 1.0a global reset, retaining the unresolved resource reservation.
pub(crate) fn reset_hda(mmio:&mut impl Configuration, mut now:impl FnMut()->Result<u64>)->Result<()> {
    if mmio.read8(3)? != 1 {return Err(HostError::Unsupported);}
    let control=mmio.read(8,false)?;
    mmio.write(8,false,control&!0x101)?;
    let start=now()?;
    let mut previous=start;
    for _ in 0..20_000_000 {
        let current=now()?;
        if current<previous{return Err(HostError::Internal);}
        previous=current;
        if mmio.read(8,false)?&1==0 && current-start>=100_000 {return Ok(());}
        if current-start>=100_000_000{return Err(HostError::Timeout);}
        core::hint::spin_loop();
    }
    Err(HostError::Timeout)
}

/// Wake a PCI function from D3hot into D0 via its Power Management capability.
pub(crate) fn wake_pm_d0(c: &mut impl Configuration, mut now: impl FnMut() -> Result<u64>) -> Result<()> {
    if c.read(6, true)? & 0x10 == 0 {
        return Ok(());
    }
    let mut next = usize::from(c.read8(0x34)?);
    let mut seen = [false; 256];
    while next != 0 {
        if !(0x40..=0xfc).contains(&next) || next % 4 != 0 || seen[next] {
            return Err(HostError::Invalid);
        }
        seen[next] = true;
        let header = c.read(next, false)?;
        if header & 0xff == 0x01 {
            let pmcsr = c.read(next + 4, true)?;
            if pmcsr & 3 != 0 {
                c.write(next + 4, true, pmcsr & !3)?;
                let _ = c.read(next + 4, true)?;
                let start = now()?;
                while now()?.saturating_sub(start) < 10_000_000 {
                    if c.read(next + 4, true)? & 3 == 0 {
                        break;
                    }
                    core::hint::spin_loop();
                }
            }
            return Ok(());
        }
        next = ((header >> 8) & 0xff) as usize;
    }
    Ok(())
}

/// Put an unclaimed PCI function into D3hot via its Power Management capability
/// after disabling Bus Master / Memory / IO decode. Returns `Ok(true)` if
/// transitioned to D3hot, `Ok(false)` if no PM capability is present.
pub(crate) fn suspend_pm_d3hot(c: &mut impl Configuration) -> Result<bool> {
    if c.read(6, true)? & 0x10 == 0 {
        return Ok(false);
    }
    let mut next = usize::from(c.read8(0x34)?);
    let mut seen = [false; 256];
    while next != 0 {
        if !(0x40..=0xfc).contains(&next) || next % 4 != 0 || seen[next] {
            return Err(HostError::Invalid);
        }
        seen[next] = true;
        let header = c.read(next, false)?;
        if header & 0xff == 0x01 {
            let cmd = c.read(4, true)?;
            if cmd & 7 != 0 {
                c.write(4, true, (cmd & !7) | 0x400)?;
            }
            let pmcsr = c.read(next + 4, true)?;
            if pmcsr & 3 != 3 {
                c.write(next + 4, true, (pmcsr & !3) | 3)?;
                let _ = c.read(next + 4, true)?;
            }
            return Ok(true);
        }
        next = ((header >> 8) & 0xff) as usize;
    }
    Ok(false)
}

/// Intel LPSS DesignWare I2C controller reset & DMA/interrupt quiesce in BAR0.
pub(crate) fn reset_lpss_i2c(
    mmio: &mut impl Configuration,
    mut now: impl FnMut() -> Result<u64>,
) -> Result<()> {
    // Release LPSS host controller & IDMA resets (`LPSS_RESETS` = BAR0 + 0x204).
    mmio.write(0x204, false, 0)?;
    let _ = mmio.read(0x204, false)?;
    let start = now()?;
    while now()?.saturating_sub(start) < 200_000 {
        core::hint::spin_loop();
    }
    mmio.write(0x204, false, 0x7)?;
    let resets = mmio.read(0x204, false)?;
    if resets == u32::MAX || resets & 0x7 != 0x7 {
        return Err(HostError::Unsupported);
    }
    if mmio.read(0xfc, false)? != 0x4457_0140 {
        return Err(HostError::Unsupported);
    }
    // Disable DesignWare I2C core and mask all interrupts before sizing/claim completes.
    mmio.write(0x6c, false, 0)?;
    mmio.write(0x30, false, 0)?;
    let _ = mmio.read(0x40, false)?;
    Ok(())
}

/// Select an aligned, collision-free 64-bit MMIO BAR base inside a root
/// bridge's `_CRS` memory windows for a firmware-unassigned LPSS controller.
pub(crate) fn select_unassigned_mmio_bar(
    windows: &[Window],
    occupied_bases: &[u64],
    bytes: u64,
    mut conflicts: impl FnMut(u64, u64) -> bool,
) -> Option<u64> {
    if bytes < 4096 || !bytes.is_power_of_two() {
        return None;
    }
    const HEADROOM: u64 = 0x4000_0000; // 1 GiB clear of firmware-assigned BAR bases
    const ALIGN_BASE: u64 = 0x0010_0000; // 1 MiB start alignment
    const HAW_CAP: u64 = 1u64 << 42;
    for w in windows {
        if w.kind != ResourceKind::Memory
            || w.translation != 0
            || w.bus_start < 0x1_0000_0000
            || w.length < bytes
        {
            continue;
        }
        let win_end = w.bus_start.checked_add(w.length)?;
        let cap_end = if w.bus_start < HAW_CAP {
            win_end.min(HAW_CAP)
        } else {
            win_end
        };
        if cap_end.saturating_sub(w.bus_start) < bytes {
            continue;
        }
        let highest = occupied_bases
            .iter()
            .copied()
            .filter(|&b| b >= w.bus_start && b < cap_end)
            .max();
        let preferred = match highest {
            Some(max_base) => {
                let raw = max_base.saturating_add(HEADROOM);
                let aligned = raw.saturating_add(ALIGN_BASE - 1) & !(ALIGN_BASE - 1);
                if aligned.checked_add(bytes).is_some_and(|e| e <= cap_end) {
                    aligned
                } else {
                    (w.bus_start.saturating_add(bytes - 1)) & !(bytes - 1)
                }
            }
            None => (w.bus_start.saturating_add(bytes - 1)) & !(bytes - 1),
        };
        for step in 0..256u64 {
            let Some(candidate) = preferred.checked_add(step * bytes) else {
                break;
            };
            let Some(end) = candidate.checked_add(bytes) else {
                break;
            };
            if end > cap_end {
                break;
            }
            if occupied_bases.iter().any(|&b| b >= candidate && b < end) {
                continue;
            }
            if !conflicts(candidate, bytes) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Program an unassigned 64-bit non-prefetchable MMIO BAR0 while PCI decode is
/// off, after verifying the hardware BAR mask matches `expected_bytes`.
pub(crate) fn assign_unassigned_bar0(
    c: &mut impl Configuration,
    bus: u64,
    expected_bytes: u64,
) -> Result<()> {
    if bus == 0
        || expected_bytes < 4096
        || !expected_bytes.is_power_of_two()
        || bus & (expected_bytes - 1) != 0
        || bus.checked_add(expected_bytes).is_none()
    {
        return Err(HostError::Invalid);
    }
    if c.read(4, true)? & 7 != 0 {
        return Err(HostError::Denied);
    }
    let orig_low = c.read(16, false)?;
    let orig_high = c.read(20, false)?;
    if orig_low & 15 != 4 || (orig_low & !15) != 0 || orig_high != 0 {
        return Err(HostError::Denied);
    }
    c.write(16, false, u32::MAX)?;
    c.write(20, false, u32::MAX)?;
    let mask_low = c.read(16, false)?;
    let mask_high = c.read(20, false)?;
    if mask_low & 15 != 4 {
        let _ = checked_write(c, 16, false, orig_low);
        let _ = checked_write(c, 20, false, orig_high);
        return Err(HostError::Invalid);
    }
    let mask = u64::from(mask_low & !15) | (u64::from(mask_high) << 32);
    let bytes = (!mask).checked_add(1).ok_or(HostError::Invalid)?;
    if bytes != expected_bytes {
        let _ = checked_write(c, 16, false, orig_low);
        let _ = checked_write(c, 20, false, orig_high);
        return Err(HostError::Denied);
    }
    checked_write(c, 16, false, (bus as u32 & !15) | 4)?;
    checked_write(c, 20, false, (bus >> 32) as u32)?;
    Ok(())
}

/// Firmware-idle endpoint admission for devices whose functional reset is MMIO.
/// Never clears BME to manufacture an idle proof. Reset engines before enabling DMA.
pub(crate) fn idle_pcie_function(c: &mut impl Configuration) -> Result<()> {
    if c.read(4,true)? & 4 != 0 || c.read(6,true)? & 0x10 == 0 { return Err(HostError::Denied); }
    let mut next = usize::from(c.read8(0x34)?);
    let mut seen = [false;256];
    let mut endpoint = false;
    while next != 0 {
        if !(0x40..=0xfc).contains(&next) || next%4 != 0 || seen[next] { return Err(HostError::Invalid); }
        seen[next] = true;
        let header = c.read(next,false)?;
        if header & 255 == 0x10 {
            if endpoint || next > 0xf4 || (header>>20)&15 > 1 { return Err(HostError::Unsupported); }
            if c.read(next+10,true)? & 0x20 != 0 { return Err(HostError::Denied); }
            endpoint = true;
        }
        next = ((header>>8)&255) as usize;
    }
    if !endpoint { return Err(HostError::Unsupported); }
    Ok(())
}

/// PCIe Base Specification 2.1, section 6.6.2. Native implementation, not a
/// Linux reset helper port. Requires an exclusively owned function and clock.
/// Success proves function reset, not readiness of GPU firmware or engines.
pub(crate) fn function_reset(c: &mut impl Configuration, mut now_ns: impl FnMut() -> Result<u64>) -> Result<()> {
    if c.read(6, true)? & 0x10 == 0 { return Err(HostError::Unsupported); }
    let mut next = usize::from(c.read8(0x34)?);
    let mut seen = [false; 256];
    let mut pcie = None;
    while next != 0 {
        if !(0x40..=0xfc).contains(&next) || next % 4 != 0 || seen[next] { return Err(HostError::Invalid); }
        seen[next] = true;
        let header = c.read(next, false)?;
        if header & 255 == 0x10 {
            // Endpoint, legacy endpoint or root-complex integrated endpoint
            // (the qualified Intel iGPU). Bridges and event collectors are not
            // function-reset endpoints for this owner.
            if next > 0xf4 || !matches!((header >> 20) & 15,0|1|9) || pcie.replace(next).is_some() {
                return Err(HostError::Unsupported);
            }
        }
        next = ((header >> 8) & 255) as usize;
    }
    let cap = pcie.ok_or(HostError::Unsupported)?;
    if c.read(cap + 4, false)? & (1 << 28) == 0 { return Err(HostError::Unsupported); }
    let identity = c.read(0, false)?;
    let pcie_ver = c.read(cap + 2, true)? & 0xf;
    let control = c.read(cap + 8, true)?;
    let link_control = if ((c.read(cap, false)? >> 20) & 0xf) <= 1 && cap + 0x10 <= 0xfc {
        Some(c.read(cap + 0x10, true)?)
    } else {
        None
    };
    let control2 = if pcie_ver >= 2 && cap + 0x28 <= 0xfc { Some(c.read(cap + 0x28, true)?) } else { None };
    // Preserve PCIe Extended Capability 0x1e (L1 PM Substates: L1SubCtl1/2)
    // across FLR so endpoints such as NVMe retain ASPM L1.1/L1.2 for PC10.
    let l1ss = find_pcie_ext_cap(c, 0x001e)?.and_then(|off| {
        if off <= 0xff0 {
            let ctl1 = c.read(off + 0x08, false).ok()?;
            let ctl2 = c.read(off + 0x0c, false).ok()?;
            Some((off, ctl1, ctl2))
        } else {
            None
        }
    });
    if identity & 0xffff == 0xffff || control & 0x8000 != 0 { return Err(HostError::Denied); }
    // Containment first: clearing BME alone is deliberately NOT completion.
    let command = c.read(4, true)?;
    checked_write(c, 4, true, command & !7)?;
    let start = now_ns()?;
    let mut previous = start;
    let mut drained = false;
    for _ in 0..20_000_000 {
        if c.read(cap + 10, true)? & 0x20 == 0 { drained = true; break; }
        let now = now_ns()?;
        if now < previous { return Err(HostError::Internal); }
        previous = now;
        if now - start >= 100_000_000 { break; }
        core::hint::spin_loop();
    }
    if !drained { return Err(HostError::Timeout); }
    c.write(cap + 8, true, control | 0x8000)?;
    // No configuration reads during the mandatory 100 ms FLR interval.
    let start = now_ns()?;
    previous = start;
    let mut elapsed = false;
    for _ in 0..20_000_000 {
        let now = now_ns()?;
        if now < previous { return Err(HostError::Internal); }
        previous = now;
        if now - start >= 100_000_000 { elapsed = true; break; }
        core::hint::spin_loop();
    }
    if !elapsed { return Err(HostError::Timeout); }
    if c.read(0, false)? != identity || c.read(4, true)? & 7 != 0
        || c.read(cap + 8, true)? & 0x8000 != 0 || c.read(cap + 10, true)? & 0x20 != 0 {
        return Err(HostError::Denied);
    }
    // Restore non-zero PCIe DevCtl, LnkCtl (ASPM L0s/L1, Clock PM), DevCtl2 (LTR, CTO, ExtTag),
    // and L1 PM Substates (L1SubCtl1/L1SubCtl2) preserved across FLR.
    if (control & !0x8000) != 0 {
        c.write(cap + 8, true, control & !0x8000)?;
    }
    if let Some(lnk) = link_control.filter(|&v| (v & !(1 << 5)) != 0) {
        // Mask out write-only Retrain Link bit (bit 5).
        c.write(cap + 0x10, true, lnk & !(1 << 5))?;
    }
    if let Some(ctl2) = control2.filter(|&v| v != 0) {
        c.write(cap + 0x28, true, ctl2)?;
    }
    if let Some((off, ctl1, ctl2)) = l1ss.filter(|&(_, c1, c2)| c1 != 0 || c2 != 0) {
        // Program L1SubCtl2 (T_POWER_ON) before enabling L1.1/L1.2 in L1SubCtl1.
        c.write(off + 0x0c, false, ctl2)?;
        c.write(off + 0x08, false, ctl1)?;
    }
    Ok(())
}

/// Walk the bounded PCIe extended capability list (0x100..=0xffc) for `cap_id`.
pub(crate) fn find_pcie_ext_cap(c: &mut impl Configuration, cap_id: u16) -> Result<Option<usize>> {
    let mut offset = 0x100usize;
    let mut seen = [false; 1024];
    for _ in 0..960 {
        if !(0x100..=0xffc).contains(&offset) || offset % 4 != 0 || seen[offset / 4] {
            return Ok(None);
        }
        seen[offset / 4] = true;
        let header = match c.read(offset, false) {
            Ok(h) => h,
            Err(_) => return Ok(None),
        };
        if header == 0 || header == u32::MAX {
            return Ok(None);
        }
        if (header & 0xffff) as u16 == cap_id {
            return Ok(Some(offset));
        }
        offset = (header >> 20) as usize;
        if offset == 0 {
            return Ok(None);
        }
    }
    Ok(None)
}

/// Restore the exact BAR assignment captured under exclusive config ownership.
pub(crate) fn restore_reset_bars(c:&mut impl Configuration, bars:&[u32;6]) -> Result<()> {
    if c.read(4,true)? & 7 != 0 { return Err(HostError::Denied); }
    for (index, &saved) in bars.iter().enumerate() {
        let offset=0x10 + index*4;
        if c.read(offset,false)? != saved { checked_write(c,offset,false,saved)?; }
    }
    Ok(())
}

/// The parent is exclusively configuration-owned before these windows are read.
pub(crate) fn bridge_covers(c: &mut impl Configuration, bar: SizedBar, prefetch: bool) -> Result<()> {
    if c.read(4, true)? & 2 == 0 { return Err(HostError::Denied); }
    let field = c.read(if prefetch { 0x24 } else { 0x20 }, false)?;
    let mut base = u64::from(field & 0xfff0) << 16;
    let mut limit = u64::from(field & 0xfff0_0000) | 0xfffff;
    if prefetch {
        if field & 15 != (field >> 16) & 15 || field & 15 > 1 { return Err(HostError::Invalid); }
        if field & 15 == 1 {
            base |= u64::from(c.read(0x28, false)?) << 32;
            limit |= u64::from(c.read(0x2c, false)?) << 32;
        }
    } else if field & 0x000f_000f != 0 { return Err(HostError::Invalid); }
    let end = bar.bus.checked_add(bar.bytes).filter(|_| bar.bytes != 0).ok_or(HostError::Invalid)?;
    if base > limit || bar.bus < base || end - 1 > limit { return Err(HostError::Denied); }
    Ok(())
}
pub(crate) fn translate(bar: SizedBar, windows: impl Iterator<Item = Window>) -> Result<u64> {
    let mut found = None;
    for w in windows.filter(|w| w.kind == ResourceKind::Memory) {
        let end = bar.bus.checked_add(bar.bytes).ok_or(HostError::Invalid)?;
        let window_end = w
            .bus_start
            .checked_add(w.length)
            .ok_or(HostError::Invalid)?;
        if bar.bus < window_end && w.bus_start < end {
            let cpu = w
                .translate(bar.bus, bar.bytes)
                .map_err(|_| HostError::Denied)?;
            if found.replace(cpu).is_some() {
                return Err(HostError::Denied);
            }
        }
    }
    found.ok_or(HostError::Denied)
}
pub(crate) fn bounds(length: u64, offset: usize, bytes: usize) -> Result<()> {
    if !matches!(bytes, 1 | 2 | 4 | 8)
        || offset % bytes != 0
        || (offset as u64)
            .checked_add(bytes as u64)
            .is_none_or(|end| end > length)
    {
        return Err(HostError::Invalid);
    }
    Ok(())
}

/// Polling-only enable transaction. Caller authenticates Domain and claim,
/// checks DMA translation state, and quarantines on every mutation failure.
pub(crate) fn admit_bus_master(c: &mut impl Configuration) -> Result<()> {
    let command = c.read(4, true)?;
    if command & 7 != 2 { return Err(HostError::Denied); }
    if c.read(6, true)? & 0x10 != 0 {
        let mut next = (c.read(0x34, false)? & 255) as usize;
        let mut seen = [false; 256];
        while next != 0 {
            if !(0x40..=0xfc).contains(&next) || next % 4 != 0 || seen[next] {
                return Err(HostError::Invalid);
            }
            seen[next] = true;
            let header = c.read(next, false)?;
            let kind = header & 255;
            let control = header >> 16;
            if (kind == 5 && control & 1 != 0)
                || (kind == 0x11 && control & 0x8000 != 0) { return Err(HostError::Denied); }
            next = ((header >> 8) & 255) as usize;
        }
    }
    // BME and INTx Disable, retaining memory decode. No numeric config API.
    let requested = command | 0x404;
    c.write(4, true, requested)?;
    let observed = c.read(4, true)?;
    if (observed ^ requested) & !0x400 != 0 || !master_interrupts_contained(c, observed)? {
        return Err(HostError::Mapping);
    }
    Ok(())
}

#[cfg(not(test))]
pub use native::{Bar, Device, claim_diagnosed};
#[cfg(not(test))]
pub(crate) use native::{ProtocolReset, WcBar, RetainedBar};
#[cfg(not(test))]
pub(crate) use native::{claim_handoff,claim_xhci,claim_nvme,claim_hda,claim_lpss_i2c};
#[cfg(not(test))]
pub(crate) use native::claim_intel_gpu;
#[cfg(not(test))]
pub(crate) use native::{claim_nvidia, claim_nvidia_audio};
#[cfg(not(test))]
mod native {
    use super::*;
    use crate::{acpi_host::{BootstrapHost, FunctionToken}, pci_guest::Inventory};
    use aluminos_acpi::{host::MemoryWidth, pci::PciRoot};
    use core::marker::PhantomData;
    /// Reset before sizing resources: BAR0 protocol reset or PCIe FLR.
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(crate) enum ProtocolReset { Xhci, Nvme, Hda, LpssI2c, PcieFlr }

    /// Affine bootstrap-thread capability; dropping it never returns the function
    /// to firmware. No public constructor, numeric token, pointer or Clone.
    pub struct Device<'h> {
        host: &'h BootstrapHost,
        id: FunctionToken,
        root: PciRoot,
        address: aluminos_pci::Address,
        pub(crate) parent_address: Option<aluminos_pci::Address>,
        _cpu: PhantomData<*mut ()>,
    }

    pub fn claim_nvidia<'h>(host: &'h BootstrapHost, root: &PciRoot, inventory: &Inventory<'h>,
        proof: &crate::boot_launch::VerifiedNvidiaHandoff, stage: &mut ClaimStage) -> Result<Device<'h>> {
        if !inventory.belongs_to(host) { return Err(HostError::Denied); }
        let n = crate::nvidia_probe::discover(inventory.functions()).map_err(|_|HostError::Denied)?;
        let parent = inventory.functions().iter().find(|f| f.address.bus == 0 && f.address.device() == 2
            && f.address.function() == 0 && f.address.segment == 0).ok_or(HostError::Denied)?;
        let id = host.claim_nvidia_function(root, &n.gpu, parent, proof, stage)?;
        Ok(Device { host, id, root: *root, address: n.gpu.address, parent_address: Some(parent.address), _cpu: PhantomData })
    }

    pub fn claim_nvidia_audio<'h>(gpu: &Device<'h>, inventory: &Inventory<'h>,
        stage: &mut ClaimStage) -> Result<Device<'h>> {
        if !inventory.belongs_to(gpu.host) { return Err(HostError::Denied); }
        let n = crate::nvidia_probe::discover(inventory.functions()).map_err(|_|HostError::Denied)?;
        if gpu.address != n.gpu.address { return Err(HostError::Denied); }
        let parent = inventory.functions().iter().find(|f| f.address.bus == 0 && f.address.device() == 2
            && f.address.function() == 0 && f.address.segment == 0).ok_or(HostError::Denied)?;
        let id = gpu.host.claim_nvidia_audio(&gpu.root, &n.audio, parent, &gpu.id, stage)?;
        Ok(Device { host: gpu.host, id, root: gpu.root, address: n.audio.address, parent_address: Some(parent.address), _cpu: PhantomData })
    }
    pub(crate) fn claim_xhci<'h>(host:&'h BootstrapHost,root:&PciRoot,inventory:&Inventory<'h>,index:usize,proof:&crate::boot_launch::VerifiedUsbHandoff,stage:&mut ClaimStage)->Result<Device<'h>> {
        if !inventory.belongs_to(host) {return Err(HostError::Denied);}
        let function=inventory.functions().get(index).ok_or(HostError::Invalid)?;
        let id=host.claim_xhci_function(root,function,proof,stage)?;
        Ok(Device{host,id,root:*root,address:function.address,parent_address:None,_cpu:PhantomData})
    }
    pub(crate) fn claim_hda<'h>(host:&'h BootstrapHost,root:&PciRoot,inventory:&Inventory<'h>,index:usize,stage:&mut ClaimStage)->Result<Device<'h>> {
        if !inventory.belongs_to(host) {return Err(HostError::Denied);}
        let function=inventory.functions().get(index).ok_or(HostError::Invalid)?;
        let id=host.claim_hda_function(root,function,stage)?;
        Ok(Device{host,id,root:*root,address:function.address,parent_address:None,_cpu:PhantomData})
    }
    pub(crate) fn claim_lpss_i2c<'h>(host:&'h BootstrapHost,root:&PciRoot,inventory:&Inventory<'h>,index:usize,stage:&mut ClaimStage)->Result<Device<'h>> {
        if !inventory.belongs_to(host) {return Err(HostError::Denied);}
        let function=inventory.functions().get(index).ok_or(HostError::Invalid)?;
        let id=host.claim_lpss_i2c_function(root,function,inventory.functions(),stage)?;
        Ok(Device{host,id,root:*root,address:function.address,parent_address:None,_cpu:PhantomData})
    }
    pub(crate) fn claim_nvme<'h>(host:&'h BootstrapHost,root:&PciRoot,inventory:&Inventory<'h>,index:usize,parent:Option<&aluminos_pci::Function>,stage:&mut ClaimStage)->Result<Device<'h>> {
        if !inventory.belongs_to(host) {return Err(HostError::Denied);}
        let function=inventory.functions().get(index).ok_or(HostError::Invalid)?;
        let id=host.claim_nvme_function(root,function,parent,stage)?;
        Ok(Device{host,id,root:*root,address:function.address,parent_address:parent.map(|p| p.address),_cpu:PhantomData})
    }
    pub(crate) fn claim_intel_gpu<'h>(host: &'h BootstrapHost, root: &PciRoot,
        inventory: &Inventory<'h>, proof: &crate::boot_launch::VerifiedIntelGpu,
        stage: &mut ClaimStage) -> Result<Device<'h>> {
        if !inventory.belongs_to(host) { return Err(HostError::Denied); }
        let function=crate::intel_gpu::discover(inventory.functions()).ok_or(HostError::Denied)?;
        let id=host.claim_intel_gpu_function(root,&function,proof,stage)?;
        Ok(Device {host,id,root:*root,address:function.address,parent_address:None,_cpu:PhantomData})
    }
    /// Same claim transaction, with its last attempted stage on error.
    pub fn claim_diagnosed<'h>(
        host: &'h BootstrapHost,
        root: &PciRoot,
        inventory: &Inventory<'h>,
        index: usize,
        stage: &mut ClaimStage,
    ) -> Result<Device<'h>> {
        claim_inner(host, root, inventory, index, None, stage)
    }
    pub(crate) fn claim_handoff<'h>(
        host: &'h BootstrapHost, root: &PciRoot, inventory: &Inventory<'h>, index: usize,
        proof: crate::input_handoff::FirmwareHandoff<'_>, stage: &mut ClaimStage,
    ) -> Result<Device<'h>> {
        claim_inner(host, root, inventory, index, Some(proof), stage)
    }
    fn claim_inner<'h>(
        host: &'h BootstrapHost, root: &PciRoot, inventory: &Inventory<'h>, index: usize,
        proof: Option<crate::input_handoff::FirmwareHandoff<'_>>, stage: &mut ClaimStage,
    ) -> Result<Device<'h>> {
        *stage = ClaimStage::Inventory;
        if !inventory.belongs_to(host) {
            return Err(HostError::Denied);
        }
        let function = inventory.functions().get(index).ok_or(HostError::Invalid)?;
        let id = host.claim_function(root, function, proof, stage)?;
        Ok(Device {
            host,
            id,
            root: *root,
            address: function.address,
            parent_address: None,
            _cpu: PhantomData,
        })
    }
    impl Device<'static> {
        pub(crate) fn runtime_candidate(&self)
            -> Result<alloc::sync::Arc<crate::acpi_host::RuntimeDevice>> {
            self.host.device_runtime(&self.id)
        }
    }
    impl Device<'_> {
        pub(crate) fn suspend_d3hot(&self) -> Result<bool> {
            self.host.device_suspend_d3hot(&self.id)
        }
        pub(crate) fn prepare_msix(&self) -> Result<MsixLayout> { self.host.device_prepare_msix(&self.id) }
        pub(crate) fn activate_msix(&self, layout: &MsixLayout) -> Result<()> { self.host.device_activate_msix(&self.id, layout) }
        pub(crate) fn enable_service_msi(&self, message: aluminos_platform::MsiMessage) -> Result<()> {
            self.host.device_enable_service_msi(&self.id, message)
        }
        pub(crate) fn enable_msi(&self,domain:&crate::dma::Domain<'_, '_>)->Result<MsiRoute> {
            if !domain.belongs_to(self) || !domain.direct_msi || self.address.segment!=0 {
                return Err(HostError::Denied);
            }
            self.host.device_enable_msi(&self.id)
        }
        pub(crate) fn disable_msi(&self,route:MsiRoute)->Result<()> {
            self.host.device_disable_msi(&self.id,&route)
        }
        pub fn root(&self) -> &PciRoot {
            &self.root
        }
        pub fn address(&self) -> aluminos_pci::Address {
            self.address
        }
        pub(crate) fn belongs_to(&self, host: &BootstrapHost) -> bool {
            core::ptr::eq(self.host, host)
        }
        pub(crate) fn enable_bus_master(&self, domain: &crate::dma::Domain<'_, '_>) -> Result<()> {
            if !domain.belongs_to(self) { return Err(HostError::Denied); }
            self.host.device_enable_bus_master(&self.id)
        }

        pub(crate) fn nvidia_reset(&self)->Result<()> {self.host.device_nvidia_reset(&self.id)}
        pub fn dma_preflight(&self) -> Result<()> {
            self.host.device_dma_preflight(&self.id)
        }
        pub fn config_read(&self, offset: usize, width: aluminos_acpi::host::Width) -> Result<u32> {
            self.host.device_config_read(&self.id, offset, width)
        }

        /// Enable memory decode only, after every BAR is validated and reserved.
        /// This cannot enable bus mastering or grant DMA/interrupt authority.
        pub fn enable_memory(&self) -> Result<()> {
            self.host.device_enable_memory(&self.id)
        }
        /// Map and borrow a bounded BAR-relative window. All earlier handles
        /// for this BAR must have been dropped; unrelated BARs remain reserved.
        pub fn bar_window(&self, index:u8, offset:u64, length:u64) -> Result<Bar<'_>> {
            self.host.device_bar_window(&self.id,index,offset,length)?;
            Ok(Bar {host:self.host,id:&self.id,index,offset,length,release:true,_borrow:PhantomData})
        }
        /// Stable WC virtual mapping of an exclusively borrowed prefetchable
        /// PCI memory aperture. This does not create device-side translations.
        pub(crate) fn wc_window(&self,index:u8,offset:u64,length:u64)->Result<WcBar<'_>> {
            let (lease,pointer)=self.host.device_wc_window(&self.id,index,offset,length)?;
            Ok(WcBar {host:self.host,id:&self.id,index,lease,pointer,length})
        }
        pub(crate) fn bar_bytes(&self,index:u8)->Result<u64> {self.host.device_bar_bytes(&self.id,index)}
        pub fn bar(&self, index: u8) -> Result<Bar<'_>> {
            let length = self.host.device_bar_length(&self.id, index)?;
            Ok(Bar {
                host: self.host,
                id: &self.id,
                index,
                offset: 0,
                length,
                release: true,
                _borrow: PhantomData,
            })
        }
    }
    /// Retains a CPU mapping, not GPU allocation ownership. Drivers must keep
    /// GPU translations/backing stable throughout every access, and drain WC
    /// writes before publishing work. No Rust references to device memory.
    pub(crate) struct WcBar<'d> {
        host:&'d BootstrapHost,
        id:&'d FunctionToken,
        index:u8,
        lease:core::num::NonZeroUsize,
        pointer:usize,
        length:u64,
    }
    impl WcBar<'_> {
        pub(crate) fn address(&self,offset:u64,bytes:u64)->Result<usize> {
            if bytes==0 || offset.checked_add(bytes).is_none_or(|end|end>self.length) {return Err(HostError::Invalid);}
            self.pointer.checked_add(usize::try_from(offset).map_err(|_|HostError::Invalid)?).ok_or(HostError::Invalid)
        }
    }
    impl Drop for WcBar<'_> {
        fn drop(&mut self) {self.host.device_release_wc(self.id,self.index,self.lease);}
    }
    /// Bounded MMIO: Host admits one live top-level handle per disjoint BAR.
    /// Shared Device borrow permits a DMA Domain to retain authentic identity;
    /// each subregion exclusively borrows its parent MMIO handle.
    /// No raw-address escape. Register semantics remain the driver's obligation.
    pub struct Bar<'d> {
        host: &'d BootstrapHost,
        id: &'d FunctionToken,
        index: u8,
        offset: u64,
        length: u64,
        release: bool,
        _borrow: PhantomData<&'d mut Device<'d>>,
    }
    impl Drop for Bar<'_> {
        fn drop(&mut self) {
            if self.release {
                self.host.device_release_bar(self.id, self.index);
            }
        }
    }
    /// MMIO for a controller whose exclusive driver moves between CPUs.
    /// Keeping the original borrow pins the mapping until bootstrap teardown.
    pub(crate) struct RetainedBar<'d> { lease: Bar<'d>, base: usize }
    impl<'d> Bar<'d> {
        /// # Safety
        /// The controller owner must exclude reset, decode changes and BAR
        /// remapping through the last access, and drop this borrow on CPU0.
        pub(crate) unsafe fn into_retained(self) -> Result<RetainedBar<'d>> {
            let base=self.host.retained_bar_base(self.id,self.index,self.offset,self.length)?;
            Ok(RetainedBar {lease:self,base})
        }
    }
    impl RetainedBar<'_> {
        pub(crate) fn access(&mut self, offset:usize, w:MemoryWidth, value:Option<u64>)->Result<u64> {
            let bytes=match w {MemoryWidth::U8=>1,MemoryWidth::U16=>2,MemoryWidth::U32=>4,MemoryWidth::U64=>8};
            bounds(self.lease.length,offset,bytes)?;
            let address=self.base.checked_add(offset).ok_or(HostError::Invalid)?;
            if address%bytes!=0 {return Err(HostError::Invalid);}
            let pointer=address as *mut u8;
            // SAFETY: the retained exclusive mapping contains the aligned access.
            unsafe {match value {
                Some(v)=>{crate::acpi_host::write_mmio(pointer,w,v);Ok(0)}
                None=>Ok(crate::acpi_host::read_mmio(pointer,w)),
            }}
        }
    }
    impl Bar<'_> {
        pub fn len(&self) -> u64 {
            self.length
        }
        pub fn subregion(&mut self, offset: u64, length: u64) -> Result<Bar<'_>> {
            if length == 0
                || offset
                    .checked_add(length)
                    .is_none_or(|end| end > self.length)
            {
                return Err(HostError::Invalid);
            }
            Ok(Bar {
                host: self.host,
                id: self.id,
                index: self.index,
                offset: self.offset.checked_add(offset).ok_or(HostError::Invalid)?,
                length,
                release: false,
                _borrow: PhantomData,
            })
        }
        fn access(&mut self, offset: usize, width: MemoryWidth, write: Option<u64>) -> Result<u64> {
            let bytes = match width {
                MemoryWidth::U8 => 1,
                MemoryWidth::U16 => 2,
                MemoryWidth::U32 => 4,
                MemoryWidth::U64 => 8,
            };
            bounds(self.length, offset, bytes)?;
            let offset = self
                .offset
                .checked_add(offset as u64)
                .ok_or(HostError::Invalid)?;
            self.host
                .device_access(self.id, self.index, offset, width, write)
        }
        pub fn read8(&mut self, o: usize) -> Result<u8> {
            self.access(o, MemoryWidth::U8, None).map(|v| v as u8)
        }
        pub fn read16(&mut self, o: usize) -> Result<u16> {
            self.access(o, MemoryWidth::U16, None).map(|v| v as u16)
        }
        pub fn read32(&mut self, o: usize) -> Result<u32> {
            self.access(o, MemoryWidth::U32, None).map(|v| v as u32)
        }
        pub fn read64(&mut self, o: usize) -> Result<u64> {
            self.access(o, MemoryWidth::U64, None)
        }
        pub fn write8(&mut self, o: usize, v: u8) -> Result<()> {
            self.access(o, MemoryWidth::U8, Some(v as u64)).map(|_| ())
        }
        pub fn write16(&mut self, o: usize, v: u16) -> Result<()> {
            self.access(o, MemoryWidth::U16, Some(v as u64)).map(|_| ())
        }
        pub fn write32(&mut self, o: usize, v: u32) -> Result<()> {
            self.access(o, MemoryWidth::U32, Some(v as u64)).map(|_| ())
        }
        pub fn write64(&mut self, o: usize, v: u64) -> Result<()> {
            self.access(o, MemoryWidth::U64, Some(v)).map(|_| ())
        }
    }
}

/// Walk the bounded extended list by links, not by address order. Real devices
/// may link backwards; visited offsets distinguish that from a malformed cycle.
pub(crate) fn translation_off(c: &mut impl Configuration) -> Result<()> {
    if active_translation(c)?.is_some() { Err(HostError::Denied) } else { Ok(()) }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct ActiveTranslation { pub offset:usize, pub capability:u16, pub control:u32 }

/// Return the exact enabled control for diagnostics; never disable translation
/// or treat an unparseable capability chain as proof of DMA isolation.
pub(crate) fn active_translation(c: &mut impl Configuration) -> Result<Option<ActiveTranslation>> {
    let mut offset=0x100;
    let mut seen=[false;1024];
    for _ in 0..960 {
        if !(0x100..=0xffc).contains(&offset) || offset % 4 != 0 || seen[offset/4] {
            return Err(HostError::Invalid);
        }
        seen[offset/4]=true;
        let h=c.read(offset,false)?;
        if h==0 || h==u32::MAX {return Ok(None);}
        let mask=match h & 0xffff {
            0x0f=>1<<31,
            0x13=>1,
            0x1b=>1<<16,
            _=>0,
        };
        if mask!=0 {
            if offset>0xff8 {return Err(HostError::Invalid);}
            let control=c.read(offset+4,false)?;
            if control&mask!=0 {return Ok(Some(ActiveTranslation {offset,capability:h as u16,control}));}
        }
        offset=(h>>20) as usize;
        if offset==0 {return Ok(None);}
    }
    Err(HostError::Unsupported)
}

#[cfg(test)]
mod lpss_bar_tests {
    use super::*;

    struct FakeConfig {
        command: u16,
        bar0: u32,
        bar1: u32,
        mask0: u32,
        mask1: u32,
    }
    impl Configuration for FakeConfig {
        fn read(&mut self, offset: usize, short: bool) -> Result<u32> {
            match (offset, short) {
                (4, true) => Ok(u32::from(self.command)),
                (16, false) => Ok(self.bar0),
                (20, false) => Ok(self.bar1),
                _ => Err(HostError::Invalid),
            }
        }
        fn write(&mut self, offset: usize, short: bool, value: u32) -> Result<()> {
            match (offset, short) {
                (16, false) => {
                    self.bar0 = if value == u32::MAX { self.mask0 } else { (value & self.mask0) | 4 };
                    Ok(())
                }
                (20, false) => {
                    self.bar1 = if value == u32::MAX { self.mask1 } else { value & self.mask1 };
                    Ok(())
                }
                _ => Err(HostError::Invalid),
            }
        }
    }

    #[test]
    fn select_unassigned_mmio_bar_avoids_firmware_bars_and_conflicts() {
        let windows = [
            Window { kind: ResourceKind::Memory, bus_start: 0x8080_0000, length: 0x5f80_0000, translation: 0 },
            Window { kind: ResourceKind::Memory, bus_start: 0x80_0000_0000, length: 0x380_0000_0000, translation: 0 },
        ];
        let occupied = [0x80_0000_0000, 0x80_7000_0000, 0x80_7137_7000];
        let first = select_unassigned_mmio_bar(&windows, &occupied, 4096, |_, _| false).unwrap();
        assert!(first >= 0x80_b100_0000 && first < (1u64 << 42));
        assert_eq!(first & 0xfff, 0);
        let second = select_unassigned_mmio_bar(&windows, &occupied, 4096, |addr, _| addr == first).unwrap();
        assert_eq!(second, first + 4096);
    }

    #[test]
    fn assign_unassigned_bar0_programs_64bit_4k_bar_only_when_idle() {
        let mut cfg = FakeConfig { command: 0, bar0: 4, bar1: 0, mask0: 0xffff_f004, mask1: 0xffff_ffff };
        assign_unassigned_bar0(&mut cfg, 0x80_b200_3000, 4096).unwrap();
        assert_eq!(cfg.bar0, 0xb200_3004);
        assert_eq!(cfg.bar1, 0x80);
        // Reject when decode is enabled or BAR is already assigned.
        cfg.command = 2;
        assert_eq!(assign_unassigned_bar0(&mut cfg, 0x80_b200_4000, 4096), Err(HostError::Denied));
        cfg.command = 0;
        assert_eq!(assign_unassigned_bar0(&mut cfg, 0x80_b200_4000, 4096), Err(HostError::Denied));
    }

    #[test]
    fn suspend_pm_d3hot_disables_decode_and_sets_d3hot_in_pmcsr() {
        struct PmConfig {
            regs: [u8; 256],
        }
        impl Configuration for PmConfig {
            fn read(&mut self, offset: usize, short: bool) -> Result<u32> {
                if short {
                    Ok(u32::from(u16::from_le_bytes([self.regs[offset], self.regs[offset + 1]])))
                } else {
                    Ok(u32::from_le_bytes([
                        self.regs[offset],
                        self.regs[offset + 1],
                        self.regs[offset + 2],
                        self.regs[offset + 3],
                    ]))
                }
            }
            fn read8(&mut self, offset: usize) -> Result<u8> {
                Ok(self.regs[offset])
            }
            fn write(&mut self, offset: usize, short: bool, value: u32) -> Result<()> {
                if short {
                    let bytes = (value as u16).to_le_bytes();
                    self.regs[offset] = bytes[0];
                    self.regs[offset + 1] = bytes[1];
                } else {
                    let bytes = value.to_le_bytes();
                    self.regs[offset..offset + 4].copy_from_slice(&bytes);
                }
                Ok(())
            }
        }
        let mut cfg = PmConfig { regs: [0u8; 256] };
        cfg.write(4, true, 0x0007).unwrap(); // IO + MEM + BME active
        cfg.write(6, true, 0x0010).unwrap(); // Capabilities list present
        cfg.regs[0x34] = 0x50;
        // First cap at 0x50: vendor-specific (0x09) -> next 0x80
        cfg.write(0x50, false, 0x0000_8009).unwrap();
        // Second cap at 0x80: Power Management (0x01) -> next 0x00, PMCSR=0x0008 (NoSoftReset, D0)
        cfg.write(0x80, false, 0x0003_0001).unwrap();
        cfg.write(0x84, true, 0x0008).unwrap();

        assert_eq!(suspend_pm_d3hot(&mut cfg), Ok(true));
        assert_eq!(cfg.read(4, true).unwrap(), 0x0400); // BME/MEM/IO cleared, INTx disabled
        assert_eq!(cfg.read(0x84, true).unwrap(), 0x000b); // NoSoftReset preserved, state = D3hot (3)

        // Device without capabilities list returns Ok(false) untouched.
        let mut no_cap = PmConfig { regs: [0u8; 256] };
        assert_eq!(suspend_pm_d3hot(&mut no_cap), Ok(false));
    }

    #[test]
    fn function_reset_preserves_pcie_l1_pm_substates() {
        struct FlrConfig {
            regs: [u8; 4096],
        }
        impl Configuration for FlrConfig {
            fn read(&mut self, offset: usize, short: bool) -> Result<u32> {
                if short {
                    Ok(u32::from(u16::from_le_bytes([self.regs[offset], self.regs[offset + 1]])))
                } else {
                    Ok(u32::from_le_bytes([
                        self.regs[offset],
                        self.regs[offset + 1],
                        self.regs[offset + 2],
                        self.regs[offset + 3],
                    ]))
                }
            }
            fn read8(&mut self, offset: usize) -> Result<u8> {
                Ok(self.regs[offset])
            }
            fn write(&mut self, offset: usize, short: bool, value: u32) -> Result<()> {
                if short {
                    let bytes = (value as u16).to_le_bytes();
                    self.regs[offset] = bytes[0];
                    self.regs[offset + 1] = bytes[1];
                } else {
                    let bytes = value.to_le_bytes();
                    self.regs[offset..offset + 4].copy_from_slice(&bytes);
                }
                // Emulate hardware FLR clearing DevCtl, LnkCtl, DevCtl2, and L1SubCtl1/2.
                if offset == 0x70 + 8 && (value & 0x8000) != 0 {
                    self.regs[0x78..0x7a].copy_from_slice(&0u16.to_le_bytes());
                    self.regs[0x80..0x82].copy_from_slice(&0u16.to_le_bytes());
                    self.regs[0x98..0x9a].copy_from_slice(&0u16.to_le_bytes());
                    self.regs[0x208..0x20c].copy_from_slice(&0u32.to_le_bytes());
                    self.regs[0x20c..0x210].copy_from_slice(&0u32.to_le_bytes());
                }
                Ok(())
            }
        }
        let mut cfg = FlrConfig { regs: [0u8; 4096] };
        cfg.write(0, false, 0x5428_1344).unwrap(); // Micron NVMe vendor/device
        cfg.write(4, true, 0x0007).unwrap();
        cfg.write(6, true, 0x0010).unwrap();
        cfg.regs[0x34] = 0x70;
        // PCIe capability (0x10) at 0x70, version 2, endpoint type 0
        cfg.write(0x70, false, 0x0002_0010).unwrap();
        cfg.write(0x74, false, 1 << 28).unwrap(); // FLR capable
        cfg.write(0x78, true, 0x0010).unwrap(); // DevCtl
        cfg.write(0x80, true, 0x0142).unwrap(); // LnkCtl: ASPM L1 + ClockPM + CommClk
        cfg.write(0x98, true, 0x0400).unwrap(); // DevCtl2: LTR enable
        // Extended cap 0x100: dummy cap 0x0001 -> next 0x200
        cfg.write(0x100, false, (0x200 << 20) | 0x0001).unwrap();
        // Extended cap 0x200: L1 PM Substates (0x001e) -> next 0
        cfg.write(0x200, false, 0x0001_001e).unwrap();
        cfg.write(0x208, false, 0x0000_000f).unwrap(); // L1SubCtl1: PCI-PM L1.1/1.2 + ASPM L1.1/1.2
        cfg.write(0x20c, false, 0x0000_0028).unwrap(); // L1SubCtl2: T_POWER_ON

        let mut clock = 0u64;
        function_reset(&mut cfg, || {
            clock += 60_000_000;
            Ok(clock)
        })
        .unwrap();

        assert_eq!(cfg.read(0x80, true).unwrap(), 0x0142);
        assert_eq!(cfg.read(0x98, true).unwrap(), 0x0400);
        assert_eq!(cfg.read(0x208, false).unwrap(), 0x0000_000f);
        assert_eq!(cfg.read(0x20c, false).unwrap(), 0x0000_0028);
    }
}
