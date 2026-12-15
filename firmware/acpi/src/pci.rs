//! Namespace-derived PCI root descriptions. These are evidence, not DMA or MMIO leases.
use crate::{Acpi, Error, host};
use core::sync::atomic::{AtomicBool, Ordering};
static STARTED: AtomicBool = AtomicBool::new(false);
pub(crate) static ACTIVE: AtomicBool = AtomicBool::new(false);
pub const CRS_WINDOWS: usize = 32;
const WINDOWS: usize = 16;
const ROOTS: usize = 16;
/// Failed extraction operation. Node is its four-byte ACPI NameSeg; Walk has no node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootStage {
    Walk, Hid, Cid, Sta, Capacity, Seg, Bbn, Crs, Cca, Dma, Unknown(u32),
}
impl RootStage {
    fn from_raw(value: u32) -> Self {
        match value {
            1 => Self::Walk, 2 => Self::Hid, 3 => Self::Cid, 4 => Self::Sta,
            5 => Self::Capacity, 6 => Self::Seg, 7 => Self::Bbn, 8 => Self::Crs,
            9 => Self::Cca, 10 => Self::Dma, other => Self::Unknown(other),
        }
    }
}
#[repr(C)]
#[derive(Default)]
struct RootDiagnostic { stage: u32, node: [u8; 4] }
const _: () = assert!(core::mem::size_of::<RootDiagnostic>() == 8);
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct RawWindow {
    minimum: u64,
    maximum: u64,
    translation: u64,
    length: u64,
    kind: u8,
    reserved: [u8; 7],
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RawRoot {
    segment: u64,
    base_bus: u64,
    cca: u64,
    crs_count: u32,
    dma_count: u32,
    dma_present: u32,
    cca_present: u32,
    crs: [RawWindow; CRS_WINDOWS],
    dma: [RawWindow; WINDOWS],
    namespace_nodes: u32,
    dma_definitions: u32,
    effective_count: u32,
    namespace_complete: u32,
    effective: [RawWindow; WINDOWS],
}
const _: () = assert!(core::mem::size_of::<RawRoot>() == 2616);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    Memory,
    Io,
    Bus,
}
#[derive(Debug, Clone, Copy)]
pub struct Window {
    pub kind: ResourceKind,
    pub bus_start: u64,
    pub length: u64,
    pub translation: u64,
}
impl Window {
    /// Translate a complete nonempty BAR extent, never just its starting address.
    pub fn translate(&self, start: u64, bytes: u64) -> Result<u64, Error> {
        if bytes == 0
            || start < self.bus_start
            || start.checked_add(bytes).ok_or(Error::InvalidLength)?
                > self
                    .bus_start
                    .checked_add(self.length)
                    .ok_or(Error::InvalidLength)?
        {
            return Err(Error::InvalidLength);
        }
        let cpu = start
            .checked_add(self.translation)
            .ok_or(Error::InvalidLength)?;
        cpu.checked_add(bytes).ok_or(Error::InvalidLength)?;
        Ok(cpu)
    }
}
impl RawWindow {
    fn checked(self) -> Result<Window, Error> {
        let kind = match self.kind {
            0 => ResourceKind::Memory,
            1 => ResourceKind::Io,
            2 => ResourceKind::Bus,
            _ => return Err(Error::Uacpi(8)),
        };
        if self.length == 0
            || self.minimum.checked_add(self.length - 1) != Some(self.maximum)
            || self.maximum.checked_add(self.translation).is_none()
            || (kind == ResourceKind::Bus && (self.maximum > 255 || self.translation != 0))
        {
            return Err(Error::InvalidLength);
        }
        Ok(Window {
            kind,
            bus_start: self.minimum,
            length: self.length,
            translation: self.translation,
        })
    }
}
#[derive(Clone, Copy)]
pub struct PciRoot {
    raw: RawRoot,
}
/// Authenticated namespace snapshot, borrowed from a genuine interpreter root.
/// No public constructor or boolean can manufacture it. This is firmware
/// evidence only: platform admission and owned mapping remain mandatory.
/// No windows means no _DMA was defined, never an unrestricted DMA aperture.
/// Snapshot validity requires unchanged firmware resource configuration: after
/// _SRS or namespace reconfiguration discard the roots and enumerate again.
///
/// ```compile_fail
/// use aluminos_acpi::pci::NamespaceDma;
/// let forged = NamespaceDma { root: todo!() };
/// ```
pub struct NamespaceDma<'a> {
    root: &'a PciRoot,
}
impl NamespaceDma<'_> {
    pub fn root(&self) -> &PciRoot { self.root }
    /// Effective inherited _CCA; no ISA default is applied.
    pub fn coherent(&self) -> Option<bool> { self.root.coherent() }
    pub fn examined_nodes(&self) -> u32 { self.root.raw.namespace_nodes }
    pub fn dma_definitions(&self) -> u32 { self.root.raw.dma_definitions }
    /// Composed child-to-ancestor numeric ranges, not usable DMA addresses.
    pub fn windows(&self) -> impl Iterator<Item = Window> + '_ {
        self.root.raw.effective[..self.root.raw.effective_count as usize]
            .iter().map(|w| w.checked().expect("validated namespace DMA"))
    }
}
impl PciRoot {
    /// Available only after complete bounded namespace extraction and validation.
    pub fn namespace_dma(&self) -> NamespaceDma<'_> { NamespaceDma { root: self } }

    /// MCFG is bus-zero-relative. This yields a checked physical descriptor,
    /// never a mapping; callers still need owned device-map authorization.
    pub fn configuration_address(
        &self,
        mcfg: &[u8],
        a: host::PciAddress,
        offset: usize,
        width: host::Width,
    ) -> Result<u64, Error> {
        if a.segment != self.segment()
            || !self.windows().any(|w| {
                w.kind == ResourceKind::Bus
                    && w.bus_start <= a.bus as u64
                    && (a.bus as u64) < w.bus_start + w.length
            })
        {
            return Err(Error::InvalidLength);
        }
        Mcfg::parse(mcfg)?.configuration_address(a, offset, width)
    }
    pub fn segment(&self) -> u16 {
        self.raw.segment as u16
    }
    pub fn base_bus(&self) -> u8 {
        self.raw.base_bus as u8
    }
    pub fn coherent(&self) -> Option<bool> {
        (self.raw.cca_present != 0).then_some(self.raw.cca == 1)
    }
    pub fn windows(&self) -> impl Iterator<Item = Window> + '_ {
        self.raw.crs[..self.raw.crs_count as usize]
            .iter()
            .map(|w| w.checked().expect("validated root"))
    }
    /// None means no local _DMA, not proof of identity DMA. Ancestor DMA policy
    /// and IORT/DMAR/VIOT must also be resolved by the domain owner.
    pub fn dma_windows(&self) -> Option<impl Iterator<Item = Window> + '_> {
        (self.raw.dma_present != 0).then(|| {
            self.raw.dma[..self.raw.dma_count as usize]
                .iter()
                .map(|w| w.checked().expect("validated DMA resource"))
        })
    }
}
pub struct PciRoots {
    roots: [PciRoot; ROOTS],
    count: usize,
}
impl PciRoots {
    pub fn iter(&self) -> impl Iterator<Item = &PciRoot> {
        self.roots[..self.count].iter()
    }
}
/// Exclusive interpreter session; Acpi and all earlier getters remain intact.
/// No reset/deinit: dropping this view never tears down Host/IRQ/table ownership.
pub struct Interpreter<'a> {
    acpi: &'a mut Acpi,
}
#[repr(C)]
#[derive(Default)]
struct RawPower {
    ac: u32,
    battery: u32,
    millivolts: u32,
    decikelvin: u32,
    button: u32,
    percent: u32,
    power_unit: u32,
    present_rate: u32,
    remaining_capacity: u32,
    full_capacity: u32,
    design_capacity: u32,
    design_mv: u32,
    cycle_count: u32,
    ec_attached: u32,
    ec_reads: u32,
    ec_errors: u32,
}

const _: () = assert!(core::mem::size_of::<RawPower>() == 64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PowerReading {
    pub ac_online: Option<bool>,
    pub battery_flags: Option<u32>,
    pub battery_percent: Option<u8>,
    pub battery_millivolts: Option<u32>,
    pub hottest_zone_decikelvin: Option<u32>,
    pub fixed_button_latched: Option<bool>,
    /// ACPI `_BIX`/`_BIF` power unit: `Some(0)` = mW/mWh, `Some(1)` = mA/mAh.
    pub battery_power_unit: Option<u8>,
    /// Raw `_BST[1]` present discharge/charge rate in mW or mA.
    pub battery_present_rate: Option<u32>,
    /// Raw `_BST[2]` remaining capacity in mWh or mAh.
    pub battery_remaining_capacity: Option<u32>,
    /// Raw `_BIX[3]`/`_BIF[2]` last full charge capacity in mWh or mAh.
    pub battery_full_capacity: Option<u32>,
    /// Raw `_BIX[2]`/`_BIF[1]` design capacity in mWh or mAh.
    pub battery_design_capacity: Option<u32>,
    /// Raw `_BIX[5]`/`_BIF[4]` design voltage in mV.
    pub battery_design_millivolts: Option<u32>,
    /// Raw `_BIX[8]` battery cycle count.
    pub battery_cycle_count: Option<u32>,
    /// Embedded Controller attachment source: 0 = none, 1 = ECDT, 2 = PNP0C09.
    pub ec_attached: u8,
    pub ec_reads: u32,
    pub ec_errors: u32,
}

impl PowerReading {
    fn to_milliwatt_units(value: Option<u32>, unit: Option<u8>, voltage_mv: Option<u32>) -> Option<u32> {
        let v = value?;
        match unit {
            Some(0) | None => Some(v),
            Some(1) => {
                let mv = voltage_mv.filter(|&mv| mv > 0)?;
                u32::try_from((u64::from(v) * u64::from(mv) + 500) / 1000).ok()
            }
            Some(_) => None,
        }
    }

    /// Instantaneous battery charge/discharge power in milliwatts.
    pub fn battery_rate_mw(&self) -> Option<u32> {
        Self::to_milliwatt_units(
            self.battery_present_rate,
            self.battery_power_unit,
            self.battery_millivolts.or(self.battery_design_millivolts),
        )
    }

    /// Remaining battery energy in milliwatt-hours.
    pub fn battery_remaining_mwh(&self) -> Option<u32> {
        Self::to_milliwatt_units(
            self.battery_remaining_capacity,
            self.battery_power_unit,
            self.battery_design_millivolts.or(self.battery_millivolts),
        )
    }

    /// Last full charge capacity in milliwatt-hours.
    pub fn battery_full_mwh(&self) -> Option<u32> {
        Self::to_milliwatt_units(
            self.battery_full_capacity,
            self.battery_power_unit,
            self.battery_design_millivolts.or(self.battery_millivolts),
        )
    }

    /// Design capacity in milliwatt-hours.
    pub fn battery_design_mwh(&self) -> Option<u32> {
        Self::to_milliwatt_units(
            self.battery_design_capacity,
            self.battery_power_unit,
            self.battery_design_millivolts.or(self.battery_millivolts),
        )
    }
}

impl From<RawPower> for PowerReading {
    fn from(raw: RawPower) -> Self {
        let known = |n| (n != u32::MAX).then_some(n);
        Self {
            ac_online: known(raw.ac).map(|n| n != 0),
            battery_flags: known(raw.battery),
            battery_percent: u8::try_from(raw.percent).ok().filter(|n| *n <= 100),
            battery_millivolts: known(raw.millivolts),
            hottest_zone_decikelvin: known(raw.decikelvin),
            fixed_button_latched: known(raw.button).map(|n| n != 0),
            battery_power_unit: known(raw.power_unit).and_then(|n| u8::try_from(n).ok()).filter(|&u| u <= 1),
            battery_present_rate: known(raw.present_rate),
            battery_remaining_capacity: known(raw.remaining_capacity),
            battery_full_capacity: known(raw.full_capacity),
            battery_design_capacity: known(raw.design_capacity),
            battery_design_millivolts: known(raw.design_mv),
            battery_cycle_count: known(raw.cycle_count),
            ec_attached: u8::try_from(raw.ec_attached).unwrap_or(0),
            ec_reads: raw.ec_reads,
            ec_errors: raw.ec_errors,
        }
    }
}

unsafe extern "C" {
    fn aluminos_uacpi_sample_power(power: *mut RawPower);
    fn aluminos_uacpi_start() -> i32;
    fn aluminos_uacpi_roots(out: *mut RawRoot, capacity: usize, count: *mut usize, diagnostic: *mut RootDiagnostic) -> i32;
    safe fn aluminos_uacpi_ec_status() -> u32;
    safe fn aluminos_uacpi_poll_ec_query() -> i32;
    safe fn aluminos_uacpi_dytc_info() -> u64;
    safe fn aluminos_uacpi_set_platform_profile(profile: u8) -> u64;
}
impl Acpi {
    /// # Safety
    /// Parent has accepted both timer/IRQ backends, installed a real Host and
    /// retained all early reservations. A selected FACS must have an early
    /// SharedFirmware claim and Host-attested actual RW/NX Normal backing; no
    /// immutable alias may remain. Serialize with every interpreter caller.
    /// Firmware execution may access hardware and register SCI. Never call in host tests.
    pub unsafe fn start_interpreter(&mut self) -> Result<Interpreter<'_>, Error> {
        host::require_host().map_err(|e| Error::Uacpi(e.status()))?;
        // The unchecked legacy mapper cannot distinguish retained RAM from MMIO.
        if self.retained_regions().is_none() {
            return Err(Error::Mapping);
        }
        if crate::shared_firmware_address(self.fadt())?.is_some() && self.shared_firmware_pages().is_none() {
            return Err(Error::Mapping);
        }
        if STARTED.swap(true, Ordering::AcqRel) {
            return Err(Error::AlreadyInitialized);
        }
        ACTIVE.store(true, Ordering::Release);
        let s = unsafe { aluminos_uacpi_start() };
        if s != 0 {
            return Err(Error::Uacpi(s));
        }
        Ok(Interpreter { acpi: self })
    }
}
/// # Safety
/// Call on the installed host's sleepable foreground CPU after namespace initialization.
/// Serialize with other callers sampling the firmware namespace.
pub unsafe fn sample_power() -> PowerReading {
    let mut reading = RawPower::default();
    // SAFETY: caller provides the initialized interpreter context. The C
    // implementation writes all fields before returning and retains no pointer.
    unsafe { aluminos_uacpi_sample_power(&mut reading) };
    reading.into()
}
/// Non-blocking Embedded Controller status read through the ACPI-owned EC ports.
/// Returns `Some(status_byte)` when an EC is attached, or `None` otherwise.
pub fn ec_status() -> Option<u8> {
    let raw = aluminos_uacpi_ec_status();
    (raw & 0x100 != 0).then_some(raw as u8)
}
/// Non-blocking ACPI EC `QR_EC` (0x84) hotkey query when `SCI_EVT` is asserted.
pub fn poll_ec_query() -> Option<u8> {
    let raw = aluminos_uacpi_poll_ec_query();
    u8::try_from(raw).ok().filter(|&q| q != 0)
}
/// Decoded ThinkPad ACPI DYTC platform-profile status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlatformProfileStatus {
    pub supported: bool,
    pub ok: bool,
    pub version: u8,
    pub mode_kind: u8,
    pub profile: u8,
    pub output: u32,
}
impl PlatformProfileStatus {
    pub fn from_raw(raw: u64) -> Self {
        let code = (raw & 0xf) as u8;
        Self {
            supported: code != 0,
            ok: code == 1,
            version: ((raw >> 4) & 0xf) as u8,
            mode_kind: ((raw >> 8) & 0xf) as u8,
            profile: ((raw >> 12) & 0xf) as u8,
            output: (raw >> 32) as u32,
        }
    }
}
/// Query cached ThinkPad ACPI DYTC platform-profile capability/state.
pub fn platform_profile_info() -> PlatformProfileStatus {
    PlatformProfileStatus::from_raw(aluminos_uacpi_dytc_info())
}
/// Apply ThinkPad ACPI DYTC platform profile (`0=power-saver`, `1=balanced`, `2=performance`).
/// Call only on the sleepable foreground CPU after interpreter startup.
pub fn set_platform_profile(profile: u8) -> PlatformProfileStatus {
    PlatformProfileStatus::from_raw(aluminos_uacpi_set_platform_profile(profile))
}
impl Interpreter<'_> {
    /// Query the retained, initialized firmware table inventory. Absence is
    /// distinct from lookup failure and proves nothing about unknown hardware.
    pub fn has_table(&self, signature: &[u8; 4]) -> Result<bool, Error> {
        // SAFETY: this borrow retains the unique initialized interpreter and
        // its immutable table mappings, just like dma_tables below.
        Ok(unsafe { crate::find(signature)? }.is_some())
    }
    pub fn acpi(&self) -> &Acpi {
        self.acpi
    }
    pub fn pci_roots(&mut self) -> Result<PciRoots, Error> {
        let mut raw = [RawRoot::default(); ROOTS];
        let mut count = 0;
        let mut diagnostic = RootDiagnostic::default();
        let s = unsafe { aluminos_uacpi_roots(raw.as_mut_ptr(), ROOTS, &mut count, &mut diagnostic) };
        if s != 0 {
            return Err(Error::PciRoot {
                status: s,
                stage: RootStage::from_raw(diagnostic.stage),
                node: diagnostic.node,
            });
        }
        if count > ROOTS {
            return Err(Error::InvalidLength);
        }
        let mut result = PciRoots {
            roots: [PciRoot {
                raw: RawRoot::default(),
            }; ROOTS],
            count,
        };
        for (i, r) in raw[..count].iter().enumerate() {
            validate_root(r)?;
            result.roots[i] = PciRoot { raw: *r };
        }
        Ok(result)
    }
    /// Raw retained proof inputs. No presence/absence implies a DMA domain.
    pub fn dma_tables(&self) -> Result<DmaTables<'_>, Error> {
        Ok(DmaTables {
            iort: self.acpi.iort(),
            dmar: unsafe { crate::find(b"DMAR")? },
            viot: unsafe { crate::find(b"VIOT")? },
        })
    }
}
pub struct DmaTables<'a> {
    pub iort: Option<&'a [u8]>,
    pub dmar: Option<&'a [u8]>,
    pub viot: Option<&'a [u8]>,
}
fn validate_root(r: &RawRoot) -> Result<(), Error> {
    if r.segment > u16::MAX as u64
        || r.base_bus > 255
        || (r.cca_present != 0 && r.cca > 1)
        || r.crs_count as usize > CRS_WINDOWS
        || r.dma_count as usize > WINDOWS
        || r.effective_count as usize > WINDOWS
        || r.namespace_complete != 1
        || r.namespace_nodes == 0 || r.namespace_nodes > 32
        || r.dma_definitions > r.namespace_nodes
        || (r.dma_definitions == 0) != (r.effective_count == 0)
        || r.dma_present > 1 || r.cca_present > 1
        || (r.dma_present == 0 && r.dma_count != 0)
        || (r.dma_present == 1 && (r.dma_count == 0 || r.dma_definitions == 0))
    {
        return Err(Error::InvalidLength);
    }
    for list in [
        &r.crs[..r.crs_count as usize],
        &r.dma[..r.dma_count as usize],
        &r.effective[..r.effective_count as usize],
    ] {
        for (i, raw) in list.iter().enumerate() {
            let w = raw.checked()?;
            for previous in &list[..i] {
                let p = previous.checked()?;
                if w.kind == p.kind
                    && ((w.bus_start <= previous.maximum && p.bus_start <= raw.maximum)
                        || (w.bus_start + w.translation <= previous.maximum + p.translation
                            && p.bus_start + p.translation <= raw.maximum + w.translation))
                {
                    return Err(Error::InvalidLength);
                }
            }
        }
    }
    for w in &r.effective[..r.effective_count as usize] {
        if w.kind != 0 || w.maximum.checked_add(w.translation).is_none_or(|n| n == u64::MAX) {
            return Err(Error::InvalidLength);
        }
    }
    if !r.crs[..r.crs_count as usize]
        .iter()
        .any(|w| w.kind == 2 && w.minimum <= r.base_bus && r.base_bus <= w.maximum)
    {
        return Err(Error::InvalidLength);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn root() -> RawRoot {
        let mut r = RawRoot {
            segment: 3,
            base_bus: 17,
            crs_count: 2,
            namespace_nodes: 1,
            namespace_complete: 1,
            ..RawRoot::default()
        };
        r.crs[0] = RawWindow {
            minimum: 16,
            maximum: 31,
            length: 16,
            kind: 2,
            ..RawWindow::default()
        };
        r.crs[1] = RawWindow {
            minimum: 0x1000,
            maximum: 0x1fff,
            length: 0x1000,
            translation: 0x10000,
            kind: 0,
            ..RawWindow::default()
        };
        r
    }
    #[test]
    fn unavailable_power_measurements_stay_distinct_from_zero() {
        let reading = PowerReading::from(RawPower {
            ac: 0,
            battery: 0,
            millivolts: u32::MAX,
            decikelvin: 2982,
            button: u32::MAX,
            percent: u32::MAX,
            power_unit: u32::MAX,
            present_rate: u32::MAX,
            remaining_capacity: u32::MAX,
            full_capacity: u32::MAX,
            design_capacity: u32::MAX,
            design_mv: u32::MAX,
            cycle_count: u32::MAX,
            ec_attached: 0,
            ec_reads: 0,
            ec_errors: 0,
        });
        assert_eq!(reading.ac_online, Some(false));
        assert_eq!(reading.battery_flags, Some(0));
        assert_eq!(reading.battery_percent, None);
        assert_eq!(reading.battery_millivolts, None);
        assert_eq!(reading.hottest_zone_decikelvin, Some(2982));
        assert_eq!(reading.fixed_button_latched, None);
        assert_eq!(reading.battery_rate_mw(), None);
        assert_eq!(reading.battery_remaining_mwh(), None);
        assert_eq!(reading.battery_full_mwh(), None);
        assert_eq!(reading.battery_design_mwh(), None);
        assert_eq!(reading.ec_attached, 0);
    }

    #[test]
    fn battery_telemetry_decodes_both_mw_and_ma_units() {
        let mw = PowerReading::from(RawPower {
            ac: 0,
            battery: 1, // discharging
            millivolts: 15_420,
            decikelvin: 3132,
            button: 0,
            percent: 84,
            power_unit: 0, // mW / mWh
            present_rate: 7_850,
            remaining_capacity: 47_880,
            full_capacity: 57_000,
            design_capacity: 57_000,
            design_mv: 15_440,
            cycle_count: 12,
            ec_attached: 1,
            ec_reads: 42,
            ec_errors: 0,
        });
        assert_eq!(mw.ac_online, Some(false));
        assert_eq!(mw.battery_flags, Some(1));
        assert_eq!(mw.battery_percent, Some(84));
        assert_eq!(mw.battery_rate_mw(), Some(7_850));
        assert_eq!(mw.battery_remaining_mwh(), Some(47_880));
        assert_eq!(mw.battery_full_mwh(), Some(57_000));
        assert_eq!(mw.battery_design_mwh(), Some(57_000));
        assert_eq!(mw.battery_cycle_count, Some(12));
        assert_eq!(mw.ec_attached, 1);
        assert_eq!(mw.ec_reads, 42);

        let ma = PowerReading::from(RawPower {
            ac: 1,
            battery: 2, // charging
            millivolts: 16_000,
            decikelvin: u32::MAX,
            button: 0,
            percent: 50,
            power_unit: 1, // mA / mAh
            present_rate: 500, // 500 mA * 16.0 V = 8000 mW
            remaining_capacity: 2_000, // 2000 mAh * 15.0 V = 30000 mWh
            full_capacity: 4_000,
            design_capacity: 4_000,
            design_mv: 15_000,
            cycle_count: u32::MAX,
            ec_attached: 2,
            ec_reads: 18,
            ec_errors: 1,
        });
        assert_eq!(ma.battery_rate_mw(), Some(8_000));
        assert_eq!(ma.battery_remaining_mwh(), Some(30_000));
        assert_eq!(ma.battery_full_mwh(), Some(60_000));
        assert_eq!(ma.battery_design_mwh(), Some(60_000));
        assert_eq!(ma.battery_cycle_count, None);
        assert_eq!(ma.ec_attached, 2);
        assert_eq!(ma.ec_errors, 1);
    }

    #[test]
    fn namespace_evidence_is_bound_and_validated() {
        let mut r = root();
        let authentic = PciRoot { raw: r };
        let evidence = authentic.namespace_dma();
        assert!(core::ptr::eq(evidence.root(), &authentic));
        assert_eq!(evidence.coherent(), None);
        assert_eq!(evidence.dma_definitions(), 0);
        assert_eq!(evidence.examined_nodes(), 1);
        assert_eq!(evidence.windows().count(), 0);
        r.namespace_complete = 0;
        assert!(validate_root(&r).is_err());
        r.namespace_complete = 1;
        r.dma_definitions = 1;
        assert!(validate_root(&r).is_err());
        r.effective_count = 1;
        r.effective[0] = r.crs[1];
        validate_root(&r).unwrap();
        let authentic = PciRoot { raw: r };
        assert!(authentic.dma_windows().is_none());
        assert_eq!(authentic.namespace_dma().windows().next().unwrap().translation, 0x10000);
        r.effective[0].kind = 1;
        assert!(validate_root(&r).is_err());
        r = root(); r.namespace_nodes = 33;
        assert!(validate_root(&r).is_err());
    }
    #[test]
    fn root_bounds_translation_and_nonzero_ecam_bus() {
        let r = root();
        validate_root(&r).unwrap();
        let root = PciRoot { raw: r };
        assert_eq!(
            root.windows()
                .nth(1)
                .unwrap()
                .translate(0x1100, 256)
                .unwrap(),
            0x11100
        );
        assert!(
            root.windows()
                .nth(1)
                .unwrap()
                .translate(0x1f00, 257)
                .is_err()
        );
        let mut mcfg = [0u8; 60];
        mcfg[..4].copy_from_slice(b"MCFG");
        mcfg[4..8].copy_from_slice(&60u32.to_le_bytes());
        mcfg[44..52].copy_from_slice(&0x40000000u64.to_le_bytes());
        mcfg[52..54].copy_from_slice(&3u16.to_le_bytes());
        mcfg[54] = 16;
        mcfg[55] = 31;
        mcfg[9] = 0u8.wrapping_sub(mcfg.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
        assert_eq!(
            Mcfg::parse(&mcfg)
                .unwrap()
                .allocations()
                .next()
                .unwrap()
                .start_bus,
            16
        );
        let a = host::PciAddress::new(3, 17, 2, 1).unwrap();
        assert_eq!(
            root.configuration_address(&mcfg, a, 4, host::Width::U32)
                .unwrap(),
            0x41111004
        );
        assert!(
            root.configuration_address(
                &mcfg,
                host::PciAddress::new(3, 32, 0, 0).unwrap(),
                0,
                host::Width::U32
            )
            .is_err()
        );
        assert!(
            root.configuration_address(&mcfg, a, 3, host::Width::U32)
                .is_err()
        );
        assert_eq!(
            Mcfg::parse(&mcfg)
                .unwrap()
                .configuration_address(a, 4, host::Width::U32)
                .unwrap(),
            0x41111004
        );
        let mut bad = mcfg;
        bad[44] = 1;
        bad[9] = 0;
        bad[9] = 0u8.wrapping_sub(bad.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
        assert!(Mcfg::parse(&bad).is_err());
        let mut overlap = [0u8; 76];
        overlap[..60].copy_from_slice(&mcfg);
        overlap[60..].copy_from_slice(&mcfg[44..]);
        overlap[4..8].copy_from_slice(&76u32.to_le_bytes());
        overlap[9] = 0;
        overlap[9] = 0u8.wrapping_sub(overlap.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
        assert!(Mcfg::parse(&overlap).is_err());
        let mut r = r;
        r.crs[1].maximum = 0x2000;
        assert!(validate_root(&r).is_err());
        let mut r = root.raw;
        r.crs_count = 3;
        r.crs[2] = r.crs[1];
        assert!(validate_root(&r).is_err());
        let mut r = root.raw;
        r.cca_present = 1;
        r.cca = 2;
        assert!(validate_root(&r).is_err());
    }
}

/// Validated numeric ECAM allocation. No mapping or device-presence authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McfgAllocation {
    pub base: u64,
    pub segment: u16,
    pub start_bus: u8,
    pub end_bus: u8,
}
/// Shared bootstrap/runtime MCFG decoder. Borrowed table storage must stay immutable.
pub struct Mcfg<'a> {
    entries: &'a [u8],
}
impl<'a> Mcfg<'a> {
    pub fn parse(table: &'a [u8]) -> Result<Self, Error> {
        let bytes = crate::table(table, b"MCFG", 44)?;
        if (bytes.len() - 44) % 16 != 0 || bytes[36..44].iter().any(|b| *b != 0) {
            return Err(Error::InvalidLength);
        }
        let result = Self {
            entries: &bytes[44..],
        };
        for (i, a) in result.allocations().enumerate() {
            if a.base == 0
                || a.base & ((1 << 20) - 1) != 0
                || a.start_bus > a.end_bus
                || a.base.checked_add(((a.end_bus as u64) + 1) << 20).is_none()
                || result.entries[i * 16 + 12..i * 16 + 16]
                    .iter()
                    .any(|b| *b != 0)
            {
                return Err(Error::InvalidLength);
            }
            let start = a.base + ((a.start_bus as u64) << 20);
            let end = a.base + (((a.end_bus as u64) + 1) << 20);
            for p in result.allocations().take(i) {
                if (p.segment == a.segment && a.start_bus <= p.end_bus && p.start_bus <= a.end_bus)
                    || (start < p.base + (((p.end_bus as u64) + 1) << 20)
                        && p.base + ((p.start_bus as u64) << 20) < end)
                {
                    return Err(Error::InvalidLength);
                }
            }
        }
        Ok(result)
    }
    pub fn allocations(&self) -> impl Iterator<Item = McfgAllocation> + '_ {
        self.entries.chunks_exact(16).map(|e| McfgAllocation {
            base: crate::u64_at(e, 0),
            segment: u16::from_le_bytes([e[8], e[9]]),
            start_bus: e[10],
            end_bus: e[11],
        })
    }
    pub fn configuration_address(
        &self,
        a: host::PciAddress,
        offset: usize,
        width: host::Width,
    ) -> Result<u64, Error> {
        if offset % width.bytes() != 0 || offset.checked_add(width.bytes()).is_none_or(|n| n > 4096)
        {
            return Err(Error::InvalidLength);
        }
        let allocation = self
            .allocations()
            .find(|e| e.segment == a.segment && e.start_bus <= a.bus && a.bus <= e.end_bus)
            .ok_or(Error::Mapping)?;
        Ok(allocation.base
            + ((a.bus as u64) << 20)
            + ((a.device() as u64) << 15)
            + ((a.function() as u64) << 12)
            + offset as u64)
    }
}
