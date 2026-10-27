use super::*;

fn discovery(function: u64, argument: u64) -> [u64; 4] {
    assert_eq!(argument, 0);
    match function {
        VERSION => [0x10001, 0, 0, 0],
        UID => KVM_UID.map(u64::from),
        FEATURES => [3, 0, 0, 0],
        _ => panic!("unexpected discovery call"),
    }
}

#[test]
fn exact_discovery_then_real_nanoseconds_not_counter_or_seconds() {
    let mut calls = Vec::new();
    let nanos = 1_793_081_766_391_406_873_u64;
    assert_eq!(sample(|f, a| {
        calls.push((f, a));
        if f == PTP {
            assert_eq!(a, VIRTUAL_COUNTER);
            [nanos >> 32, nanos & 0xffff_ffff, 0x12345678, 0x87654321]
        } else { discovery(f, a) }
    }), Ok(nanos));
    assert_eq!(calls, [(VERSION,0),(UID,0),(FEATURES,0),(PTP,0)]);
}

#[test]
fn version_and_uuid_reject_before_further_calls() {
    for version in [0, 0x10000, 0x20000, u64::MAX] {
        assert_eq!(sample(|f, _| { assert_eq!(f, VERSION); [version,0,0,0] }), Err(Error::Unsupported));
    }
    for changed in 0..4 {
        assert_eq!(sample(|f, a| {
            if f == UID { let mut uid=KVM_UID.map(u64::from); uid[changed]^=1; uid }
            else { discovery(f, a) }
        }), Err(Error::Unsupported));
    }
}

#[test]
fn feature_absence_and_errors_never_issue_ptp() {
    for features in [0, 1, 4, 0xffff_ffff, 0xffff_fffe, u64::MAX] {
        assert_eq!(sample(|f,a| {
            if f == FEATURES { [features,0,0,0] } else { discovery(f,a) }
        }), Err(Error::Unsupported));
    }
}

#[test]
fn smc32_undefined_upper_halves_are_ignored() {
    assert_eq!(sample(|f,a| {
        let mut words=if f == PTP { [0x01234567,0x89abcdef,0,0] } else { discovery(f,a) };
        for w in &mut words { *w |= 0xfeed_beef_0000_0000; }
        words
    }), Ok(0x0123456789abcdef));
}

#[test]
fn errors_and_negative_encoded_time_fail_closed() {
    for high in [u64::MAX, 0xffff_ffff] {
        assert_eq!(decode([high,123,0,0]), Err(Error::Unavailable));
    }
    for high in [0x8000_0000,0xffff_fffe,0xdead_beef_8000_0001] {
        assert_eq!(decode([high,123,0,0]), Err(Error::InvalidTime));
    }
}

#[test]
fn representable_boundaries_and_each_call_use_fresh_sample() {
    assert_eq!(decode([0,0,u64::MAX,u64::MAX]), Ok(0));
    assert_eq!(decode([0x7fff_ffff,0xffff_ffff,0,0]), Ok(i64::MAX as u64));
    let mut value=41;
    for expected in [42,43] {
        assert_eq!(sample(|f,a| if f==PTP { value+=1; [0,value,0,0] } else { discovery(f,a) }), Ok(expected));
    }
}
