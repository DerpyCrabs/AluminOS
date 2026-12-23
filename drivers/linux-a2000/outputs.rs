// SPDX-License-Identifier: GPL-2.0
//! GA106 display discovery over Nova's GSP queue. Layouts are from NVIDIA
//! open-gpu-kernel-modules 615.78.08 ctrl0073system.h, ctrl0073dfp.h and
//! ctrl0073specific.h. AluminOS rpc.derp uses 32-byte ALLOC and 40-byte
//! CONTROL headers after the transport and RPC envelope.
#![forbid(unsafe_code)]

const ALLOC: usize = 32;
pub(crate) const CONTROL: usize = 40;
const GET_CAPS_V2: u32 = 0x730101;
const CROSS_BAR_SUPPORTED: u8 = 0x08; // byte 1 of capsTbl
const ASSIGN_SOR: u32 = 0x731152;
const GET_SUPPORTED: u32 = 0x730107;
const GET_CONNECT_STATE: u32 = 0x730108;
const GET_EDID_V2: u32 = 0x730245;
const DFP_GET_INFO: u32 = 0x731140;
const DFP_GET_DONGLE: u32 = 0x731142;
const GET_PCLK_LIMIT: u32 = 0x73028a;
const OR_GET_INFO: u32 = 0x73028b;
const RAW: u32 = 1 << 1;
const EDID_MAX: usize = 2048;

/// Size of reusable heap storage, excluding Nova's RPC and transport headers.
pub(crate) const BUFFER_SIZE: usize = CONTROL + 16 + EDID_MAX;

/// RPC opcodes on the 615.78.08 command queue.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub(crate) enum Function {
    /// NV_VGPU_MSG_FUNCTION_GSP_RM_ALLOC.
    Alloc = 103,
    /// NV_VGPU_MSG_FUNCTION_GSP_RM_CONTROL.
    Control = 76,
    /// NV_VGPU_MSG_FUNCTION_FREE.
    Free = 10,
}

/// Aborts a probe. The client must be released before another probe.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    /// Insufficient scratch storage.
    Buffer,
    /// Queue error, including a reply of a different length.
    Transport,
    /// The returned client, object, operation, size or display did not match.
    Reply,
    /// Non-zero RM status with the class, control command or handle that failed.
    Status(u32, u32),
    /// No supported outputs, or an unexpected connected bit.
    Mask,
    /// EDID length, header, extension count or checksum mismatch.
    Edid(u32),
    /// Unsupported DFP signal or dual-mode adapter.
    Signal(u32),
    /// Missing or overflowing OR or adapter clock limit.
    Clock(u32),
    /// Inconsistent, conflicting or missing single-stream SOR routing.
    Route(u32),
}

/// The transport owns the RPC envelope, sequence and queue synchronization.
pub(crate) trait Transport {
    /// Replace the entire payload with a matched reply of exactly the same length.
    fn exchange(&mut self, function: Function, payload: &mut [u8]) -> Result<(), Error>;
}

/// Each bit is one NV0073 display ID. No cable attached is a valid result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Masks {
    /// Static set of outputs.
    pub supported: u32,
    /// Present outputs when sampled.
    pub connected: u32,
    /// Whether the SOR crossbar (`ASSIGN_SOR`) is supported.
    pub crossbar: bool,
}

/// Physical signalling reported by the DFP object.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Signal {
    /// Native TMDS or dual-mode DisplayPort.
    Tmds,
    /// Native DisplayPort.
    DisplayPort,
}

/// NV0073 properties with an independently verified, temporary SOR route.
/// Reacquire the route when performing a modeset, since inactive SORs can move.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Caps {
    /// Physical signal.
    pub(crate) signal: Signal,
    /// Output resource type (2 for SOR).
    pub(crate) resource_type: u32,
    /// SOR index observed during this probe.
    pub(crate) resource_index: u32,
    /// NV0073_CTRL_SPECIFIC_OR_PROTOCOL.
    pub(crate) protocol: u32,
    /// VBIOS display configuration block entry.
    pub(crate) dcb_index: u32,
    /// OR and dual-mode adapter ceiling. DP link capacity is checked separately.
    pub(crate) max_pixel_hz: u32,
    /// Dual-mode adapter flags, zero for native DP.
    pub(crate) dongle_flags: u32,
    /// Raw adapter limit in Hz, zero when unavailable.
    pub(crate) dongle_clock_hz: u32,
}

// A dedicated short-lived kernel client, serialized at probe time. Keep
// its handles separate from user allocations and GSP's internal client.
pub(crate) const CLIENT: u32 = 0xc1000001;
pub(crate) const DEVICE: u32 = 0xc1000080;
pub(crate) const DISPLAY: u32 = 0xc1000073;

// (parent, handle, class, allocation parameter bytes) in dependency order.
pub(crate) const OBJECTS: [(u32, u32, u32, usize); 5] = [
    (0, CLIENT, 0, 120),
    (CLIENT, DEVICE, 0x80, 56),
    (DEVICE, 0xc1002080, 0x2080, 4),
    (DEVICE, DISPLAY, 0x73, 0),
    // Use default head/SOR counts. A zeroed explicit topology is invalid on GA106.
    (DEVICE, 0xc100c670, 0xc670, 0),
];

fn get(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn put(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

// Every call site supplies a fixed-size slice of the preflighted scratch buffer.
// Only parameter bytes may change, except for the status word in the header.
fn call(
    queue: &mut impl Transport,
    function: Function,
    operation: u32,
    data: &mut [u8],
) -> Result<(), Error> {
    let (header, status) = match function {
        Function::Alloc => (ALLOC, 16),
        Function::Control => (CONTROL, 12),
        Function::Free => (16, 12),
    };
    let mut expected = [0; CONTROL];
    expected[..header].copy_from_slice(&data[..header]);
    queue.exchange(function, data)?;
    if data[..status] != expected[..status] {
        return Err(Error::Reply);
    }
    let code = get(data, status);
    if code != 0 {
        return Err(Error::Status(operation, code));
    }
    // R615 writes CONTROL result metadata at byte 24 (including
    // GET_FB_REGION_INFO). This word is not part of the object identity.
    if function == Function::Control {
        expected[24..28].copy_from_slice(&data[24..28]);
    }
    if data[status + 4..header] != expected[status + 4..header] {
        return Err(Error::Reply);
    }
    Ok(())
}

/// Allocate the context or DMA channel from validated, fixed-size parameters.
pub(crate) fn child(
    queue: &mut impl Transport,
    parent: u32,
    handle: u32,
    class: u32,
    params: &[u8],
) -> Result<(), Error> {
    allocate_child(queue, parent, handle, class, params).map(|_| ())
}

/// Return only the class-specific caps word after checking the GSP
/// reply's status, object identity and allocation length in call().
pub(crate) fn allocate_child(
    queue: &mut impl Transport,
    parent: u32,
    handle: u32,
    class: u32,
    params: &[u8],
) -> Result<u32, Error> {
    let max = match class {
        0x90f1 => 56,  // NV_VASPACE_ALLOCATION_PARAMETERS
        0xc56f => 376, // NV_CHANNEL_ALLOC_PARAMS
        _ => 40,
    };
    if params.len() > max {
        return Err(Error::Buffer);
    }
    let mut buffer = [0; ALLOC + 376];
    let data = buffer
        .get_mut(..ALLOC + params.len())
        .ok_or(Error::Buffer)?;
    put(data, 0, CLIENT);
    put(data, 4, parent);
    put(data, 8, handle);
    put(data, 12, class);
    put(data, 20, params.len() as u32);
    data[ALLOC..].copy_from_slice(params);
    call(queue, Function::Alloc, class, data)?;
    Ok(match (class, params.len()) {
        (0x9072, 12) => get(data, ALLOC + 8), // NV9072_ALLOCATION_PARAMETERS
        (0x902d | 0xa140 | 0xc797 | 0xc7c0, 16) => get(data, ALLOC + 12), // NV_GR_ALLOCATION_PARAMETERS
        _ => 0,
    })
}

/// These subdevice controls start with a DMA descriptor, not a subdevice index.
pub(crate) fn configure(queue: &mut impl Transport, cmd: u32, params: &[u8]) -> Result<(), Error> {
    let mut buffer = [0; CONTROL + 56];
    let data = buffer
        .get_mut(..CONTROL + params.len())
        .ok_or(Error::Buffer)?;
    put(data, 0, CLIENT);
    put(data, 4, 0xc1002080);
    put(data, 8, cmd);
    put(data, 16, params.len() as u32);
    data[CONTROL..].copy_from_slice(params);
    call(queue, Function::Control, cmd, data)
}

pub(crate) fn allocate(
    queue: &mut impl Transport,
    scratch: &mut [u8],
    index: usize,
) -> Result<(), Error> {
    let (parent, handle, class, bytes) = OBJECTS[index];
    let data = &mut scratch[..ALLOC + bytes];
    data.fill(0);
    put(data, 0, CLIENT);
    put(data, 4, parent);
    put(data, 8, handle);
    put(data, 12, class);
    put(data, 20, bytes as u32);
    let params = &mut data[ALLOC..];
    match handle {
        CLIENT => {
            put(params, 0, CLIENT);
            put(params, 4, 1); // guest init
            params[8..12].copy_from_slice(b"nova");
        }
        DEVICE => put(params, 48, 2), // NV_DEVICE_ALLOCATION_VAMODE_MULTIPLE_VASPACES
        _ => {}
    }
    call(queue, Function::Alloc, class, data)
}

pub(crate) fn free(queue: &mut impl Transport, handle: u32) -> Result<(), Error> {
    let mut data = [0; 16];
    put(&mut data, 0, CLIENT);
    // hObjectParent is NV01_NULL_OBJECT for GSP FREE (vgpu/rpc.c).
    put(&mut data, 8, handle);
    call(queue, Function::Free, handle, &mut data)
}

fn control<'a>(
    queue: &mut impl Transport,
    scratch: &'a mut [u8],
    cmd: u32,
    bytes: usize,
    init: impl FnOnce(&mut [u8]),
) -> Result<&'a [u8], Error> {
    let data = &mut scratch[..CONTROL + bytes];
    data.fill(0);
    put(data, 0, CLIENT);
    put(data, 4, DISPLAY);
    put(data, 8, cmd);
    put(data, 16, bytes as u32);
    init(&mut data[CONTROL..]);
    call(queue, Function::Control, cmd, data)?;
    let result = &data[CONTROL..];
    // GET_CAPS_V2 consists solely of two output bytes, without subDeviceInstance.
    if cmd != GET_CAPS_V2 && get(result, 0) != 0 {
        return Err(Error::Reply);
    }
    Ok(result)
}

fn edid(id: u32, params: &[u8]) -> Result<&[u8], Error> {
    if get(params, 4) != id || get(params, 12) != RAW {
        return Err(Error::Reply);
    }
    let bytes = get(params, 8) as usize;
    let data = params[16..].get(..bytes).ok_or(Error::Edid(id))?;
    if bytes < 128
        || data[..8] != [0, 255, 255, 255, 255, 255, 255, 0]
        || bytes != (usize::from(data[126]) + 1) * 128
        || data
            .chunks_exact(128)
            .any(|block| block.iter().copied().fold(0, u8::wrapping_add) != 0)
    {
        return Err(Error::Edid(id));
    }
    Ok(data)
}

// NVKMS 615.78.08 nvkms-evo.c, nvAssignSOREvo: an idle SOR is immediately
// reusable unless its bit is excluded in a subsequent assignment. This probe
// never activates heads, so dropping the exclusion set releases the temporary
// reservations. ASSIGN_SOR with displayId=0 only queries the XBAR. There is
// no UNASSIGN control and 0x731153 reads the padlink mask.
#[derive(Default)]
struct Routes {
    excluded: u8,
    displays: [u32; 4],
}

impl Routes {
    fn assign(
        &self,
        queue: &mut impl Transport,
        scratch: &mut [u8],
        id: u32,
    ) -> Result<u32, Error> {
        let map = control(queue, scratch, ASSIGN_SOR, 80, |p| {
            put(p, 4, id);
            p[8] = self.excluded;
        })?;
        if get(map, 4) != id
            || map[8] != self.excluded
            || get(map, 12) != 0
            || get(map, 16) != 0
            || map[20] != 0
        {
            return Err(Error::Reply);
        }
        let mut selected = None;
        for (i, &previous) in self.displays.iter().enumerate() {
            let legacy = get(map, 24 + i * 4);
            let tagged = get(map, 40 + i * 8);
            let kind = get(map, 44 + i * 8);
            if legacy != tagged || (previous != 0 && (tagged & previous == 0 || kind != 1)) {
                return Err(Error::Route(id));
            }
            if tagged & id != 0 {
                if kind != 1 || previous != 0 || selected.is_some() {
                    return Err(Error::Route(id));
                }
                selected = Some(i as u32);
            }
        }
        selected.ok_or(Error::Route(id))
    }
}

fn capabilities(
    queue: &mut impl Transport,
    id: u32,
    crossbar: bool,
    routes: &mut Routes,
) -> Result<Caps, Error> {
    // Preserve the EDID in the caller's heap buffer throughout these queries.
    let mut scratch = [0; CONTROL + 80];
    fn query<'a>(
        queue: &mut impl Transport,
        scratch: &'a mut [u8],
        id: u32,
        cmd: u32,
        size: usize,
    ) -> Result<&'a [u8], Error> {
        let result = control(queue, scratch, cmd, size, |p| put(p, 4, id))?;
        if get(result, 4) != id {
            return Err(Error::Reply);
        }
        Ok(result)
    }

    let dfp = query(queue, &mut scratch, id, DFP_GET_INFO, 16)?;
    let (signal, dongle_flags, dongle_clock_hz) = match get(dfp, 8) & 7 {
        0 => {
            let dongle = query(queue, &mut scratch, id, DFP_GET_DONGLE, 16)?;
            (Signal::Tmds, get(dongle, 8), get(dongle, 12))
        }
        3 => (Signal::DisplayPort, 0, 0),
        _ => return Err(Error::Signal(id)),
    };

    let clocks = query(queue, &mut scratch, id, GET_PCLK_LIMIT, 20)?;
    // Without an SLI video bridge the relevant field is orPclkLimit, in kHz.
    let mut max_pixel_hz = get(clocks, 12).checked_mul(1000).ok_or(Error::Clock(id))?;
    if dongle_flags & 2 != 0 {
        let kind = (dongle_flags >> 4) & 0xf;
        let type_two = dongle_flags & 0x100 != 0;
        let adapter_hz = match (kind, type_two) {
            (0, _) | (1, false) => 165_000_000, // DVI or Type 1 HDMI
            (1, true) => dongle_clock_hz,
            _ => return Err(Error::Signal(id)),
        };
        max_pixel_hz = max_pixel_hz.min(adapter_hz);
    }
    if max_pixel_hz == 0 {
        return Err(Error::Clock(id));
    }

    let initial = query(queue, &mut scratch, id, OR_GET_INFO, 56)?;
    if get(initial, 12) != 2 || routes.excluded == 0xf {
        return Err(Error::Route(id));
    }
    let sor = if crossbar {
        routes.assign(queue, &mut scratch, id)?
    } else {
        get(initial, 8)
    };
    if sor >= 4 || routes.excluded & (1 << sor) != 0 {
        return Err(Error::Route(id));
    }
    let resource = query(queue, &mut scratch, id, OR_GET_INFO, 56)?;
    let protocol = get(resource, 16);
    if get(resource, 12) != 2
        || get(resource, 8) != sor
        || !matches!(
            (signal, protocol),
            (Signal::Tmds, 1 | 2 | 5) | (Signal::DisplayPort, 8 | 9)
        )
    {
        return Err(Error::Route(id));
    }
    routes.excluded |= 1 << sor;
    routes.displays[sor as usize] = id;
    Ok(Caps {
        signal,
        resource_type: get(resource, 12),
        resource_index: get(resource, 8),
        protocol,
        dcb_index: get(resource, 36),
        max_pixel_hz,
        dongle_flags,
        dongle_clock_hz,
    })
}

/// One pre-KMS probe, before userspace clients can race the display owner.
/// The callback may copy each valid raw EDID into connector storage. Publish
/// the snapshot only after successful discovery and release of the RM objects.
pub(crate) fn probe_with<T: Transport>(
    queue: &mut T,
    retain: bool,
    exercise: impl FnOnce(&mut T) -> Result<(), Error>,
    scratch: &mut [u8],
    mut monitor: impl FnMut(u32, &[u8], Caps),
) -> Result<Masks, Error> {
    if scratch.len() < BUFFER_SIZE {
        return Err(Error::Buffer);
    }
    let mut owned = 0;
    let mut result = (|| {
        for index in 0..OBJECTS.len() {
            allocate(queue, scratch, index)?;
            owned += 1;
        }
        let crossbar =
            control(queue, scratch, GET_CAPS_V2, 2, |_| {})?[1] & CROSS_BAR_SUPPORTED != 0;
        let mut routes = Routes::default();
        let supported = get(control(queue, scratch, GET_SUPPORTED, 12, |_| {})?, 4);
        if supported == 0 {
            return Err(Error::Mask);
        }
        let state = control(queue, scratch, GET_CONNECT_STATE, 16, |p| {
            put(p, 8, supported)
        })?;
        let connected = get(state, 8);
        if connected & !supported != 0 {
            return Err(Error::Mask);
        }
        let mut pending = connected;
        while pending != 0 {
            let id = 1 << pending.trailing_zeros();
            pending &= !id;
            let response = control(queue, scratch, GET_EDID_V2, 16 + EDID_MAX, |p| {
                put(p, 4, id);
                put(p, 8, EDID_MAX as u32);
                put(p, 12, RAW);
            })?;
            monitor(
                id,
                edid(id, response)?,
                capabilities(queue, id, crossbar, &mut routes)?,
            );
        }
        exercise(queue)?;
        Ok(Masks {
            supported,
            connected,
            crossbar,
        })
    })();
    if result.is_ok() && retain {
        return result;
    }
    for &(_, handle, _, _) in OBJECTS[..owned].iter().rev() {
        if let Err(e) = free(queue, handle) {
            if result.is_ok() {
                result = Err(e);
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(
        queue: &mut impl Transport,
        scratch: &mut [u8],
        monitor: impl FnMut(u32, &[u8], Caps),
    ) -> Result<Masks, Error> {
        probe_with(queue, false, |_| Ok(()), scratch, monitor)
    }

    #[test]
    fn gr_caps_come_from_the_validated_alloc_reply() {
        struct Reply(u32, u32);
        impl Transport for Reply {
            fn exchange(&mut self, f: Function, data: &mut [u8]) -> Result<(), Error> {
                assert_eq!(f, Function::Alloc);
                assert_eq!(get(data, 20), 16);
                assert_eq!(get(data, ALLOC + 12), 0);
                put(data, 8, self.0);
                put(data, 16, self.1);
                put(data, ALLOC + 12, 0x80000042);
                Ok(())
            }
        }
        let mut p = [0; 16];
        put(&mut p, 0, 2);
        put(&mut p, 8, 16);
        let alloc = |class, mut q| allocate_child(&mut q, 7, 9, class, &p);
        for class in [0x902d, 0xa140, 0xc797, 0xc7c0] {
            assert_eq!(alloc(class, Reply(9, 0)), Ok(0x80000042));
            assert_eq!(alloc(class, Reply(8, 0)), Err(Error::Reply));
            assert_eq!(alloc(class, Reply(9, 0x40)), Err(Error::Status(class, 0x40)));
        }
    }

    fn make_edid(data: &mut [u8]) {
        data.fill(0);
        data[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
        data[126] = (data.len() / 128 - 1) as u8;
        for (i, block) in data.chunks_exact_mut(128).enumerate() {
            if i != 0 {
                block[0] = 2;
            }
            block[127] = block.iter().copied().fold(0, u8::wrapping_sub);
        }
    }

    struct Fake {
        connected: u32,
        allocations: Vec<u32>,
        freed: Vec<u32>,
        fault: fn(Function, &mut [u8]),
        corrupt_edid_reply: Option<usize>,
        controls: Vec<u32>,
        dongle: (u32, u32),
        crossbar: bool,
        assigned: Vec<u32>,
    }

    impl Fake {
        fn new(connected: u32) -> Self {
            Self {
                connected,
                allocations: vec![],
                freed: vec![],
                fault: |_, _| {},
                corrupt_edid_reply: None,
                controls: vec![],
                dongle: (0, 0),
                crossbar: true,
                assigned: vec![],
            }
        }
    }

    impl Transport for Fake {
        fn exchange(&mut self, f: Function, p: &mut [u8]) -> Result<(), Error> {
            assert_eq!(get(p, 0), CLIENT);
            match f {
                Function::Alloc => {
                    let i = self.allocations.len();
                    assert_eq!(p.len(), 32 + [120, 56, 4, 0, 0][i]);
                    assert_eq!(get(p, 12), [0, 0x80, 0x2080, 0x73, 0xc670][i]);
                    assert_eq!(get(p, 4), [0, CLIENT, DEVICE, DEVICE, DEVICE][i]);
                    assert_eq!(get(p, 20) as usize, p.len() - 32);
                    if i == 0 {
                        assert_eq!(get(p, 32), CLIENT);
                        assert_eq!(get(p, 36), 1);
                        assert_eq!(&p[40..45], b"nova\0");
                    }
                    if i == 1 {
                        assert_eq!(get(p, 80), 2);
                    }
                    self.allocations.push(get(p, 8));
                }
                Function::Control => {
                    assert_eq!(get(p, 4), DISPLAY);
                    assert_eq!(get(p, 12), 0);
                    assert_eq!(get(p, 16) as usize, p.len() - 40);
                    assert_eq!(&p[20..40], &[0; 20]);
                    let cmd = get(p, 8);
                    let params = &mut p[40..];
                    if cmd != 0x730101 {
                        assert_eq!(get(params, 0), 0);
                    }
                    self.controls.push(cmd);
                    match cmd {
                        0x730101 => {
                            assert_eq!(params, &[0, 0]);
                            params[0] = 0xff;
                            params[1] = if self.crossbar { 8 } else { 0 };
                        }
                        0x731152 => {
                            assert!(self.crossbar);
                            assert_eq!(params.len(), 80);
                            let id = get(params, 4);
                            assert!(id.is_power_of_two() && id & self.connected != 0);
                            assert_eq!(params[8], (1 << self.assigned.len()) - 1);
                            assert!(params[9..].iter().all(|b| *b == 0));
                            self.assigned.push(id);
                            for (i, &display) in self.assigned.iter().enumerate() {
                                put(params, 24 + i * 4, display);
                                put(params, 40 + i * 8, display);
                                put(params, 44 + i * 8, 1);
                            }
                        }
                        0x730107 => {
                            assert_eq!(params.len(), 12);
                            put(params, 4, 0x80000007);
                        }
                        0x730108 => {
                            assert_eq!(params.len(), 16);
                            assert_eq!(get(params, 8), 0x80000007);
                            put(params, 8, self.connected);
                        }
                        0x730245 => {
                            assert_eq!(params.len(), 2064);
                            assert_eq!(get(params, 8), 2048);
                            assert_eq!(get(params, 12), 2);
                            assert!(params[16..].iter().all(|b| *b == 0));
                            let len = if get(params, 4) == 1 { 128 } else { 256 };
                            put(params, 8, len as u32);
                            make_edid(&mut params[16..16 + len]);
                        }
                        0x731140 | 0x731142 | 0x73028a | 0x73028b => {
                            let id = get(params, 4);
                            assert!(id.is_power_of_two() && id & self.connected != 0);
                            assert!(params[8..].iter().all(|b| *b == 0));
                            match cmd {
                                0x731140 => {
                                    assert_eq!(params.len(), 16);
                                    put(params, 8, if id == 1 { 0x18 } else { 0x1b });
                                }
                                0x731142 => {
                                    assert_eq!(params.len(), 16);
                                    assert_eq!(id, 1);
                                    put(params, 8, self.dongle.0);
                                    put(params, 12, self.dongle.1);
                                }
                                0x73028a => {
                                    assert_eq!(params.len(), 20);
                                    put(params, 8, 90_000);
                                    put(params, 12, 600_000);
                                    put(params, 16, 90_000);
                                }
                                _ => {
                                    assert_eq!(params.len(), 56);
                                    let index = if self.crossbar {
                                        self.assigned
                                            .iter()
                                            .position(|&x| x == id)
                                            .map_or(u32::MAX, |i| i as u32)
                                    } else {
                                        3
                                    };
                                    put(params, 8, index);
                                    put(params, 12, 2);
                                    let protocol = if id == 1 { 1 } else { 9 };
                                    put(params, 16, if index == u32::MAX { 2 } else { protocol });
                                    put(params, 36, 11);
                                }
                            }
                        }
                        _ => panic!(),
                    }
                    if let (0x730245, Some(offset)) = (cmd, self.corrupt_edid_reply) {
                        p[offset] ^= 1;
                    }
                }
                Function::Free => {
                    assert_eq!(p.len(), 16);
                    assert_eq!(get(p, 4), 0);
                    self.freed.push(get(p, 8));
                }
            }
            (self.fault)(f, p);
            Ok(())
        }
    }

    #[test]
    fn one_raw_read_per_connected_id_and_reverse_release() {
        for mask in [0, 0x80000005] {
            let mut queue = Fake::new(mask);
            let mut monitors = vec![];
            let result = probe(&mut queue, &mut [0xff; BUFFER_SIZE], |id, bytes, caps| {
                assert_eq!(caps.max_pixel_hz, 600_000_000);
                assert_eq!(
                    (caps.resource_type, caps.resource_index, caps.dcb_index),
                    (2, monitors.len() as u32, 11)
                );
                assert_eq!(
                    (caps.signal, caps.protocol),
                    if id == 1 {
                        (Signal::Tmds, 1)
                    } else {
                        (Signal::DisplayPort, 9)
                    }
                );
                monitors.push((id, bytes.len()));
            });
            assert_eq!(
                result,
                Ok(Masks {
                    supported: 0x80000007,
                    connected: mask,
                    crossbar: true,
                })
            );
            if mask == 0 {
                assert!(monitors.is_empty());
            } else {
                assert_eq!(monitors, [(1, 128), (4, 256), (0x80000000, 256)]);
            }
            assert_eq!(
                queue.freed,
                queue.allocations.into_iter().rev().collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn native_dp_skips_dongle_query() {
        let mut queue = Fake::new(4);
        probe(&mut queue, &mut [0; BUFFER_SIZE], |_, _, caps| {
            assert_eq!(caps.dongle_flags, 0);
        })
        .unwrap();
        assert_eq!(
            queue.controls,
            [
                0x730101, 0x730107, 0x730108, 0x730245, 0x731140, 0x73028a, 0x73028b, 0x731152,
                0x73028b
            ]
        );
    }

    #[test]
    fn tmds_adapter_clamps_the_or_clock_in_hz() {
        for (flags, clock, expected) in [
            (0x03, 0, 165_000_000),
            (0x13, 0, 165_000_000),
            (0x103, 0, 165_000_000),
            (0x113, 300_000_000, 300_000_000),
            (0x113, 700_000_000, 600_000_000),
        ] {
            let mut queue = Fake::new(1);
            queue.dongle = (flags, clock);
            let mut sample = None;
            probe(&mut queue, &mut [0; BUFFER_SIZE], |_, _, caps| {
                sample = Some(caps)
            })
            .unwrap();
            let caps = sample.unwrap();
            assert_eq!(caps.max_pixel_hz, expected);
            assert_eq!((caps.dongle_flags, caps.dongle_clock_hz), (flags, clock));
            assert_eq!(
                queue.controls,
                [
                    0x730101, 0x730107, 0x730108, 0x730245, 0x731140, 0x731142, 0x73028a, 0x73028b,
                    0x731152, 0x73028b
                ]
            );
        }
    }

    #[test]
    fn invalid_caps_abort_before_callback_and_release_client() {
        let mut queue = Fake::new(1);
        queue.dongle = (0x113, 0);
        assert_eq!(
            probe(&mut queue, &mut [0; BUFFER_SIZE], |_, _, _| panic!()),
            Err(Error::Clock(1))
        );
        assert_eq!(queue.freed.last(), Some(&CLIENT));

        let mut queue = Fake::new(1);
        queue.fault = |f, p| {
            if f == Function::Control && get(p, 8) == GET_PCLK_LIMIT {
                put(p, CONTROL + 12, u32::MAX);
            }
        };
        assert_eq!(
            probe(&mut queue, &mut [0; BUFFER_SIZE], |_, _, _| panic!()),
            Err(Error::Clock(1))
        );

        let mut queue = Fake::new(1);
        queue.fault = |f, p| {
            if f == Function::Control && get(p, 8) == OR_GET_INFO {
                put(p, CONTROL + 4, 4);
            }
        };
        assert_eq!(
            probe(&mut queue, &mut [0; BUFFER_SIZE], |_, _, _| panic!()),
            Err(Error::Reply)
        );
    }

    #[test]
    fn fixed_sor_skips_assignment_and_rejects_reuse() {
        let mut queue = Fake::new(1 | 4);
        queue.crossbar = false;
        let mut seen = vec![];
        let result = probe(&mut queue, &mut [0; BUFFER_SIZE], |id, _, caps| {
            seen.push((id, caps.resource_index));
        });
        assert_eq!(seen, [(1, 3)]);
        assert_eq!(result, Err(Error::Route(4)));
        assert!(!queue.controls.contains(&ASSIGN_SOR));
        assert_eq!(queue.freed.last(), Some(&CLIENT));
    }

    #[test]
    fn invalid_or_conflicting_sor_maps_unwind_all_objects() {
        // Inject a fault in the second assignment. The first SOR is excluded.
        type Fault = fn(Function, &mut [u8]);
        let cases: [(Fault, Error); 6] = [
            (|_, p| put(p, 12, 0x22), Error::Status(ASSIGN_SOR, 0x22)),
            (|_, p| p[CONTROL + 8] = 0, Error::Reply),
            (|_, p| put(p, CONTROL + 28, 0), Error::Route(4)), // legacy vs tagged
            (|_, p| put(p, CONTROL + 52, 2), Error::Route(4)), // 2H1OR
            (
                |_, p| {
                    put(p, CONTROL + 24, 5);
                    put(p, CONTROL + 40, 5);
                },
                Error::Route(4),
            ), // excluded
            (
                |_, p| {
                    put(p, CONTROL + 24, 0);
                    put(p, CONTROL + 40, 0);
                },
                Error::Route(4),
            ), // lost first SOR
        ];
        for (fault, error) in cases {
            struct Broken(Fake, Fault);
            impl Transport for Broken {
                fn exchange(&mut self, f: Function, p: &mut [u8]) -> Result<(), Error> {
                    self.0.exchange(f, p)?;
                    if f == Function::Control && get(p, 8) == ASSIGN_SOR && get(p, CONTROL + 4) == 4
                    {
                        (self.1)(f, p);
                    }
                    Ok(())
                }
            }
            let mut queue = Broken(Fake::new(5), fault);
            let mut seen = vec![];
            let result = probe(&mut queue, &mut [0; BUFFER_SIZE], |id, _, _| seen.push(id));
            assert_eq!(seen, [1]);
            assert_eq!(result, Err(error));
            assert_eq!(
                queue.0.freed,
                queue.0.allocations.into_iter().rev().collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn independent_readback_checks_index_type_and_signal() {
        for offset in [8, 12, 16] {
            struct Wrong(Fake, usize);
            impl Transport for Wrong {
                fn exchange(&mut self, f: Function, p: &mut [u8]) -> Result<(), Error> {
                    self.0.exchange(f, p)?;
                    if f == Function::Control
                        && get(p, 8) == OR_GET_INFO
                        && !self.0.assigned.is_empty()
                    {
                        put(p, CONTROL + self.1, 9);
                    }
                    Ok(())
                }
            }
            let mut queue = Wrong(Fake::new(1), offset);
            let result = probe(&mut queue, &mut [0; BUFFER_SIZE], |_, _, _| panic!());
            assert_eq!(result, Err(Error::Route(1)));
            assert_eq!(queue.0.freed.last(), Some(&CLIENT));
        }
    }

    #[test]
    fn lost_control_reply_is_not_a_valid_caps_snapshot() {
        struct Lost(Fake);
        impl Transport for Lost {
            fn exchange(&mut self, f: Function, p: &mut [u8]) -> Result<(), Error> {
                if f == Function::Control && get(p, 8) == DFP_GET_INFO {
                    return Err(Error::Transport);
                }
                self.0.exchange(f, p)
            }
        }
        let mut queue = Lost(Fake::new(1));
        assert_eq!(
            probe(&mut queue, &mut [0; BUFFER_SIZE], |_, _, _| panic!()),
            Err(Error::Transport)
        );
        assert_eq!(queue.0.freed.last(), Some(&CLIENT));
    }

    #[test]
    fn r615_child_allocation_bounds() {
        struct Check(usize);
        impl Transport for Check {
            fn exchange(&mut self, f: Function, p: &mut [u8]) -> Result<(), Error> {
                assert_eq!(f, Function::Alloc);
                assert_eq!(p.len(), 32 + self.0);
                assert_eq!(get(p, 20) as usize, self.0);
                assert!(p[32..].iter().all(|&b| b == 0x55));
                Ok(())
            }
        }
        let params = [0x55; 377];
        for (class, max) in [(0x90f1, 56), (0xc56f, 376), (0xc67d, 40)] {
            let mut queue = Check(max);
            child(&mut queue, DEVICE, 42, class, &params[..max]).unwrap();
            assert_eq!(
                child(&mut queue, DEVICE, 42, class, &params[..=max]),
                Err(Error::Buffer)
            );
        }
    }

    #[test]
    fn allocation_failure_unwinds_only_acquired_objects() {
        let mut queue = Fake::new(1);
        queue.fault = |f, p| {
            if f == Function::Alloc && get(p, 12) == 0x2080 {
                put(p, 16, 0x22);
            }
        };
        let res = probe(&mut queue, &mut [0; BUFFER_SIZE], |_, _, _| panic!());
        assert_eq!(res, Err(Error::Status(0x2080, 0x22)));
        assert_eq!(queue.freed, [DEVICE, CLIENT]);
    }

    #[test]
    fn accepts_control_result_metadata() {
        let mut queue = Fake::new(1);
        queue.fault = |f, p| {
            if f == Function::Control {
                put(p, 24, 0x10108);
            }
        };
        probe(&mut queue, &mut [0; BUFFER_SIZE], |_, _, _| ()).unwrap();
    }

    #[test]
    fn rejects_bad_envelope_subdevice_and_display_ids() {
        for offset in [0, 4, 8, 16, 20, 28, 32, 36, 40, 44, 52] {
            let mut queue = Fake::new(1);
            queue.corrupt_edid_reply = Some(offset);
            let res = probe(&mut queue, &mut [0; BUFFER_SIZE], |_, _, _| panic!());
            assert_eq!(queue.freed.len(), 5);
            assert_eq!(res, Err(Error::Reply), "offset {offset}");
        }
    }

    #[test]
    fn release_failure_is_observable_and_remaining_parents_are_released() {
        let mut queue = Fake::new(0);
        queue.fault = |f, p| {
            if f == Function::Free && get(p, 8) == DISPLAY {
                put(p, 12, 3);
            }
        };
        let res = probe(&mut queue, &mut [0; BUFFER_SIZE], |_, _, _| panic!());
        assert_eq!(res, Err(Error::Status(DISPLAY, 3)));
        assert_eq!(queue.freed.last(), Some(&CLIENT));
    }

    #[test]
    fn rejects_unsupported_mask_and_short_scratch() {
        let mut queue = Fake::new(8);
        let short = probe(&mut queue, &mut [0; BUFFER_SIZE - 1], |_, _, _| panic!());
        assert_eq!(short, Err(Error::Buffer));
        assert!(queue.allocations.is_empty());
        let res = probe(&mut queue, &mut [0; BUFFER_SIZE], |_, _, _| panic!());
        assert_eq!(res, Err(Error::Mask));
        assert_eq!(queue.freed.len(), 5);
    }

    #[test]
    fn edid_requires_exact_size_header_and_each_checksum() {
        let mut data = [0; 2064];
        put(&mut data, 4, 1);
        put(&mut data, 12, RAW);
        make_edid(&mut data[16..]);
        for bytes in [0, 127, 128, 2047, 2049, u32::MAX] {
            put(&mut data, 8, bytes);
            assert_eq!(edid(1, &data), Err(Error::Edid(1)));
        }
        put(&mut data, 8, 2048);
        assert_eq!(edid(1, &data).unwrap().len(), 2048);
        data[16] = 1;
        data[16 + 127] = data[16 + 127].wrapping_sub(1);
        assert_eq!(edid(1, &data), Err(Error::Edid(1)));
        make_edid(&mut data[16..]);
        data[16 + 128] -= 1;
        data[16 + 256] += 1;
        assert_eq!(edid(1, &data), Err(Error::Edid(1)));
    }
}

/// In-place RM control with a caller-provided, heap-backed payload.
pub(crate) fn object_control<'a>(
    queue: &mut impl Transport,
    scratch: &'a mut [u8],
    object: u32,
    cmd: u32,
    bytes: usize,
    init: impl FnOnce(&mut [u8]) -> Result<(), Error>,
) -> Result<&'a [u8], Error> {
    let len = CONTROL.checked_add(bytes).ok_or(Error::Buffer)?;
    let data = scratch.get_mut(..len).ok_or(Error::Buffer)?;
    data.fill(0);
    put(data, 0, CLIENT);
    put(data, 4, object);
    put(data, 8, cmd);
    put(data, 16, bytes as u32);
    init(&mut data[CONTROL..])?;
    call(queue, Function::Control, cmd, data)?;
    Ok(&data[CONTROL..])
}

/// Query static DFP signal type (`Tmds` vs `DisplayPort`) for a supported display ID.
pub(crate) fn probe_signal(
    queue: &mut impl Transport,
    scratch: &mut [u8],
    id: u32,
) -> Option<Signal> {
    let dfp = control(queue, scratch, DFP_GET_INFO, 16, |p| put(p, 4, id)).ok()?;
    if get(dfp, 4) != id {
        return None;
    }
    match get(dfp, 8) & 7 {
        0 => Some(Signal::Tmds),
        3 => Some(Signal::DisplayPort),
        _ => None,
    }
}

/// Dynamically assign an unused SOR for `id`, excluding `excluded_sors` (bits 0..4).
/// Returns `(sor_index, protocol, dcb_index)`.
pub(crate) fn assign_sor(
    queue: &mut impl Transport,
    scratch: &mut [u8],
    id: u32,
    crossbar: bool,
    excluded_sors: u8,
    signal: Signal,
) -> Result<(u32, u32, u32), Error> {
    if !id.is_power_of_two() || excluded_sors & !0xf != 0 || excluded_sors == 0xf {
        return Err(Error::Route(id));
    }
    let initial = control(queue, scratch, OR_GET_INFO, 56, |p| put(p, 4, id))?;
    if get(initial, 4) != id || get(initial, 12) != 2 {
        return Err(Error::Route(id));
    }
    let sor = if crossbar {
        let map = control(queue, scratch, ASSIGN_SOR, 80, |p| {
            put(p, 4, id);
            p[8] = excluded_sors;
        })?;
        if get(map, 4) != id
            || map[8] != excluded_sors
            || get(map, 12) != 0
            || get(map, 16) != 0
            || map[20] != 0
        {
            return Err(Error::Reply);
        }
        let mut selected = None;
        for i in 0..4usize {
            let legacy = get(map, 24 + i * 4);
            let tagged = get(map, 40 + i * 8);
            let kind = get(map, 44 + i * 8);
            if legacy != tagged {
                return Err(Error::Route(id));
            }
            if tagged & id != 0 {
                if kind != 1 || excluded_sors & (1 << i) != 0 || selected.is_some() {
                    return Err(Error::Route(id));
                }
                selected = Some(i as u32);
            }
        }
        selected.ok_or(Error::Route(id))?
    } else {
        get(initial, 8)
    };
    if sor >= 4 || excluded_sors & (1 << sor) != 0 {
        return Err(Error::Route(id));
    }
    let resource = control(queue, scratch, OR_GET_INFO, 56, |p| put(p, 4, id))?;
    if get(resource, 4) != id {
        return Err(Error::Reply);
    }
    let protocol = get(resource, 16);
    if get(resource, 12) != 2
        || get(resource, 8) != sor
        || !matches!(
            (signal, protocol),
            (Signal::Tmds, 1 | 2 | 5) | (Signal::DisplayPort, 8 | 9)
        )
    {
        return Err(Error::Route(id));
    }
    Ok((sor, protocol, get(resource, 36)))
}

/// Re-query connection state, EDIDs, and passive capabilities (without reassigning active SORs).
pub(crate) fn reprobe_connected(
    queue: &mut impl Transport,
    scratch: &mut [u8],
    supported: u32,
    mut monitor: impl FnMut(u32, &[u8], Caps),
) -> Result<u32, Error> {
    if scratch.len() < BUFFER_SIZE {
        return Err(Error::Buffer);
    }
    let state = control(queue, scratch, GET_CONNECT_STATE, 16, |p| {
        put(p, 8, supported)
    })?;
    let connected = get(state, 8) & supported;
    let mut pending = connected;
    let mut cap_scratch = [0u8; CONTROL + 80];
    while pending != 0 {
        let id = 1 << pending.trailing_zeros();
        pending &= !id;
        let Ok(response) = control(queue, scratch, GET_EDID_V2, 16 + EDID_MAX, |p| {
            put(p, 4, id);
            put(p, 8, EDID_MAX as u32);
            put(p, 12, RAW);
        }) else {
            continue;
        };
        let Ok(raw_edid) = edid(id, response) else {
            continue;
        };
        let Ok(dfp) = control(queue, &mut cap_scratch, DFP_GET_INFO, 16, |p| put(p, 4, id)) else {
            continue;
        };
        let (signal, dongle_flags, dongle_clock_hz) = match get(dfp, 8) & 7 {
            0 => {
                let Ok(dongle) =
                    control(queue, &mut cap_scratch, DFP_GET_DONGLE, 16, |p| put(p, 4, id))
                else {
                    continue;
                };
                (Signal::Tmds, get(dongle, 8), get(dongle, 12))
            }
            3 => (Signal::DisplayPort, 0, 0),
            _ => continue,
        };
        let Ok(clocks) = control(queue, &mut cap_scratch, GET_PCLK_LIMIT, 20, |p| put(p, 4, id))
        else {
            continue;
        };
        let Some(mut max_pixel_hz) = get(clocks, 12).checked_mul(1000) else {
            continue;
        };
        if dongle_flags & 2 != 0 {
            let kind = (dongle_flags >> 4) & 0xf;
            let type_two = dongle_flags & 0x100 != 0;
            let adapter_hz = match (kind, type_two) {
                (0, _) | (1, false) => 165_000_000,
                (1, true) => dongle_clock_hz,
                _ => continue,
            };
            max_pixel_hz = max_pixel_hz.min(adapter_hz);
        }
        if max_pixel_hz == 0 {
            continue;
        }
        let Ok(or_info) = control(queue, &mut cap_scratch, OR_GET_INFO, 56, |p| put(p, 4, id))
        else {
            continue;
        };
        if get(or_info, 12) != 2 {
            continue;
        }
        let caps = Caps {
            signal,
            resource_type: get(or_info, 12),
            resource_index: get(or_info, 8),
            protocol: get(or_info, 16),
            dcb_index: get(or_info, 36),
            max_pixel_hz,
            dongle_flags,
            dongle_clock_hz,
        };
        monitor(id, raw_edid, caps);
    }
    Ok(connected)
}
