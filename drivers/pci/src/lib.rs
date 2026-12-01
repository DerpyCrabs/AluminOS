#![no_std]
#![forbid(unsafe_code)]
//! Read-only PCI inventory. Descriptors confer no device, BAR, interrupt or DMA authority.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalid {
    Address,
    Window,
    Root,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Address {
    pub segment: u16,
    pub bus: u8,
    device: u8,
    function: u8,
}
impl Address {
    pub const fn new(segment: u16, bus: u8, device: u8, function: u8) -> Result<Self, Invalid> {
        if device > 31 || function > 7 {
            return Err(Invalid::Address);
        }
        Ok(Self {
            segment,
            bus,
            device,
            function,
        })
    }
    pub const fn device(self) -> u8 {
        self.device
    }
    pub const fn function(self) -> u8 {
        self.function
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    U8,
    U16,
    U32,
}
impl Width {
    pub const fn bytes(self) -> usize {
        match self {
            Self::U8 => 1,
            Self::U16 => 2,
            Self::U32 => 4,
        }
    }
}
/// Native adapter owns authorization, mapping, ordering, serialization and fault handling.
/// Return little-endian register values, zero-extended to u32. Absent functions return
/// vendor ID 0xffff; access/transport failures MUST be Err, never synthesized absence.
/// This enumerator uses aligned accesses within the first 256 configuration bytes.
/// The owner must keep topology stable for the scan; this is not a hotplug snapshot.
pub trait ConfigRead {
    type Error;
    fn read(&mut self, address: Address, offset: usize, width: Width) -> Result<u32, Self::Error>;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BusWindow {
    start: u8,
    end: u8,
}
impl BusWindow {
    pub const fn new(start: u8, end: u8) -> Result<Self, Invalid> {
        if start > end {
            Err(Invalid::Window)
        } else {
            Ok(Self { start, end })
        }
    }
    pub const fn start(self) -> u8 {
        self.start
    }
    pub const fn end(self) -> u8 {
        self.end
    }
    pub const fn contains(self, bus: u8) -> bool {
        self.start <= bus && bus <= self.end
    }
}
/// Numeric validation only. Caller projects actual validated ACPI PciRoot bus
/// windows, segment and base_bus here. No inferred 0..255 or MCFG-only roots.
#[derive(Clone, Copy, Debug)]
pub struct Root<'a> {
    pub segment: u16,
    pub base_bus: u8,
    windows: &'a [BusWindow],
}
impl<'a> Root<'a> {
    pub fn new(segment: u16, base_bus: u8, windows: &'a [BusWindow]) -> Result<Self, Invalid> {
        if windows.is_empty()
            || windows.len() > 256
            || !windows.iter().any(|w| w.contains(base_bus))
        {
            return Err(Invalid::Root);
        }
        for (i, w) in windows.iter().enumerate() {
            if windows[..i]
                .iter()
                .any(|p| w.start <= p.end && p.start <= w.end)
            {
                return Err(Invalid::Root);
            }
        }
        Ok(Self {
            segment,
            base_bus,
            windows,
        })
    }
    pub fn windows(&self) -> &[BusWindow] {
        self.windows
    }
    fn contains(&self, bus: u8) -> bool {
        self.windows.iter().any(|w| w.contains(bus))
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub roots: usize,
    pub buses: usize,
    pub functions: usize,
    pub reads: usize,
    pub capabilities: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            roots: 16,
            buses: 256,
            functions: 65536,
            reads: 1_000_000,
            capabilities: 48,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub roots: usize,
    pub buses: usize,
    pub functions: usize,
    pub reads: usize,
    pub unconfigured_bridges: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<E> {
    Read(E),
    InvalidRoots,
    Limit,
    VisitorCapacity,
    UnsupportedHeader(u8),
    InvalidBridge,
    CapabilityPointer(u8),
    CapabilityCycle(u8),
    CapabilityOverlap(u8),
    InvalidCapability(u8),
    /// Configuration Request Retry Status needs owner-controlled retry/readiness policy.
    NotReady,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failure<E> {
    pub error: Error<E>,
    pub address: Option<Address>,
    pub completed: Summary,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bridge {
    pub primary: u8,
    pub secondary: u8,
    pub subordinate: u8,
}
impl Bridge {
    /// The endpoint resides directly on this bridge's secondary bus.
    pub fn directly_connects(self, root_bus: u8, endpoint_bus: u8) -> bool {
        self.primary == root_bus && self.secondary == endpoint_bus
            && self.secondary > self.primary && self.secondary <= self.subordinate
    }

    pub fn bus_register(self) -> u32 {
        u32::from(self.primary) | (u32::from(self.secondary) << 8)
            | (u32::from(self.subordinate) << 16)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarReference {
    pub bar: u8,
    pub offset: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Msix {
    pub table_size: u16,
    pub enabled: bool,
    pub function_mask: bool,
    pub table: BarReference,
    pub pba: BarReference,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtioCapability {
    pub cfg_type: u8,
    pub bar: u8,
    pub id: u8,
    pub offset: u64,
    pub length: u64,
    pub notify_multiplier: Option<u32>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapabilityKind {
    Other,
    Virtio(VirtioCapability),
    Msix(Msix),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capability {
    pub offset: u8,
    pub id: u8,
    pub next: u8,
    pub kind: CapabilityKind,
}
const EMPTY_CAP: Capability = Capability {
    offset: 0,
    id: 0,
    next: 0,
    kind: CapabilityKind::Other,
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Function {
    pub address: Address,
    pub vendor_id: u16,
    pub device_id: u16,
    pub revision: u8,
    pub class: u8,
    pub subclass: u8,
    pub programming_interface: u8,
    pub command: u16,
    pub status: u16,
    pub header_type: u8,
    pub multifunction: bool,
    pub subsystem: Option<(u16, u16)>,
    /// Raw register slots: a 64-bit BAR consumes two. Zero does not establish absence.
    /// No size, translation, mapping, or ownership can be inferred from these values.
    pub bars: [u32; 6],
    pub bar_count: u8,
    pub bridge: Option<Bridge>,
    capabilities: [Capability; 48],
    capability_count: usize,
}
impl Function {
    pub fn capabilities(&self) -> &[Capability] {
        &self.capabilities[..self.capability_count]
    }
    /// Modern non-transitional PCI ID mapping; not evidence the transport is usable.
    /// Transitional devices remain in inventory with subsystem IDs and capabilities.
    pub fn modern_virtio_device_type(&self) -> Option<u16> {
        (self.vendor_id == 0x1af4 && (0x1040..=0x107f).contains(&self.device_id))
            .then(|| self.device_id - 0x1040)
    }
}
struct Reader<'a, C: ConfigRead> {
    config: &'a mut C,
    limits: Limits,
    summary: Summary,
    address: Option<Address>,
}
impl<C: ConfigRead> Reader<'_, C> {
    fn read(&mut self, a: Address, o: usize, w: Width) -> Result<u32, Error<C::Error>> {
        self.address = Some(a);
        if self.summary.reads >= self.limits.reads {
            return Err(Error::Limit);
        }
        self.summary.reads += 1;
        self.config
            .read(a, o, w)
            .map_err(Error::Read)
            .map(|v| match w {
                Width::U8 => v & 0xff,
                Width::U16 => v & 0xffff,
                Width::U32 => v,
            })
    }
    fn function(&mut self, a: Address) -> Result<Option<Function>, Error<C::Error>> {
        let ids = self.read(a, 0, Width::U32)?;
        if ids as u16 == 0xffff {
            return Ok(None);
        }
        if ids as u16 == 1 {
            return Err(Error::NotReady);
        }
        if self.summary.functions >= self.limits.functions {
            return Err(Error::Limit);
        }
        let header = self.read(a, 0xe, Width::U8)? as u8;
        let kind = header & 0x7f;
        if kind > 1 {
            return Err(Error::UnsupportedHeader(kind));
        }
        let class = self.read(a, 8, Width::U32)?;
        let mut f = Function {
            address: a,
            vendor_id: ids as u16,
            device_id: (ids >> 16) as u16,
            revision: class as u8,
            class: (class >> 24) as u8,
            subclass: (class >> 16) as u8,
            programming_interface: (class >> 8) as u8,
            command: self.read(a, 4, Width::U16)? as u16,
            status: self.read(a, 6, Width::U16)? as u16,
            header_type: kind,
            multifunction: header & 0x80 != 0,
            subsystem: None,
            bars: [0; 6],
            bar_count: if kind == 0 { 6 } else { 2 },
            bridge: None,
            capabilities: [EMPTY_CAP; 48],
            capability_count: 0,
        };
        for i in 0..f.bar_count as usize {
            f.bars[i] = self.read(a, 0x10 + 4 * i, Width::U32)?;
        }
        if kind == 0 {
            let s = self.read(a, 0x2c, Width::U32)?;
            f.subsystem = Some((s as u16, (s >> 16) as u16));
        } else {
            if f.class != 6 || f.subclass != 4 {
                return Err(Error::InvalidBridge);
            }
            let b = self.read(a, 0x18, Width::U32)?;
            f.bridge = Some(Bridge {
                primary: b as u8,
                secondary: (b >> 8) as u8,
                subordinate: (b >> 16) as u8,
            });
        }
        if f.status & 0x10 != 0 {
            self.capabilities(&mut f)?;
        }
        Ok(Some(f))
    }
    fn capabilities(&mut self, f: &mut Function) -> Result<(), Error<C::Error>> {
        let a = f.address;
        let mut p = self.read(a, 0x34, Width::U8)? as u8;
        let mut seen = [false; 256];
        let mut occupied = [false; 256];
        while p != 0 {
            let o = p as usize;
            if p < 0x40 || p & 3 != 0 {
                return Err(Error::CapabilityPointer(p));
            }
            if seen[o] {
                return Err(Error::CapabilityCycle(p));
            }
            if occupied[o] {
                return Err(Error::CapabilityOverlap(p));
            }
            if f.capability_count >= self.limits.capabilities.min(48) {
                return Err(Error::Limit);
            }
            seen[o] = true;
            let id = self.read(a, o, Width::U8)? as u8;
            let next = self.read(a, o + 1, Width::U8)? as u8;
            let mut size = 2;
            let mut kind = CapabilityKind::Other;
            if id == 0x11 {
                size = 12;
                if o + size > 256 {
                    return Err(Error::InvalidCapability(p));
                }
                let control = self.read(a, o + 2, Width::U16)? as u16;
                let table = self.read(a, o + 4, Width::U32)?;
                let pba = self.read(a, o + 8, Width::U32)?;
                if table & 7 >= f.bar_count as u32 || pba & 7 >= f.bar_count as u32 {
                    return Err(Error::InvalidCapability(p));
                }
                kind = CapabilityKind::Msix(Msix {
                    table_size: (control & 0x7ff) + 1,
                    enabled: control & 0x8000 != 0,
                    function_mask: control & 0x4000 != 0,
                    table: BarReference {
                        bar: (table & 7) as u8,
                        offset: table & !7,
                    },
                    pba: BarReference {
                        bar: (pba & 7) as u8,
                        offset: pba & !7,
                    },
                });
            } else if id == 9 && f.vendor_id == 0x1af4 && (0x1000..=0x107f).contains(&f.device_id) {
                size = self.read(a, o + 2, Width::U8)? as usize;
                if size < 4 || o + size > 256 {
                    return Err(Error::InvalidCapability(p));
                }
                let cfg_type = self.read(a, o + 3, Width::U8)? as u8;
                // Unknown and vendor-data types are retained as Other, never decoded as BAR regions.
                if (1..=5).contains(&cfg_type) || cfg_type == 8 {
                    let minimum = match cfg_type {
                        2 | 5 => 20,
                        8 => 24,
                        _ => 16,
                    };
                    if size < minimum {
                        return Err(Error::InvalidCapability(p));
                    }
                    let bar = self.read(a, o + 4, Width::U8)? as u8;
                    // Reserved BAR numbers must be ignored by virtio drivers.
                    if bar < 6 {
                        let mut v = VirtioCapability {
                            cfg_type,
                            bar,
                            id: self.read(a, o + 5, Width::U8)? as u8,
                            offset: self.read(a, o + 8, Width::U32)? as u64,
                            length: self.read(a, o + 12, Width::U32)? as u64,
                            notify_multiplier: None,
                        };
                        if cfg_type == 2 {
                            v.notify_multiplier = Some(self.read(a, o + 16, Width::U32)?);
                        }
                        if cfg_type == 8 {
                            v.offset |= (self.read(a, o + 16, Width::U32)? as u64) << 32;
                            v.length |= (self.read(a, o + 20, Width::U32)? as u64) << 32;
                        }
                        if v.offset.checked_add(v.length).is_none() {
                            return Err(Error::InvalidCapability(p));
                        }
                        kind = CapabilityKind::Virtio(v);
                    }
                }
            }
            if occupied[o..o + size].iter().any(|v| *v) {
                return Err(Error::CapabilityOverlap(p));
            }
            occupied[o..o + size].fill(true);
            f.capabilities[f.capability_count] = Capability {
                offset: p,
                id,
                next,
                kind,
            };
            f.capability_count += 1;
            p = next;
        }
        Ok(())
    }
}
#[derive(Clone, Copy)]
struct BusTask {
    bus: u8,
    low: u8,
    high: u8,
}
/// Scan supplied roots and firmware-configured type-1 bridges. No writes or allocation.
/// All roots are checked for overlap before reads. Function zero gates conventional
/// multifunction probing. No blind scan of every root-window bus.
/// On Err, callbacks already delivered remain valid *partial* inventory; the failing
/// function is not delivered. Even Ok only covers this conventional configured
/// topology, not ARI, SR-IOV VFs, CardBus, hotplug, or extended capabilities.
/// Summary roots/buses count started roots/buses; functions counts delivered entries;
/// reads counts attempted reads. Unconfigured (secondary=subordinate=0) bridges are
/// reported but not traversed. An empty root slice is an empty scan, not platform proof.
pub fn enumerate<C: ConfigRead>(
    config: &mut C,
    roots: &[Root<'_>],
    limits: Limits,
    mut visit: impl FnMut(&Function),
) -> Result<Summary, Failure<C::Error>> {
    try_enumerate(config, roots, limits, |function| { visit(function); Ok(()) })
}

/// As enumerate, stopping before counting a record the receiver cannot store.
pub fn try_enumerate<C: ConfigRead>(
    config: &mut C,
    roots: &[Root<'_>],
    limits: Limits,
    mut visit: impl FnMut(&Function) -> Result<(), Error<C::Error>>,
) -> Result<Summary, Failure<C::Error>> {
    let mut r = Reader {
        config,
        limits,
        summary: Summary::default(),
        address: None,
    };
    let result = (|| {
        if roots.len() > limits.roots {
            return Err(Error::Limit);
        }
        for (i, root) in roots.iter().enumerate() {
            // Public segment/base_bus may have been changed since construction.
            if !root.contains(root.base_bus) {
                return Err(Error::InvalidRoots);
            }
            for prior in &roots[..i] {
                if prior.segment == root.segment
                    && root.windows.iter().any(|w| {
                        prior
                            .windows
                            .iter()
                            .any(|p| w.start <= p.end && p.start <= w.end)
                    })
                {
                    return Err(Error::InvalidRoots);
                }
            }
        }
        for root in roots {
            r.summary.roots += 1;
            let mut queue = [BusTask {
                bus: 0,
                low: 0,
                high: 0,
            }; 256];
            let mut head = 0;
            let mut tail = 1;
            queue[0] = BusTask {
                bus: root.base_bus,
                low: 0,
                high: 255,
            };
            let mut scheduled = [false; 256];
            scheduled[root.base_bus as usize] = true;
            while head < tail {
                let task = queue[head];
                head += 1;
                if r.summary.buses >= limits.buses {
                    return Err(Error::Limit);
                }
                r.summary.buses += 1;
                let mut siblings = [false; 256];
                for device in 0..32 {
                    let mut functions = 1;
                    let mut function = 0;
                    while function < functions {
                        let a = Address {
                            segment: root.segment,
                            bus: task.bus,
                            device,
                            function,
                        };
                        if let Some(f) = r.function(a)? {
                            if function == 0 && f.multifunction {
                                functions = 8;
                            }
                            if let Some(b) = f.bridge {
                                if b.secondary == 0 && b.subordinate == 0 {
                                    r.summary.unconfigured_bridges += 1;
                                } else {
                                    if b.primary != task.bus
                                        || b.secondary > b.subordinate
                                        || b.secondary < task.low
                                        || b.subordinate > task.high
                                        || (b.secondary <= task.bus && task.bus <= b.subordinate)
                                    {
                                        return Err(Error::InvalidBridge);
                                    }
                                    for bus in b.secondary..=b.subordinate {
                                        if !root.contains(bus)
                                            || siblings[bus as usize]
                                            || scheduled[bus as usize]
                                        {
                                            return Err(Error::InvalidBridge);
                                        }
                                    }
                                    siblings[b.secondary as usize..=b.subordinate as usize]
                                        .fill(true);
                                    if tail == queue.len() {
                                        return Err(Error::Limit);
                                    }
                                    scheduled[b.secondary as usize] = true;
                                    queue[tail] = BusTask {
                                        bus: b.secondary,
                                        low: b.secondary,
                                        high: b.subordinate,
                                    };
                                    tail += 1;
                                }
                            }
                            visit(&f)?;
                            r.summary.functions += 1;
                        }
                        function += 1;
                    }
                }
            }
        }
        Ok(())
    })();
    result.map(|()| r.summary).map_err(|error| Failure {
        error,
        address: r.address,
        completed: r.summary,
    })
}
