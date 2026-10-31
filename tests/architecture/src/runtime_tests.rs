#[path = "../../../arch/aarch64/runtime.rs"]
mod arm;
#[path = "../../../arch/x86_64/runtime.rs"]
mod x86;

macro_rules! predicates {
    ($name:ident, $arch:ident) => {
        #[test]
        fn $name() {
            use $arch::{IoWidth, VectorKey, matches_owned, port_address};
            let irq = VectorKey {
                base: 0x2000,
                limit: 4095,
            };
            assert!(matches_owned(irq, irq, [0x1000, 0], [0x1000, 0]));
            assert!(!matches_owned(
                VectorKey {
                    base: 0x3000,
                    ..irq
                },
                irq,
                [0x1000, 0],
                [0x1000, 0]
            ));
            assert!(!matches_owned(
                VectorKey { limit: 2047, ..irq },
                irq,
                [0x1000, 0],
                [0x1000, 0]
            ));
            assert!(!matches_owned(irq, irq, [0x2000, 0], [0x1000, 0]));
            assert_eq!(port_address(0xfffc, 4, 0, IoWidth::U32), Some(0xfffc));
            assert_eq!(port_address(0xffff, 1, 0, IoWidth::U8), Some(0xffff));
            assert_eq!(port_address(0xffff, 1, 0, IoWidth::U16), None);
            assert_eq!(port_address(0xfffc, 4, 1, IoWidth::U32), None);
            assert_eq!(port_address(0, 0, 0, IoWidth::U8), None);
            assert_eq!(port_address(0xffff, 2, 0, IoWidth::U8), None);
            assert_eq!(port_address(0x100, 4, usize::MAX, IoWidth::U8), None);
            assert_eq!(port_address(0x100, 4, 1, IoWidth::U16), Some(0x101));
        }
    };
}
predicates!(arm_predicates, arm);
predicates!(x86_predicates, x86);

#[test]
fn primary_idle_accepts_implemented_priority_bits_without_blocking_the_timer() {
    for pmr in [0xff,0xf8,0xf0,0xc0] {assert!(arm::idle_priority_admits(pmr,1,1));}
    for pmr in [0,0x80,0xa0,256] {assert!(!arm::idle_priority_admits(pmr,1,1));}
    assert!(!arm::idle_priority_admits(0xf8,0,1));
    assert!(!arm::idle_priority_admits(0xf8,1,0));
}

#[test]
fn cancelled_skipped_and_replaced_idle_permits_cannot_authorize_wfi() {
    let stamp=arm::IdleArmStamp::new();
    let old=stamp.prepare().unwrap();stamp.publish(old);
    // A skipped mask leaves the affine permit held by its caller. Finishing
    // its timer lease invalidates it before any newer mask can consume it.
    stamp.invalidate();
    assert!(!stamp.consume(old));
    let next=stamp.prepare().unwrap();stamp.publish(next);
    assert_ne!(old,next);
    assert!(!stamp.consume(old),"stale permit must leave new compare owned");
    assert!(stamp.consume(next));
    assert!(!stamp.consume(next),"one WFI attempt per actual arm");
    assert!(!stamp.consume(0));
    let replaced=stamp.prepare().unwrap();stamp.publish(replaced);
    stamp.invalidate(); // ordinary Runtime::arm_timer also invalidates first
    let replacement=stamp.prepare().unwrap();stamp.publish(replacement);
    assert!(!stamp.consume(replaced));
    assert!(stamp.consume(replacement));
    assert!(arm::idle_compare_matches(1,123,123));
    assert!(arm::idle_compare_matches(5,123,123),"already pending timer can wake masked WFI");
    for (control,compare) in [(0,123),(2,123),(3,123),(1,124)] {
        assert!(!arm::idle_compare_matches(control,compare,123),"disabled/masked/replaced compare rejects");
    }
}
