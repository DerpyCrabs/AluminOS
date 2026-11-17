use aluminos_usb::{Error,control::{ControlTd,PendingControl},ring::Trb};
fn td(incoming:bool,length:u16)->ControlTd {
    let n=length.to_le_bytes();ControlTd::new([if incoming{0xa1}else{0x21},9,0,2,3,0,n[0],n[1]],0x10000,1024).unwrap()
}
fn pending(incoming:bool,length:u16)->PendingControl {
    PendingControl::new(2,td(incoming,length),0x2000,(length!=0).then_some(0x2010),0x2020).unwrap()
}
fn event(address:u64,code:u8,residual:u32)->Trb {Trb::new(32,address,(u32::from(code)<<24)|residual,(2<<24)|(1<<16))}
#[test]fn no_data_always_ends_with_in_status_even_for_in_request() {
    for incoming in [false,true] {
        let t=td(incoming,0);assert_eq!(t.setup.control>>16&3,0);assert_eq!(t.setup.control&64,64);
        assert!(t.data.is_none());assert_eq!(t.status.control>>16&1,1);assert_eq!(t.entries(),2);
    }
}
#[test]fn out_data_and_in_status_do_not_inherit_in_request_flags() {
    let t=td(false,1);assert_eq!(t.setup.control>>16&3,2);
    let d=t.data.unwrap();assert_eq!((d.kind(),d.parameter,d.status,d.control>>16&1),(3,0x10000,1,0));
    assert_eq!(d.control&4,0);assert_eq!(t.status.control>>16&1,1);assert_ne!(t.status.control&32,0);
}
#[test]fn in_data_reports_short_packets_and_ends_with_out_status() {
    let t=td(true,18);assert_eq!(t.setup.control>>16&3,3);
    assert_ne!(t.data.unwrap().control&4,0);assert_eq!(t.data.unwrap().control>>16&1,1);
    assert_eq!(t.status.control>>16&1,0);
}
#[test]fn capacity_and_64k_boundary_are_checked_before_publication() {
    let request=[0x80,6,0,1,0,0,18,0];
    assert!(ControlTd::new(request,0x10000,17).is_err());
    assert!(ControlTd::new(request,0xffff,1024).is_err());
    assert!(ControlTd::new(request,u64::MAX-4,1024).is_err());
    assert!(ControlTd::new(request,0xffee,18).is_ok());
}
#[test]fn completion_requires_status_not_just_short_data() {
    let mut p=pending(true,18);assert_eq!(p.accept(event(0x2010,13,10)),Ok(None));
    assert_eq!(p.accept(event(0x2020,1,0)),Ok(Some(Ok(8))));
    assert_eq!(p.accept(event(0x2020,1,0)),Err(Error::Completion));
}
#[test]fn zero_byte_short_read_is_a_success_only_after_status() {
    let mut p=pending(true,18);assert_eq!(p.accept(event(0x2010,13,18)),Ok(None));
    assert_eq!(p.accept(event(0x2020,1,0)),Ok(Some(Ok(0))));
}
#[test]fn status_completion_preserves_exact_out_length() {
    assert_eq!(pending(false,1).accept(event(0x2020,1,0)),Ok(Some(Ok(1))));
    assert_eq!(pending(false,0).accept(event(0x2020,1,0)),Ok(Some(Ok(0))));
}
#[test]fn invalid_or_duplicate_short_events_cannot_release_the_td() {
    for e in [event(0x2000,13,0),event(0x2020,13,0),event(0x2010,13,19)] {
        assert_eq!(pending(true,18).accept(e),Err(Error::Completion));
    }
    assert_eq!(pending(false,18).accept(event(0x2010,13,1)),Err(Error::Completion));
    let mut p=pending(true,18);p.accept(event(0x2010,13,1)).unwrap();
    assert_eq!(p.accept(event(0x2010,13,1)),Err(Error::Completion));
}
#[test]fn errors_can_identify_any_owned_stage_but_not_another_transfer() {
    for address in [0x2000,0x2010,0x2020] {
        assert_eq!(pending(true,18).accept(event(address,6,0)),Ok(Some(Err(Error::Stall))));
        assert_eq!(pending(true,18).accept(event(address,4,0)),Ok(Some(Err(Error::Completion))));
    }
    assert_eq!(pending(true,18).accept(event(0x2030,6,0)),Err(Error::Completion));
}
#[test]fn malformed_success_and_foreign_event_identity_are_rejected() {
    let base=event(0x2020,1,0);
    for e in [event(0x2000,1,0),event(0x2010,1,0),event(0x2020,1,1),
        Trb{control:base.control^(1<<24),..base},Trb{control:base.control^(2<<16),..base},
        Trb{control:base.control|4,..base}] {
        assert_eq!(pending(true,18).accept(e),Err(Error::Completion));
    }
}
#[test]fn malformed_stage_addresses_cannot_acquire_ownership() {
    assert!(PendingControl::new(0,td(true,1),0x2000,Some(0x2010),0x2020).is_err());
    assert!(PendingControl::new(1,td(true,1),0x2000,None,0x2020).is_err());
    assert!(PendingControl::new(1,td(true,1),0x2000,Some(0x2000),0x2020).is_err());
    assert!(PendingControl::new(1,td(true,0),0x2000,Some(0x2010),0x2020).is_err());
}
