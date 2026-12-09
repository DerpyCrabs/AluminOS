//! Trusted x86 takeover boundary. Not wired into the kernel yet.
//! See TRANSITION.md for the required caller-owned descriptor/exception contract.
#[path = "cache.rs"]
pub mod cache;
use super::paging::{Format, Snapshot};
use cache::{Mtrrs, Range};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Cpu,
    Controls,
    Root,
    EmptyCoverage,
    Cache(cache::Error),
    ChangedState,
    Readback,
    FaultResources,
}
impl From<cache::Error> for Error {
    fn from(e: cache::Error) -> Self {
        Self::Cache(e)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    cr0: u64,
    cr3: u64,
    cr4: u64,
    efer: u64,
    pat: u64,
    features: u32,
    extended_features: u32,
    vendor: [u32; 3],
    mtrrs: Mtrrs,
}

/// Numeric evidence only; not ownership of tables or authorization to activate.
/// Borrows the exact physical coverage to prevent silent caller-side replacement.
/// Neither Clone nor a public constructor is provided.
pub struct Validated<'a> {
    state: State,
    normal: &'a [Range],
    arena: &'a [Range],
    framebuffer: &'a [Range],
    normal_slot: u8,
    device_slot: u8,
}
impl State {
    fn snapshot(&self, normal_slot: u8, device_slot: u8) -> Snapshot {
        Snapshot {
            physical_bits: self.mtrrs.bits,
            pat: self.pat,
            normal_slot,
            device_slot,
            nx: self.extended_features & (1 << 20) != 0,
            pat_supported: self.features & (1 << 16) != 0,
            cr0: self.cr0,
            cr4: self.cr4,
            efer: self.efer,
            // Candidate for private control checks; exported only after complete
            // caller-supplied coverage passes MTRR verification.
            uniform_wb_mtrrs: true,
        }
    }
    fn check_framebuffer(&self, ranges: &[Range], normal_slot: u8, device_slot: u8) -> Result<(), Error> {
        if !ranges.is_empty() {
            Format::new_with_framebuffer(self.snapshot(normal_slot, device_slot))
                .map_err(|_| Error::Controls)?;
            self.mtrrs.verify_framebuffer(ranges)?;
        }
        Ok(())
    }
    fn check(&self, normal_slot: u8, device_slot: u8) -> Result<(), Error> {
        // Intel architectural model only. No AMD TOM2/SYSCFG or encryption model.
        if self.vendor != [0x756e6547, 0x49656e69, 0x6c65746e]
            || self.features & ((1 << 5) | (1 << 6) | (1 << 12) | (1 << 16))
                != ((1 << 5) | (1 << 6) | (1 << 12) | (1 << 16))
            || self.extended_features & ((1 << 20) | (1 << 29)) != ((1 << 20) | (1 << 29))
        {
            return Err(Error::Cpu);
        }
        Format::new(self.snapshot(normal_slot, device_slot)).map_err(|_| Error::Controls)?;
        // PWT/PCD must both be zero, not merely a legal alternate PAT slot.
        check_root(self.cr3, self.mtrrs.bits)?;
        Ok(())
    }
}
fn check_root(root: u64, bits: u8) -> Result<(), Error> {
    if !(32..=52).contains(&bits) || root & 4095 != 0 || root >= (1u64 << bits) {
        return Err(Error::Root);
    }
    Ok(())
}
impl Validated<'_> {
    /// Feed this exact snapshot to the pure encoder. Parent must build only the
    /// validated physical coverage (and use the chosen slots unchanged).
    pub fn snapshot(&self) -> Snapshot {
        self.state.snapshot(self.normal_slot, self.device_slot)
    }
    pub fn inherited_root(&self) -> u64 {
        self.state.cr3
    }
}

#[cfg(not(test))]
fn cpuid(leaf: u32) -> core::arch::x86_64::CpuidResult {
    core::arch::x86_64::__cpuid(leaf)
}
#[cfg(not(test))]
fn msr(index: u32) -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: private, feature-gated architectural MSR indices only; bootstrap CPL0.
    unsafe {
        core::arch::asm!("rdmsr",in("ecx") index,out("eax") lo,out("edx") hi,
        options(nostack,preserves_flags));
    }
    (hi as u64) << 32 | lo as u64
}
#[cfg(not(test))]
fn capture() -> Result<State, Error> {
    let vendor = cpuid(0);
    if vendor.eax < 1
        || [vendor.ebx, vendor.edx, vendor.ecx] != [0x756e6547, 0x49656e69, 0x6c65746e]
        || cpuid(0x80000000).eax < 0x80000008
    {
        return Err(Error::Cpu);
    }
    let features = cpuid(1).edx;
    let extended_features = cpuid(0x80000001).edx;
    let required = (1 << 5) | (1 << 6) | (1 << 12) | (1 << 16);
    if features & required != required
        || extended_features & ((1 << 20) | (1 << 29)) != ((1 << 20) | (1 << 29))
    {
        return Err(Error::Cpu);
    }
    let bits = cpuid(0x80000008).eax as u8;
    if !(32..=52).contains(&bits) {
        return Err(Error::Cpu);
    }
    let (cr0, cr3, cr4);
    // SAFETY: read-only CPL0 bootstrap observation; compiler memory barrier retained.
    unsafe {
        core::arch::asm!("mov {}, cr0","mov {}, cr3","mov {}, cr4",
        out(reg) cr0,out(reg) cr3,out(reg) cr4,options(nostack,preserves_flags));
    }
    let cap = msr(0xfe);
    if !cache::supports_ranges(cap) {
        return Err(Error::Cache(cache::Error::Unsupported));
    }
    let mut variable = [(0, 0); 16];
    for (i, pair) in variable.iter_mut().take((cap & 255) as usize).enumerate() {
        *pair = (msr(0x200 + 2 * i as u32), msr(0x201 + 2 * i as u32));
    }
    let fixed = [
        0x250, 0x258, 0x259, 0x268, 0x269, 0x26a, 0x26b, 0x26c, 0x26d, 0x26e, 0x26f,
    ]
    .map(msr);
    Ok(State {
        cr0,
        cr3,
        cr4,
        features,
        extended_features,
        vendor: [vendor.ebx, vendor.edx, vendor.ecx],
        efer: msr(0xc0000080),
        pat: msr(0x277),
        mtrrs: Mtrrs {
            bits,
            cap,
            default: msr(0x2ff),
            fixed,
            variable,
        },
    })
}

/// Read actual controls and verify WB over Normal mappings and the full arena,
/// plus PAT 5 WC for the separately supplied framebuffer range. Bootstrap CPL0
/// only, on one CPU with no concurrent control-register or MSR changes.
#[cfg(not(test))]
pub fn validate_display<'a>(
    normal: &'a [Range],
    arena: &'a [Range],
    framebuffer: &'a [Range],
    normal_slot: u8,
    device_slot: u8,
) -> Result<Validated<'a>, Error> {
    if normal.is_empty() || arena.is_empty() {
        return Err(Error::EmptyCoverage);
    }
    let state = capture()?;
    state.check(normal_slot, device_slot)?;
    state.mtrrs.verify(normal)?;
    state.mtrrs.verify(arena)?;
    state.check_framebuffer(framebuffer, normal_slot, device_slot)?;
    Ok(Validated {
        state,
        normal,
        arena,
        framebuffer,
        normal_slot,
        device_slot,
    })
}

/// Replace CR3; return only after actual root readback. No PAT/MTRR writes.
///
/// # Safety
/// Caller consumes its independently verified permanent physical table owner.
/// `root` must identify that exact owned PML4; every reachable child is allocated
/// owned storage, non-global and verified with `validated.snapshot()`. Every Normal
/// leaf is covered by `normal`; every table by `arena`. BootFramebuffer leaves
/// must exactly match borrowed `framebuffer` coverage and use PAT 5 WC, RW/NX;
/// caller owns their exclusive authentic boot reservation with compatible inherited
/// aliases. Other device leaves remain excluded. No writable/executable or cache aliases.
/// Preserve the entire live stack, code, return path, referenced data and table
/// access mappings at their existing VAs in BOTH roots, with correct permissions.
/// Before calling, use faults::install_fault_resources() to install the owned
/// GDT, complete fatal IDT and TSS/IST; retain its storage in BOTH roots. Firmware
/// descriptors are forbidden. IF must already be zero; no concurrent mapping,
/// control/MSR mutation, CPU migration or SMP. NMI/#MC must reach the owned fatal
/// path. Do not re-enable interrupts. Invalid hardware resources can fault before
/// an error can be returned; Result is not fault recovery or ownership validation.
#[cfg(not(test))]
pub unsafe fn activate(
    validated: &Validated<'_>,
    root: u64,
    faults: &super::faults::Installed,
) -> Result<u64, Error> {
    faults.verify_current().map_err(|_| Error::FaultResources)?;
    let current = capture()?;
    if current != validated.state {
        return Err(Error::ChangedState);
    }
    current.check(validated.normal_slot, validated.device_slot)?;
    // Recheck the borrowed coverage rather than trusting an exported snapshot.
    current.mtrrs.verify(validated.normal)?;
    current.mtrrs.verify(validated.arena)?;
    current.check_framebuffer(validated.framebuffer, validated.normal_slot, validated.device_slot)?;
    check_root(root, current.mtrrs.bits)?;
    if !validated
        .arena
        .iter()
        .any(|r| root >= r.start && root.checked_add(4096).is_some_and(|end| end <= r.end))
    {
        return Err(Error::Root);
    }
    let (actual, flags): (u64, u64);
    // SAFETY: caller establishes the permanent live resources above. PCIDE=PGE=0
    // is revalidated. A normal MOV CR3 invalidates all applicable TLB/PSC entries;
    // no no-flush operand, no global translations. No nomem: publish prior stores.
    // Check IF before the write. PUSH/POP uses the already-retained live stack.
    unsafe {
        core::arch::asm!(
            "pushfq", "pop {flags}", "test {flags}, 0x200", "jnz 2f",
            "mov cr3, {root}", "mov {actual}, cr3", "jmp 3f",
            "2:", "xor {actual:e}, {actual:e}", "3:",
            root=in(reg) root, flags=out(reg) flags, actual=out(reg) actual,
        );
    }
    if flags & (1 << 9) != 0 {
        return Err(Error::Controls);
    }
    if actual != root {
        return Err(Error::Readback);
    }
    let after = capture()?;
    let mut expected = current;
    expected.cr3 = root;
    if after != expected { return Err(Error::ChangedState); }
    after.check(validated.normal_slot, validated.device_slot)?;
    after.mtrrs.verify(validated.normal)?;
    after.mtrrs.verify(validated.arena)?;
    after.check_framebuffer(validated.framebuffer, validated.normal_slot, validated.device_slot)?;
    Ok(actual)
}

/// Retained final-root admission capability; constructed by Active only after
/// actual-root inspection. The complete root and all live image/stack mappings
/// remain immutable until every admitted AP acknowledges entry.
#[cfg(not(test))]
#[derive(Clone)]
pub(crate) struct SecondaryBoot { state: State }
#[cfg(not(test))]
impl SecondaryBoot {
    pub(super) fn capture(root: u64) -> Result<Self, Error> {
        let state = capture()?;
        state.check(0,3)?;
        if state.cr3 != root { return Err(Error::ChangedState); }
        Ok(Self { state })
    }
    /// # Safety
    /// Authentic Active-owned frozen root; permanent private stack, owned fatal
    /// vectors and image covered in both roots. No mapping mutation until entry
    /// completes on all CPUs; IF=0. No foreign/TLS-dependent code has run here.
    pub(crate) unsafe fn enter(&self, faults: &super::faults::Installed) -> Result<(), Error> {
        faults.verify_current().map_err(|_|Error::FaultResources)?;
        let mut current=capture()?;
        current.check(0,3)?;
        // Limine APs may not yet have the primary's SIMD setup. These are the
        // only non-paging control differences admitted, exactly as Active does.
        let fp0=(1<<2)|(1<<3);
        let fp4=1<<9;
        if current.cr0 & !fp0 != self.state.cr0 & !fp0
            || current.cr4 & !fp4 != self.state.cr4 & !fp4
            || current.efer != self.state.efer || current.pat != self.state.pat
            || current.mtrrs != self.state.mtrrs || current.features != self.state.features
            || current.extended_features != self.state.extended_features
            || current.vendor != self.state.vendor
        {
            crate::boot_console::try_journal_line(format_args!(
                "AluminOS: AP transition mismatch cr0={:#x}/{:#x} cr4={:#x}/{:#x} efer={:#x}/{:#x} pat={:#x}/{:#x} mtrr_eq={} feat={:#x}/{:#x}",
                current.cr0, self.state.cr0,
                current.cr4, self.state.cr4,
                current.efer, self.state.efer,
                current.pat, self.state.pat,
                current.mtrrs == self.state.mtrrs,
                current.features, self.state.features,
            ));
            return Err(Error::ChangedState);
        }
        // SAFETY: retained owned root; both mappings cover all live resources.
        // PGE/PCIDE are rejected, so MOV CR3 flushes all admitted translations.
        // Copy only the explicitly checked FP bits, never cache/MSR configuration.
        unsafe { core::arch::asm!("mov cr0, {cr0}","mov cr4, {cr4}","mov cr3, {root}",
            cr0=in(reg) self.state.cr0,cr4=in(reg) self.state.cr4,root=in(reg) self.state.cr3,
            options(nostack,preserves_flags)); }
        current.cr0=self.state.cr0;current.cr4=self.state.cr4;current.cr3=self.state.cr3;
        if capture()? != current {return Err(Error::Readback);}
        faults.verify_current().map_err(|_|Error::FaultResources)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state() -> State {
        State {
            cr0: 0x80010011,
            cr3: 0x1fe11000,
            cr4: 0x20,
            efer: 0xd00,
            pat: 0x0000010500070406,
            features: (1 << 5) | (1 << 6) | (1 << 12) | (1 << 16),
            extended_features: (1 << 20) | (1 << 29),
            vendor: [0x756e6547, 0x49656e69, 0x6c65746e],
            mtrrs: Mtrrs {
                bits: 40,
                cap: 0x508,
                default: 0xc06,
                fixed: [0; 11],
                variable: [(0, 0); 16],
            },
        }
    }
    #[test]
    fn observed_controls_and_bad_bits() {
        assert_eq!(state().check(0, 3), Ok(()));
        for bit in [7, 12, 17, 20, 21, 22, 23, 24, 27] {
            let mut s = state();
            s.cr4 |= 1 << bit;
            assert_eq!(s.check(0, 3), Err(Error::Controls));
        }
        for bit in [0, 16, 31] {
            let mut s = state();
            s.cr0 &= !(1 << bit);
            assert!(s.check(0, 3).is_err());
        }
        for bit in [8, 10, 11] {
            let mut s = state();
            s.efer &= !(1 << bit);
            assert!(s.check(0, 3).is_err());
        }
    }
    #[test]
    fn root_cache_width_pat_cpu_rejections() {
        for root in [0x1008, 0x1010, 0x1001, 1 << 40, 1 << 63] {
            assert_eq!(check_root(root, 40), Err(Error::Root));
        }
        let mut s = state();
        s.pat ^= 1;
        assert!(s.check(0, 3).is_err());
        let mut s = state();
        s.vendor = [0; 3];
        assert_eq!(s.check(0, 3), Err(Error::Cpu));
        let mut s = state();
        s.extended_features &= !(1 << 20);
        assert_eq!(s.check(0, 3), Err(Error::Cpu));
    }
}
