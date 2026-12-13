#[path="../../../kernel/src/gpu_output_poll.rs"]
mod outputs;

#[test]
fn pending_output_does_not_hide_another_outputs_completion() {
    let mut cursor=0;let mut seen=Vec::new();
    let result=outputs::ready(3,&mut cursor,|i| {seen.push(i);Ok::<_,()>(if i==1 {Some(42)}else{None})}).unwrap();
    assert_eq!(result,Some((1,42)));assert_eq!(seen,vec![0,1]);assert_eq!(cursor,2);
}
#[test]
fn repeated_completions_rotate_and_idle_is_bounded() {
    let mut cursor=1;
    for expected in [1,2,0,1] {
        assert_eq!(outputs::ready(3,&mut cursor,|i|Ok::<_,()>(Some(i))).unwrap(),Some((expected,expected)));
    }
    let mut seen=Vec::new();
    assert_eq!(outputs::ready(3,&mut cursor,|i| {seen.push(i);Ok::<Option<()>,()>(None)}),Ok(None));
    assert_eq!(seen,vec![2,0,1]);
    assert_eq!(outputs::ready::<(),()>(0,&mut cursor,|_|panic!("empty layout must not poll")),Ok(None));
}
#[test]
fn device_error_is_not_mistaken_for_pending() {
    let mut cursor=0;
    assert_eq!(outputs::ready::<(),_>(2,&mut cursor,|i| if i==0 {Err(7)}else{panic!("must propagate error")}),Err(7));
}

#[test]
fn late_flip_keeps_its_slot_and_warns_once_before_device_failure() {
    use outputs::{PendingFlip, PollDelay::*};
    let mut flip = PendingFlip::new(1, 0x4000, 100, 75);
    assert_eq!(flip.delay(174), Waiting);
    assert_eq!(flip.delay(175), Late);
    assert_eq!(flip.delay(176), Waiting);
    assert_eq!((flip.pipe, flip.address), (1, 0x4000));
    assert_eq!(flip.delay(1_000_000_175), Stalled);
}
