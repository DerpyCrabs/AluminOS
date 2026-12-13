//! IP Helper TCP tables. Addresses and ports are network-order fields,
//! including the low two bytes of each four-byte port field.
use super::{AF_INET, AF_INET6};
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

fn endpoint(out: &mut Vec<u8>, v6: bool, (ip, port): ([u8; 4], u16)) {
    if v6 {
        out.extend(address6(ip));
        out.extend([0; 4]); // no scope for ::, ::1 or IPv4-mapped addresses
    } else {
        out.extend(ip);
    }
    out.extend(port.to_be_bytes());
    out.extend([0; 2]);
}

pub fn encode(family: i32, class: u32, order: bool, mut rows: Vec<Row>) -> Result<Vec<u8>, u32> {
    let v6 = family == AF_INET6;
    if class > 8 {
        return Err(87);
    }
    // The guest has no owning-module metadata. Never attribute a connection
    // to the current caller or synthesize an owning module.
    if class >= 6 || (v6 && class < 3) || (!v6 && family != AF_INET) {
        return Err(50);
    }
    match class % 3 {
        0 => rows.retain(|row| row.state == LISTEN),
        1 => rows.retain(|row| row.state != LISTEN),
        _ => {}
    }
    if order {
        if v6 {
            rows.sort_unstable_by_key(|r| {
                (
                    address6(r.local.0),
                    r.local.1,
                    address6(r.remote.0),
                    r.remote.1,
                )
            });
        } else {
            rows.sort_unstable_by_key(|r| (r.local, r.remote));
        }
    }
    let stride = if v6 {
        56
    } else if class >= 3 {
        24
    } else {
        20
    };
    let mut out = Vec::with_capacity(4 + stride * rows.len());
    out.extend((rows.len() as u32).to_le_bytes());
    for r in rows {
        if !v6 {
            out.extend(r.state.to_le_bytes());
        }
        endpoint(&mut out, v6, r.local);
        endpoint(&mut out, v6, r.remote);
        if v6 {
            out.extend(r.state.to_le_bytes());
        }
        if class >= 3 {
            out.extend(r.pid.to_le_bytes());
        }
    }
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
