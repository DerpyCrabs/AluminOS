#[cfg(test)]
#[path = "../../../arch/x86_64/personality_tls.rs"]
mod tls;

#[cfg(test)]
mod tests {
    use super::tls::*;
    fn descriptor() -> TcbLayoutV1 {
        TcbLayoutV1 {
            abi_version: 1, size: 152, alignment: 8, upstream_tp_tcb_offset: 0,
            self_pointer: 0, dtv_size: 8, dtv_pointers: 16, tid: 24, did_exit: 28,
            stack_canary: 40, cancel_bits: 48, local_keys: 112, stack_size: 120,
            stack_address: 128, guard_size: 136, cxa_thread_exit_handlers: 144,
            local_key_size: 16, local_key_count: 1024,
        }
    }
    fn image(memory_size: u64, alignment: u64) -> TlsMetadata {
        TlsMetadata { file_size: 0, memory_size, alignment, virtual_address: 0x1000, file_offset: 0 }
    }
    #[test]
    fn descriptor_is_eighteen_u64s() {
        assert_eq!(core::mem::size_of::<TcbLayoutV1>(), 18 * 8);
        assert_eq!(core::mem::align_of::<TcbLayoutV1>(), 8);
        assert_eq!(core::mem::offset_of!(TcbLayoutV1, local_key_count), 17 * 8);
        assert!(descriptor().validate().is_ok());
    }
    #[test]
    fn overlap_and_wrong_compiled_abi_are_rejected() {
        let mut d = descriptor(); d.tid = d.self_pointer;
        assert_eq!(d.validate(), Err(Error::Descriptor));
        let mut d = descriptor(); d.stack_address = u64::MAX;
        assert_eq!(d.validate(), Err(Error::Descriptor));
        let mut d = descriptor(); d.local_key_count = u64::MAX;
        assert_eq!(d.validate(), Err(Error::Descriptor));
        let mut d = descriptor(); d.upstream_tp_tcb_offset = 16;
        assert_eq!(d.validate(), Err(Error::Descriptor));
    }
    #[test]
    fn variant_two_padding_and_disjoint_owned_regions() {
        for n in [0, 1, 63, 64, 65, 572, 960, 4097] {
            for align in [1, 8, 64, 4096] {
                let layout = Layout::calculate(image(n, align), &descriptor()).unwrap();
                assert_eq!(layout.tcb_offset % align as usize, 0);
                assert_eq!(layout.tcb_offset % 8, 0);
                assert_eq!(layout.tcb_offset - layout.tls_offset,
                    (n as usize + align as usize - 1) & !(align as usize - 1));
                assert!(layout.keys_offset >= layout.tcb_offset + 152);
                assert!(layout.dtv_offset >= layout.keys_offset + 16384);
                assert!(layout.allocation_size >= layout.dtv_offset + 16);
                assert_eq!(layout.allocation_size % 4096, 0);
            }
        }
        assert_eq!(Layout::calculate(image(65, 64), &descriptor()).unwrap().tcb_offset, 128);
    }
    #[test]
    fn malformed_image_and_overflow_are_rejected() {
        for align in [0, 3, u64::MAX] {
            assert!(Layout::calculate(image(8, align), &descriptor()).is_err());
        }
        let mut m = image(7, 8); m.file_size = 8;
        assert!(Layout::calculate(m, &descriptor()).is_err());
        let mut m = image(8, 8); m.virtual_address = u64::MAX - 7;
        assert!(Layout::calculate(m, &descriptor()).is_err());
        let mut m = image(8, 8); m.file_offset = u64::MAX - 7; m.file_size = 8;
        assert!(Layout::calculate(m, &descriptor()).is_err());
        assert!(Layout::calculate(image(u64::MAX, 8), &descriptor()).is_err());
        let mut m = image(u64::MAX, 1); m.virtual_address = 0;
        assert!(Layout::calculate(m, &descriptor()).is_err());
        let mut m = image(8, 8); m.virtual_address += 1;
        assert!(Layout::calculate(m, &descriptor()).is_err());
    }
    #[test]
    fn identity_stack_and_entropy_require_valid_numbers() {
        assert!(InitialThread::new(7, 0x1000, 0x9000, 0, 123).is_ok());
        for (tid, bottom, top, guard, canary) in [
            (0, 0x1000, 0x9000, 0, 1), (-1, 0x1000, 0x9000, 0, 1),
            (7, 0, 0x9000, 0, 1), (7, 0x9000, 0x1000, 0, 1),
            (7, 0x1000, 0x9000, 0x2000, 1), (7, 0x1000, 0x9000, 0, 0),
        ] { assert!(InitialThread::new(tid, bottom, top, guard, canary).is_err()); }
    }
}
