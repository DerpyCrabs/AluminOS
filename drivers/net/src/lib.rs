#![no_std]
#![forbid(unsafe_code)]
//! Bounded native Ethernet frames. No DMA addresses, sockets or descriptor ABI.

/// Ethernet header plus 1500-byte payload, without FCS or VLAN extensions.
pub const MAX_FRAME_LEN: usize = 1514;
pub const MIN_FRAME_LEN: usize = 14;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MacAddress(pub [u8; 6]);
/// Hardware checksum offload capabilities advertised by a `NetworkDevice`.
/// When a TX offload flag is set, the stack may omit computing that protocol's
/// checksum (leaving zero in the header field) and the driver guarantees
/// hardware or driver-assisted checksum generation before transmission.
/// When an RX offload flag is set, the driver guarantees every delivered frame
/// of that protocol has already passed hardware or fallback checksum validation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChecksumOffload {
    pub rx_ipv4: bool,
    pub rx_tcp_udp: bool,
    pub tx_ipv4: bool,
    pub tx_tcp_udp: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Device,
    Protocol,
    Busy,
    FrameLength,
}
/// Borrow of CPU-owned bytes, never of live device-visible storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameRef<'a>(&'a [u8]);
impl<'a> FrameRef<'a> {
    pub fn new(bytes: &'a [u8]) -> Result<Self, Error> {
        if !(MIN_FRAME_LEN..=MAX_FRAME_LEN).contains(&bytes.len()) {
            return Err(Error::FrameLength);
        }
        Ok(Self(bytes))
    }
    pub fn bytes(self) -> &'a [u8] {
        self.0
    }
}
/// Owned fixed-capacity CPU frame; copying a borrowed receive frame retains it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    bytes: [u8; MAX_FRAME_LEN],
    len: usize,
}
impl Frame {
    pub fn copy_from(frame: FrameRef<'_>) -> Self {
        let mut owned = Self {
            bytes: [0; MAX_FRAME_LEN],
            len: frame.0.len(),
        };
        owned.bytes[..owned.len].copy_from_slice(frame.0);
        owned
    }
    /// Construct an owned frame by writing directly into its payload buffer
    /// (avoiding an extra stack-buffer copy in packet adapters).
    pub fn from_writer<R>(len: usize, write: impl FnOnce(&mut [u8]) -> R) -> Result<(Self, R), Error> {
        if !(MIN_FRAME_LEN..=MAX_FRAME_LEN).contains(&len) {
            return Err(Error::FrameLength);
        }
        let mut owned = Self {
            bytes: [0; MAX_FRAME_LEN],
            len,
        };
        let result = write(&mut owned.bytes[..len]);
        Ok((owned, result))
    }
    pub fn as_ref(&self) -> FrameRef<'_> {
        FrameRef(&self.bytes[..self.len])
    }
}
pub trait FrameSink {
    /// Whether one more frame can be retained. Checked before consuming an RX
    /// completion; false leaves it owned by the driver until a later poll.
    fn can_receive(&self) -> bool { true }
    /// Synchronous CPU-only borrow, valid during this call; do not reenter driver.
    fn receive(&mut self, frame: FrameRef<'_>);
}
pub trait NetworkDevice {
    fn mac_address(&self) -> MacAddress;
    /// Hardware checksum offload capabilities supported by this device.
    fn checksum_offload(&self) -> ChecksumOffload {
        ChecksumOffload::default()
    }
    /// Copy one fully checksummed Ethernet frame into bounded driver storage.
    /// Success means queued, not delivered. Busy leaves the caller's frame intact.
    fn transmit(&mut self, frame: FrameRef<'_>) -> Result<(), Error>;
    /// Queue one frame for transmission; when `more` is true, drivers may defer
    /// ringing the hardware TX doorbell until a subsequent `transmit_more(..., false)`
    /// or `flush_tx()` call.
    fn transmit_more(&mut self, frame: FrameRef<'_>, more: bool) -> Result<(), Error> {
        let _ = more;
        self.transmit(frame)
    }
    /// Flush any deferred TX doorbells queued via `transmit_more(..., true)`.
    fn flush_tx(&mut self) -> Result<(), Error> {
        Ok(())
    }
    /// Process at most `budget` total RX and TX completions, capped by queue limits.
    /// Returns completions consumed, including TX reclamation. Zero does no I/O.
    /// Check sink readiness before each RX completion; TX reclamation must still
    /// progress when the sink is full (within the same total completion budget).
    fn poll(&mut self, budget: usize, sink: &mut dyn FrameSink) -> Result<usize, Error>;
}
