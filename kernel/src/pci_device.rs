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
    UsbWindow, UsbReset, NvmeWindow, NvmeReset, DmaOff, BusMasterEnabled, QuarantineWindows, InputReset, BlockReset, SoundReset, NetworkReset, GpuReset, BusMasterClear, BarSizing, BarTranslation,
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
    let control2 = if pcie_ver >= 2 && cap + 0x28 <= 0xfc { Some(c.read(cap + 0x28, true)?) } else { None };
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
    // Restore PCIe DevCtl and DevCtl2 (LTR, CTO, ExtTag, Relaxed Ordering) preserved across FLR.
    c.write(cap + 8, true, control & !0x8000)?;
    if let Some(ctl2) = control2 {
        c.write(cap + 0x28, true, ctl2)?;
    }
    Ok(())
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
pub(crate) use native::{claim_handoff,claim_xhci,claim_nvme,claim_hda};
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
    pub(crate) enum ProtocolReset { Xhci, Nvme, Hda, PcieFlr }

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
