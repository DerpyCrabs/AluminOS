//! Bounded ACPI evidence for a future native DMA domain; never DMA authority.
//! No physical or bus address constructor, hardware access, allocation or AML.
//! See ADR 0028 for the required paired architecture admission and owned mapping.
#![forbid(unsafe_code)]

use crate::pci::{DmaTables, ResourceKind, Window};

pub const MAX_TABLE_BYTES: usize = 65536;
pub const MAX_NODES: usize = 64;
pub const MAX_MAPPINGS: usize = 64;
pub const MAX_WINDOWS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmaError {
    Table,
    Bounds,
    Capacity,
    UnsupportedGraph,
    RemappingPresent,
    Ambiguous,
    Requester,
    Coherence,
    AddressWidth,
}

/// Numeric inputs, not attestations. The caller must match the requester to its
/// actual namespace root and authorized bus range (not merely MCFG coverage).
/// `local_dma` is exactly PciRoot::dma_windows(): absence is not identity.
/// `address_bits` is an optional independently obtained root address limit,
/// not the CPU PA width or the device's negotiated DMA mask.
#[derive(Clone, Copy)]
pub struct RootInput<'a> {
    pub segment: u16,
    pub first_bus: u8,
    pub last_bus: u8,
    pub requester_id: u16,
    pub cca: Option<bool>,
    pub address_bits: Option<u8>,
    pub local_dma: Option<&'a [Window]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coherence {
    Unspecified,
    FirmwareCoherent,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Translation {
    LocalDmaAbsent,
    /// Validated local windows only; neither ancestor composition nor an address.
    LocalWindows {
        count: u8,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItsRoute {
    pub its_identifier: u32,
    /// Interrupt DeviceID, NOT a memory address or necessarily the PCI RID.
    pub device_id: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topology {
    NoRemappingTableReported,
    ItsOnly(ItsRoute),
    IntelTranslationDisabled,
    IntelSecondLevel,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamespaceObligation {
    ResolveAncestorDmaAndEffectiveCca,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchitectureObligation {
    /// Establish the actual requester memory path, effective coherency, address
    /// aperture and cache attributes from architecture/platform control state.
    EstablishMemoryPathAndCachePolicy,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MappingObligation {
    RetainOwnedPagesAndEnforceDeviceAddressLimit,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingObligations {
    pub namespace: NamespaceObligation,
    pub architecture: ArchitectureObligation,
    pub mapping: MappingObligation,
}
impl PendingObligations {
    pub const REQUIRED: Self = Self {
        namespace: NamespaceObligation::ResolveAncestorDmaAndEffectiveCca,
        architecture: ArchitectureObligation::EstablishMemoryPathAndCachePolicy,
        mapping: MappingObligation::RetainOwnedPagesAndEnforceDeviceAddressLimit,
    };
}
/// Successful evidence validation is still pending admission, on BOTH targets.
/// Public numeric fields deliberately cannot be used as a capability/token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingDomain {
    pub segment: u16,
    pub requester_id: u16,
    pub topology: Topology,
    pub translation: Translation,
    pub coherence: Coherence,
    pub address_bits: Option<u8>,
    pub obligations: PendingObligations,
}

pub fn evaluate(root: RootInput<'_>, tables: DmaTables<'_>) -> Result<PendingDomain, DmaError> {
    if root.first_bus > root.last_bus
        || (root.requester_id >> 8) < root.first_bus as u16
        || (root.requester_id >> 8) > root.last_bus as u16
    {
        return Err(DmaError::Requester);
    }
    if root.address_bits.is_some_and(|n| n == 0 || n > 64) {
        return Err(DmaError::AddressWidth);
    }
    // Presence vetoes this direct-only implementation, even if another table
    // offers an ITS route. These headers are checked, not remapping scopes.
    for (bytes, signature) in [(tables.dmar, b"DMAR"), (tables.viot, b"VIOT")] {
        if let Some(bytes) = bytes {
            header(bytes, signature, 48)?;
            return Err(DmaError::RemappingPresent);
        }
    }
    let (topology, iort_bits, iort_coherent) = match tables.iort {
        Some(bytes) => iort(bytes, root.segment, root.requester_id)?,
        None => (Topology::NoRemappingTableReported, None, None),
    };
    if root.cca == Some(false) || iort_coherent == Some(false) {
        return Err(DmaError::Coherence);
    }
    let address_bits = match (root.address_bits, iort_bits) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let translation = match root.local_dma {
        None => Translation::LocalDmaAbsent,
        Some(windows) => {
            if windows.len() > MAX_WINDOWS {
                return Err(DmaError::Capacity);
            }
            if windows.is_empty() {
                return Err(DmaError::Bounds);
            }
            for (i, w) in windows.iter().enumerate() {
                let (bus_end, cpu_start, cpu_end) = window_bounds(w)?;
                if address_bits.is_some_and(|bits| bits < 64 && bus_end > (1u64 << bits)) {
                    return Err(DmaError::AddressWidth);
                }
                for p in &windows[..i] {
                    let (p_bus_end, p_cpu_start, p_cpu_end) = window_bounds(p)?;
                    if (w.bus_start < p_bus_end && p.bus_start < bus_end)
                        || (cpu_start < p_cpu_end && p_cpu_start < cpu_end)
                    {
                        return Err(DmaError::Ambiguous);
                    }
                }
            }
            Translation::LocalWindows {
                count: windows.len() as u8,
            }
        }
    };
    Ok(PendingDomain {
        segment: root.segment,
        requester_id: root.requester_id,
        topology,
        translation,
        coherence: if root.cca == Some(true) || iort_coherent == Some(true) {
            Coherence::FirmwareCoherent
        } else {
            Coherence::Unspecified
        },
        address_bits,
        obligations: PendingObligations::REQUIRED,
    })
}
fn window_bounds(w: &Window) -> Result<(u64, u64, u64), DmaError> {
    if w.kind != ResourceKind::Memory || w.length == 0 {
        return Err(DmaError::Bounds);
    }
    let bus_end = w.bus_start.checked_add(w.length).ok_or(DmaError::Bounds)?;
    let cpu_start = w
        .bus_start
        .checked_add(w.translation)
        .ok_or(DmaError::Bounds)?;
    let cpu_end = cpu_start.checked_add(w.length).ok_or(DmaError::Bounds)?;
    Ok((bus_end, cpu_start, cpu_end))
}
fn u32_at(b: &[u8], p: usize) -> u32 {
    u32::from_le_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]])
}
fn header(b: &[u8], signature: &[u8; 4], minimum: usize) -> Result<(), DmaError> {
    if b.len() > MAX_TABLE_BYTES {
        return Err(DmaError::Capacity);
    }
    if b.len() < minimum
        || &b[..4] != signature
        || u32_at(b, 4) as usize != b.len()
        || b.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)) != 0
    {
        return Err(DmaError::Table);
    }
    Ok(())
}
#[derive(Clone, Copy)]
struct Node {
    offset: usize,
    len: usize,
}
const EMPTY: Node = Node { offset: 0, len: 0 };

// Supported DEN0049 E.b subset: IORT rev 3, RC rev 3 and ITS rev 1.
// All nodes and edges are checked, including nodes not selected by this RID.
// Other versions/types fail closed instead of assuming compatible semantics.
fn iort(
    b: &[u8],
    segment: u16,
    rid: u16,
) -> Result<(Topology, Option<u8>, Option<bool>), DmaError> {
    header(b, b"IORT", 48)?;
    if b[8] != 3 || u32_at(b, 44) != 0 {
        return Err(DmaError::UnsupportedGraph);
    }
    let count = u32_at(b, 36) as usize;
    if count > MAX_NODES {
        return Err(DmaError::Capacity);
    }
    if count == 0 || u32_at(b, 40) != 48 {
        return Err(DmaError::Bounds);
    }
    let mut nodes = [EMPTY; MAX_NODES];
    let mut offset = 48;
    for i in 0..count {
        let rest = b.get(offset..).ok_or(DmaError::Bounds)?;
        if rest.len() < 16 {
            return Err(DmaError::Bounds);
        }
        let len = u16::from_le_bytes([rest[1], rest[2]]) as usize;
        if len < 16 || len > rest.len() {
            return Err(DmaError::Bounds);
        }
        if nodes[..i]
            .iter()
            .any(|n| u32_at(b, n.offset + 4) == u32_at(rest, 4))
        {
            return Err(DmaError::Ambiguous);
        }
        nodes[i] = Node { offset, len };
        offset += len;
    }
    if offset != b.len() {
        return Err(DmaError::Bounds);
    }
    let nodes = &nodes[..count];
    // Validate payload extents before interpreting references into other nodes.
    for node in nodes {
        let n = &b[node.offset..node.offset + node.len];
        match n[0] {
            0 => {
                if n[3] != 1
                    || n.len() != 24
                    || u32_at(n, 8) != 0
                    || u32_at(n, 12) != 0
                    || u32_at(n, 16) != 1
                {
                    return Err(DmaError::UnsupportedGraph);
                }
                // Multiple ITS groups may exist; identifiers must be unique.
                for prior in nodes.iter().take_while(|p| p.offset != node.offset) {
                    if b[prior.offset] == 0
                        && prior.len >= 24
                        && u32_at(b, prior.offset + 20) == u32_at(n, 20)
                    {
                        return Err(DmaError::Ambiguous);
                    }
                }
            }
            2 => {
                if n.len() < 36 || n[3] != 3 {
                    return Err(DmaError::UnsupportedGraph);
                }
                let maps = u32_at(n, 8) as usize;
                if maps > MAX_MAPPINGS {
                    return Err(DmaError::Capacity);
                }
                if maps == 0 || u32_at(n, 12) != 36 || n.len() != 36 + maps * 20 {
                    return Err(DmaError::Bounds);
                }
                // CCA is distinct from CPM (bit 0) and DACS (bit 1).
                if u32_at(n, 16) > 1
                    || n[20] & !0xf != 0
                    || n[21..23] != [0, 0]
                    || n[23] & !3 != 0
                    || u32_at(n, 24) != 0
                    || u32_at(n, 28) > u16::MAX as u32
                    || n[33..36] != [0, 0, 0]
                {
                    return Err(DmaError::UnsupportedGraph);
                }
                if (u32_at(n, 16) == 1 && n[23] & 1 == 0) || (u32_at(n, 16) == 0 && n[23] & 3 == 3)
                {
                    return Err(DmaError::Coherence);
                }
                if n[32] == 0 || n[32] > 64 {
                    return Err(DmaError::AddressWidth);
                }
                // Multiple RC nodes per segment are legal in later revisions,
                // but are intentionally not supported by this bounded subset.
                for prior in nodes.iter().take_while(|p| p.offset != node.offset) {
                    if b[prior.offset] == 2
                        && prior.len >= 36
                        && u32_at(b, prior.offset + 28) == u32_at(n, 28)
                    {
                        return Err(DmaError::Ambiguous);
                    }
                }
            }
            _ => return Err(DmaError::UnsupportedGraph),
        }
    }
    let mut selected = None;
    for node in nodes {
        let n = &b[node.offset..node.offset + node.len];
        if n[0] != 2 {
            continue;
        }
        for (i, m) in n[36..].chunks_exact(20).enumerate() {
            let start = u32_at(m, 0);
            // Number of IDs is the inclusive delta, not a cardinality.
            let end = start.checked_add(u32_at(m, 4)).ok_or(DmaError::Bounds)?;
            if end > u16::MAX as u32 || u32_at(m, 16) != 0 {
                return Err(DmaError::UnsupportedGraph);
            }
            u32_at(m, 8)
                .checked_add(u32_at(m, 4))
                .ok_or(DmaError::Bounds)?;
            for p in n[36..36 + i * 20].chunks_exact(20) {
                if start <= u32_at(p, 0) + u32_at(p, 4) && u32_at(p, 0) <= end {
                    return Err(DmaError::Ambiguous);
                }
            }
            let target = nodes
                .iter()
                .find(|p| p.offset == u32_at(m, 12) as usize)
                .ok_or(DmaError::Bounds)?;
            // Requiring a terminal ITS excludes cycles and memory-remapping
            // nodes. ITS identifiers are not memory-translation evidence.
            if b[target.offset] != 0 {
                return Err(DmaError::UnsupportedGraph);
            }
            if u32_at(n, 28) == segment as u32 && start <= rid as u32 && rid as u32 <= end {
                if selected.is_some() {
                    return Err(DmaError::Ambiguous);
                }
                selected = Some((
                    Topology::ItsOnly(ItsRoute {
                        its_identifier: u32_at(b, target.offset + 20),
                        device_id: u32_at(m, 8) + (rid as u32 - start),
                    }),
                    Some(n[32]),
                    Some(u32_at(n, 16) == 1),
                ));
            }
        }
    }
    selected.ok_or(DmaError::Requester)
}

/// Firmware location of the unit covering a PCI endpoint on a root bus.
/// This is discovery metadata; callers must separately admit the MMIO region.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RemappingUnit {
    pub register_base: u64,
    pub register_bytes: u64,
    pub host_address_bits: u8,
}

pub fn dmar_root_endpoint(table: &[u8], segment: u16, bus: u8, device: u8, function: u8)
    -> Result<RemappingUnit, DmaError>
{
    dmar_endpoint(table, segment, bus, &[[device, function]])
}

/// Resolve the complete PCI path, including DRHD sub-hierarchy scopes.
pub fn dmar_endpoint(table: &[u8], segment: u16, start_bus: u8, path: &[[u8; 2]])
    -> Result<RemappingUnit, DmaError>
{
    header(table, b"DMAR", 48)?;
    if path.is_empty() || path.iter().any(|p| p[0] >= 32 || p[1] >= 8) { return Err(DmaError::Requester); }
    let bits = table[36].checked_add(1).filter(|n| *n <= 64).ok_or(DmaError::AddressWidth)?;
    let mut explicit = None;
    let mut default = None;
    let mut rest = &table[48..];
    while !rest.is_empty() {
        if rest.len() < 4 { return Err(DmaError::Bounds); }
        let length = usize::from(u16::from_le_bytes([rest[2], rest[3]]));
        if length < 4 || length > rest.len() { return Err(DmaError::Bounds); }
        let (record, next) = rest.split_at(length);
        rest = next;
        if record[..2] != [0, 0] { continue; }
        if length < 16 { return Err(DmaError::Bounds); }
        if u16::from_le_bytes([record[6], record[7]]) != segment { continue; }
        let base = u64::from_le_bytes(record[8..16].try_into().unwrap());
        let bytes = 4096u64 << (record[5] & 15);
        if base == 0 || base % 4096 != 0 || base.checked_add(bytes).is_none() {
            return Err(DmaError::Table);
        }
        let unit = RemappingUnit { register_base: base, register_bytes: bytes, host_address_bits: bits };
        if record[4] & 1 != 0 && default.replace(unit).is_some() { return Err(DmaError::Ambiguous); }
        let mut scopes = &record[16..];
        while !scopes.is_empty() {
            if scopes.len() < 6 { return Err(DmaError::Bounds); }
            let size = usize::from(scopes[1]);
            if size < 6 || size > scopes.len() { return Err(DmaError::Bounds); }
            let (scope, remaining) = scopes.split_at(size);
            scopes = remaining;
            if !matches!(scope[0], 1 | 2) { continue; }
            if size < 8 || size % 2 != 0 || scope[6..].chunks_exact(2).any(|p| p[0]>=32 || p[1]>=8) {
                return Err(DmaError::Table);
            }
            let depth = (size - 6) / 2;
            if scope[5] == start_bus && depth <= path.len()
                && (if scope[0] == 1 { depth == path.len() } else { depth < path.len() })
                && scope[6..].chunks_exact(2).zip(path).all(|(a,b)| a == b)
                && explicit.replace(unit).is_some() { return Err(DmaError::Ambiguous); }
        }
    }
    explicit.or(default).ok_or(DmaError::Requester)
}
