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
