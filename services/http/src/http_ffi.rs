use crate::{Error, Header};
use alloc::vec::Vec;

#[allow(unsafe_code)]
mod bindings {
    include!(concat!(env!("OUT_DIR"), "/http_protocol_ffi.rs"));
}
pub(crate) use bindings::*;

/// The registry owns the allocation. Each identity has a single Rust owner.
pub(crate) struct Handle(usize);

impl Handle {
    pub fn new(reply: Reply) -> Self {
        assert!(
            reply.error == 0 && reply.value != 0,
            "HTTP owner allocation failed"
        );
        Self(reply.value)
    }

    pub fn id(&self) -> usize {
        self.0
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let closed = http_close(self.0);
        debug_assert_eq!(closed.value, 1);
    }
}

#[test]
fn drop_releases_each_registry_entry() {
    let owners = [
        Handle::new(http_stream_new(64, 0)),
        Handle::new(http_ws_new(64, &[], &[], &[])),
        Handle::new(http_manager_new(false)),
        Handle::new(http_worker_new(1, 1, 64, false)),
        Handle::new(http_engine_new()),
    ];
    for owner in owners {
        let id = owner.id();
        drop(owner);
        assert_eq!(http_close(id).value, 0);
    }
}

impl Reply {
    pub fn checked(self) -> Result<Self, Error> {
        match self.error {
            0 => Ok(self),
            1 => Err(Error::Invalid),
            2 => Err(Error::Unsupported),
            3 => Err(Error::Limit),
            4 => Err(Error::Incomplete),
            _ => Err(Error::Failed),
        }
    }
}

pub(crate) fn buffer(len: usize) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).map_err(|_| Error::Limit)?;
    bytes.resize(len, 0);
    Ok(bytes)
}

/// Only for non-consuming calls. SHORT returns the exact required length.
pub(crate) fn bytes(mut call: impl FnMut(&mut [u8]) -> Reply) -> Result<(Reply, Vec<u8>), Error> {
    let mut reply = call(&mut []);
    let mut data = Vec::new();
    if reply.error == 6 && reply.value != 0 {
        data = buffer(reply.value)?;
        reply = call(&mut data);
    }
    Ok((reply, data))
}

#[derive(Default)]
pub(crate) struct Fields {
    pub layout: Vec<Field>,
    pub data: Vec<u8>,
}
impl Fields {
    pub fn headers(headers: &[Header]) -> Result<Self, Error> {
        let mut fields = Self::default();
        for h in headers {
            fields.add(&h.name, &h.value)?;
        }
        Ok(fields)
    }

    pub fn add(&mut self, name: &[u8], value: &[u8]) -> Result<(), Error> {
        crate::push(
            &mut self.layout,
            Field {
                name: name.len(),
                value: value.len(),
            },
        )?;
        crate::append(&mut self.data, name)?;
        crate::append(&mut self.data, value)
    }
}
