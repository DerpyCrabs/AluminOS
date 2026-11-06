use aluminos_hda::{pcm::{Layout,LinkClock},controller::Fault};
#[test]
fn reject_unsafe_or_unrepresentable_dma_geometry() {
    let good=Layout{bdl:0x1000,samples:0x2000,period_bytes:4096,periods:4};
    assert!(good.validate(false).is_ok());
    for bad in [Layout{bdl:0,..good},Layout{bdl:0x2000,..good},Layout{samples:0x2001,..good},
        Layout{periods:1,..good},Layout{periods:257,..good},Layout{period_bytes:0,..good},
        Layout{period_bytes:130,..good},Layout{period_bytes:0xffffff80,..good},
        Layout{samples:u64::MAX-127,..good}] {assert_eq!(bad.validate(true),Err(Fault::Address));}
    let high=Layout{samples:1<<32,..good};
    assert_eq!(high.validate(false),Err(Fault::Address));assert!(high.validate(true).is_ok());
}
#[test]
fn link_clock_counts_actual_bytes_across_wraps_and_cbl_boundary() {
    let mut clock=LinkClock::after_reset(19200,256,0).unwrap();
    for ms in 1..=1000u64 {
        let bytes=ms*192;let ring=bytes%19200;
        let lpib=if ring==0 && ms%200==100 {19200}else{ring as u32};
        assert_eq!(clock.observe(lpib,ms*1_000_000).unwrap().frames,ms*48);
    }
}
#[test]
fn time_never_synthesizes_played_samples_and_ambiguous_lap_poisoned() {
    let mut clock=LinkClock::after_reset(19200,256,0).unwrap();
    assert_eq!(clock.observe(0,40_000_000).unwrap().frames,0);
    assert_eq!(clock.observe(192,41_000_000).unwrap().frames,48);
    assert!(matches!(clock.observe(192,141_000_000),Err(Fault::Timeout(_))));
    assert_eq!(clock.observe(384,142_000_000),Err(Fault::Failed));
}
#[test]
fn reject_reset_backwards_time_and_impossible_position() {
    for (position,time) in [(19201,1_000_000),(19000,1_000_000),(0,0)] {
        let mut clock=LinkClock::after_reset(19200,256,1).unwrap();
        assert_eq!(clock.observe(position,time),Err(Fault::Io));
    }
}
