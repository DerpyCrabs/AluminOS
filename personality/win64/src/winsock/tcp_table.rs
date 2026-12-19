//! IP Helper TCP row marshalling.
#[cfg(test)]
use super::{AF_INET, AF_INET6};
use crate::derpl_ffi::winsock_net::*;
use alloc::vec::Vec;

#[derive(Clone, Copy)]
pub struct Row {
    pub state: u32,
    pub local: ([u8; 4], u16),
    pub remote: ([u8; 4], u16),
    pub pid: u32,
}

pub const LISTEN: u32 = 2;
pub const SYN_SENT: u32 = 3;
pub const ESTABLISHED: u32 = 5;
pub const CLOSE_WAIT: u32 = 8;

pub fn address6(ip: [u8; 4]) -> [u8; 16] {
    match ip {
        [0, 0, 0, 0] => [0; 16],
        [127, 0, 0, 1] => core::net::Ipv6Addr::LOCALHOST.octets(),
        _ => core::net::Ipv4Addr::from(ip).to_ipv6_mapped().octets(),
    }
}

pub fn encode(family: i32, class: u32, order: bool, rows: Vec<Row>) -> Result<Vec<u8>, u32> {
    let rows: Vec<_> = rows
        .into_iter()
        .map(|r| WwsRow {
            state: r.state,
            local: u32::from_be_bytes(r.local.0),
            remote: u32::from_be_bytes(r.remote.0),
            source: r.local.1,
            dest: r.remote.1,
            pid: r.pid,
        })
        .collect();
    let mut out = alloc::vec![0;4+56*rows.len()];
    let r = wws_encode_tcp(family as u32, class, order, &rows, &mut out);
    if r.error != 0 {
        return Err(r.error);
    }
    out.truncate(r.value as usize);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    #[test]
    fn layout_filter_and_order() {
        let client = Row {
            state: ESTABLISHED,
            local: ([127, 0, 0, 1], 256),
            remote: ([127, 0, 0, 1], 255),
            pid: 199,
        };
        let listener = Row {
            state: LISTEN,
            local: client.remote,
            remote: ([0; 4], 0),
            pid: 198,
        };
        let rows = vec![client, listener];
        let out = encode(AF_INET, 5, true, rows.clone()).unwrap();
        assert_eq!(out.len(), 52);
        assert_eq!(&out[12..16], &[0, 255, 0, 0]);
        assert_eq!(&out[24..28], &198u32.to_le_bytes());
        assert_eq!(&out[36..40], &[1, 0, 0, 0]);
        assert_eq!(&out[48..], &199u32.to_le_bytes());
        assert_eq!(encode(AF_INET, 0, false, rows.clone()).unwrap().len(), 24);
        let v6 = encode(AF_INET6, 4, true, rows.clone()).unwrap();
        assert_eq!(v6.len(), 60);
        assert_eq!(v6[19], 1);
        assert_eq!(&v6[52..56], &ESTABLISHED.to_le_bytes());
        assert_eq!(&v6[56..], &199u32.to_le_bytes());
        assert_eq!(encode(AF_INET6, 2, false, rows.clone()), Err(50));
        assert_eq!(encode(AF_INET, 9, false, rows), Err(87));
    }
}
