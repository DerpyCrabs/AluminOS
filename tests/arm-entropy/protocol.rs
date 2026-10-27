use super::*;

fn supported(function: u64, argument: u64) -> [u64; 4] {
    match function {
        VERSION => [0x10000, 0, 0, 0],
        FEATURES => {
            assert!([VERSION, FEATURES, RND64].contains(&argument));
            [0; 4]
        }
        _ => panic!("unexpected discovery call"),
    }
}

#[test]
fn empty_never_probes() {
    assert_eq!(collect(&mut [], |_, _| panic!("empty request")), Ok(()));
}

#[test]
fn discovery_rejects_unknown_versions_and_features_and_clears() {
    for version in [u64::MAX, 0, 0x20000, 0x80000000] {
        let mut output = [7; 19];
        assert_eq!(collect(&mut output, |f, _| { assert_eq!(f, VERSION); [version, 0, 0, 0] }), Err(Error::Unsupported));
        assert_eq!(output, [0; 19]);
    }
    for rejected in [VERSION, FEATURES, RND64] {
        let mut output = [7; 9];
        assert_eq!(collect(&mut output, |f, a| if f == FEATURES && a == rejected { [u64::MAX, 0, 0, 0] } else { supported(f, a) }), Err(Error::Unsupported));
        assert_eq!(output, [0; 9]);
    }
}

#[test]
fn consumes_x3_and_partial_word_with_bounded_transient_retry() {
    let mut samples = 0;
    let mut output = [0; 11];
    assert_eq!(collect(&mut output, |f, a| {
        if f != RND64 { return supported(f, a); }
        assert_eq!(a, 64); samples += 1;
        if samples == 1 { [NO_ENTROPY, 0, 0, 0] } else { [0, 123, 456, 0x0807060504030201] }
    }), Ok(()));
    assert_eq!(samples, 3);
    assert_eq!(output, [1,2,3,4,5,6,7,8,1,2,3]);
}

#[test]
fn late_exhaustion_clears_already_written_bytes() {
    let mut samples = 0;
    let mut output = [7; 17];
    assert_eq!(collect(&mut output, |f, a| {
        if f != RND64 { return supported(f, a); }
        samples += 1;
        if samples == 1 { [0, 0, 0, 123] } else { [NO_ENTROPY, 0, 0, 999] }
    }), Err(Error::Unavailable));
    assert_eq!(samples, 1 + ATTEMPTS_PER_WORD);
    assert_eq!(output, [0; 17]);
}

#[test]
fn permanent_service_failure_is_not_retried() {
    for status in [u64::MAX, (-2_i64) as u64, 1, 0xffff_fffd] {
        let mut samples = 0; let mut output = [9; 8];
        assert_eq!(collect(&mut output, |f, a| {
            if f != RND64 { return supported(f, a); }
            samples += 1; [status, 0, 0, 123]
        }), Err(Error::Unavailable));
        assert_eq!(samples, 1); assert_eq!(output, [0; 8]);
    }
}
