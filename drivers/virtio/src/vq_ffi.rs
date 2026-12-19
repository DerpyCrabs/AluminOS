include!(concat!(env!("OUT_DIR"), "/virtio_queues_ffi.rs"));

pub(crate) fn check(status: u32) -> Result<(), crate::Error> {
    use crate::Error;
    Err(match status {
        0 => return Ok(()),
        1 => Error::Backend,
        2 => Error::Bounds,
        3 => Error::Capability,
        4 => Error::Unsupported,
        5 => Error::ResetTimeout,
        6 => Error::Features,
        7 => Error::Status,
        8 => Error::Queue,
        9 => Error::Config,
        10 => Error::Busy,
        _ => Error::Queue,
    })
}
