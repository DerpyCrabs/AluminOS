//! Pure collector tests, included as a child of the production entropy module.
use super::*;

#[test]
fn empty_output_does_not_sample() {
    assert_eq!(collect(&mut [], true, || panic!("sampled")), Ok(()));
    assert_eq!(collect(&mut [], false, || panic!("sampled")), Ok(()));
}

#[test]
fn unsupported_clears_output_without_sampling() {
    let mut output = [0xa5; 17];
    assert_eq!(
        collect(&mut output, false, || panic!("sampled")),
        Err(Error::Unsupported)
    );
    assert_eq!(output, [0; 17]);
}

#[test]
fn legitimate_zero_is_success() {
    let mut output = [0xa5; 8];
    let mut calls = 0;
    assert_eq!(
        collect(&mut output, true, || {
            calls += 1;
            Some(0)
        }),
        Ok(())
    );
    assert_eq!(calls, 1);
    assert_eq!(output, [0; 8]);
}

#[test]
fn partial_word_tail_uses_only_needed_bytes() {
    let mut storage = [0xa5; 13];
    let mut calls = 0;
    assert_eq!(
        collect(&mut storage[1..12], true, || {
            calls += 1;
            Some(if calls == 1 {
                0x0807_0605_0403_0201
            } else {
                0x1817_1615_1413_1211
            })
        }),
        Ok(())
    );
    assert_eq!(calls, 2);
    assert_eq!(
        storage,
        [0xa5, 1, 2, 3, 4, 5, 6, 7, 8, 0x11, 0x12, 0x13, 0xa5]
    );
}

#[test]
fn exhaustion_is_exactly_ten_attempts() {
    let mut output = [0xa5; 17];
    let mut calls = 0;
    assert_eq!(
        collect(&mut output, true, || {
            calls += 1;
            None
        }),
        Err(Error::Unavailable)
    );
    assert_eq!(calls, 10);
    assert_eq!(output, [0; 17]);
}

#[test]
fn late_failure_clears_prefix_and_unwritten_tail() {
    let mut output = [0xa5; 19];
    let mut calls = 0;
    assert_eq!(
        collect(&mut output, true, || {
            calls += 1;
            if calls == 1 { Some(u64::MAX) } else { None }
        }),
        Err(Error::Unavailable)
    );
    assert_eq!(calls, 11);
    assert_eq!(output, [0; 19]);
}

#[test]
fn last_attempt_succeeds_and_budget_resets_per_word() {
    let mut output = [0xa5; 16];
    let mut calls = 0;
    assert_eq!(
        collect(&mut output, true, || {
            calls += 1;
            (calls % 10 == 0).then_some(u64::MAX)
        }),
        Ok(())
    );
    assert_eq!(calls, 20);
    assert_eq!(output, [0xff; 16]);
}
