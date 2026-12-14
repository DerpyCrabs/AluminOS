//! Binary Windows SIDs and the account-independent subset of SDDL aliases.
use alloc::{format, string::String, vec::Vec};
use core::fmt::Write;

pub fn parse(input: &str) -> Option<Vec<u8>> {
    let literal = match input {
        "UN" => "S-1-16-0",
        "LW" => "S-1-16-4096",
        "ME" => "S-1-16-8192",
        "MP" => "S-1-16-8448",
        "HI" => "S-1-16-12288",
        "SI" => "S-1-16-16384",
        "AC" => "S-1-15-2-1",
        "RC" => "S-1-5-12",
        "IU" => "S-1-5-4",
        "AN" => "S-1-5-7",
        "CO" => "S-1-3-0",
        "CG" => "S-1-3-1",
        "OW" => "S-1-3-4",
        "WD" => "S-1-1-0",
        "SY" => "S-1-5-18",
        "LS" => "S-1-5-19",
        "NS" => "S-1-5-20",
        "AU" => "S-1-5-11",
        "BA" => "S-1-5-32-544",
        "BU" => "S-1-5-32-545",
        _ => input,
    };
    let mut parts = literal.strip_prefix("S-1-")?.split('-');
    let authority = parts.next()?;
    let number = if let Some(hex) = authority.strip_prefix("0x") {
        if hex.len() > 12 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u64::from_str_radix(hex, 16).ok()?
    } else {
        if !authority.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        authority.parse::<u64>().ok()?
    };
    if number >= 1 << 48 {
        return None;
    }
    let mut bytes = Vec::with_capacity(8 + 4 * parts.clone().take(15).count());
    bytes.extend_from_slice(&[1, 0]);
    bytes.extend_from_slice(&number.to_be_bytes()[2..]);
    for part in parts {
        if bytes[1] == 15 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        bytes.extend_from_slice(&part.parse::<u32>().ok()?.to_le_bytes());
        bytes[1] += 1;
    }
    (bytes[1] != 0).then_some(bytes)
}

pub fn numeric(bytes: &[u8]) -> Option<String> {
    let &[1, count @ 1..=15, ..] = bytes else {
        return None;
    };
    if bytes.len() != 8 + 4 * usize::from(count) {
        return None;
    }
    let mut auth = [0; 8];
    auth[2..].copy_from_slice(&bytes[2..8]);
    let authority = u64::from_be_bytes(auth);
    let mut result = if authority > u64::from(u32::MAX) {
        format!("S-1-0x{authority:012x}")
    } else {
        format!("S-1-{authority}")
    };
    for rid in bytes[8..].chunks_exact(4) {
        write!(result, "-{}", u32::from_le_bytes(rid.try_into().ok()?)).ok()?;
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_and_binary_sids_round_trip_without_assuming_the_session_user() {
        assert_eq!(parse("WD").unwrap(), [1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0]);
        assert_eq!(parse("BA"), parse("S-1-5-32-544"));
        for text in [
            "S-1-5-21-18432-1001",
            "S-1-1-0",
            "S-1-0x0a123456789a-4294967295",
        ] {
            assert_eq!(numeric(&parse(text).unwrap()).as_deref(), Some(text));
        }
    }
    #[test]
    fn rejects_invalid_and_oversized_sids() {
        for text in [
            "WD-1",
            "S-2-1-0",
            "S-1-5-",
            "S-1-5-4294967296",
            "S-1-281474976710656-1",
            "S-1-1-0-1-2-3-4-5-6-7-8-9-10-11-12-13-14-15",
        ] {
            assert!(parse(text).is_none());
        }
        assert!(numeric(&[1, 1, 0, 0, 0, 0, 0, 1]).is_none());
    }
}

/// Well-known principals that are independent of a machine or domain SID.
pub fn well_known(kind: u32) -> Option<Vec<u8>> {
    let (authority, ids): (u8, &[u32]) = match kind {
        0..=2 => (kind as u8, &[0]),
        3..=6 => (3, &[kind - 3]),
        7 => (5, &[]),
        8..=12 => (5, &[kind - 7]),
        13..=20 => (5, &[kind - 6]),
        22..=24 => (5, &[kind - 4]),
        25 => (5, &[32]),
        26..=34 => (5, &[32, 544 + kind - 26]),
        35..=37 => (5, &[32, 554 + kind - 35]),
        63 => (5, &[17]),
        64 => (5, &[32, 569]),
        65..=69 => (16, &[(kind - 65) * 4096]),
        70 => (5, &[33]),
        71 => (3, &[4]),
        79 => (16, &[8448]),
        80 => (2, &[0]),
        81 => (2, &[1]),
        83 => (15, &[]),
        84 => (15, &[2, 1]),
        85..=94 => (15, &[3, kind - 84]),
        _ => return None,
    };
    let mut sid = alloc::vec![1, ids.len() as u8, 0, 0, 0, 0, 0, authority];
    for rid in ids {
        sid.extend_from_slice(&rid.to_le_bytes());
    }
    Some(sid)
}

pub fn valid(bytes: &[u8]) -> bool {
    bytes.len() >= 8
        && bytes[0] == 1
        && bytes[1] <= 15
        && bytes.len() == 8 + 4 * usize::from(bytes[1])
}

#[test]
fn sid_type_is_not_a_relative_identifier() {
    for (kind, literal) in [
        (1, "WD"),
        (17, "AU"),
        (22, "SY"),
        (26, "BA"),
        (27, "BU"),
        (65, "S-1-16-0"),
        (66, "LW"),
        (67, "ME"),
        (68, "HI"),
        (69, "SI"),
        (79, "MP"),
        (84, "AC"),
        (18, "RC"),
        (13, "AN"),
        (84, "S-1-15-2-1"),
    ] {
        assert_eq!(well_known(kind), parse(literal));
    }
    assert_eq!(well_known(41), None);
    assert!(!valid(&[1, 1, 0, 0, 0, 0, 0, 5]));
}
