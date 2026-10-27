#[cfg(test)]
#[path = "../../../arch/aarch64/personality_tls.rs"]
mod tls;
#[cfg(test)]
mod tests {
    use super::tls::*;
    fn descriptor() -> TcbLayoutV1 {
        TcbLayoutV1 { abi_version:1,size:144,alignment:8,upstream_tp_tcb_offset:16,
            self_pointer:0,dtv_size:8,dtv_pointers:16,tid:24,did_exit:28,
            stack_canary:32,cancel_bits:40,local_keys:104,stack_size:112,
            stack_address:120,guard_size:128,cxa_thread_exit_handlers:136,
            local_key_size:16,local_key_count:1024 }
    }
    fn image(n:u64,a:u64)->TlsMetadata {
        TlsMetadata {file_size:0,memory_size:n,alignment:a,virtual_address:0,file_offset:0}
    }
    #[test]
    fn variant_one_keeps_tcb_before_tp_and_linker_tls_after_it() {
        for align in [1,8,16,64,256,4096,8192] {
            for bytes in [0,1,65,572,4097] {
                let l=Layout::calculate(image(bytes,align),&descriptor()).unwrap();
                assert_eq!(l.tp_offset-l.tcb_offset,128);
                assert_eq!(l.tp_offset%align as usize,0);
                assert_eq!(l.tls_offset-l.tp_offset,(16+align as usize-1)&!(align as usize-1));
                assert!(l.tls_offset>=l.tcb_offset+144);
                assert!(l.keys_offset>=l.tls_offset+bytes as usize);
                assert!(l.dtv_offset>=l.keys_offset+16384);
                assert!(l.allocation_size>=l.dtv_offset+16);
                assert_eq!(l.allocation_size%4096,0);
            }
        }
        // Actual retained local-exec linker fixture uses TP+64 and TP+67.
        let l=Layout::calculate(image(4,64),&descriptor()).unwrap();
        assert_eq!(l.tls_offset-l.tp_offset,64);
    }
    #[test]
    fn rejects_wrong_abi_and_invalid_image_geometry() {
        let mut d=descriptor();d.size=152;
        assert_eq!(Layout::calculate(image(8,8),&d),Err(Error::Descriptor));
        for a in [0,3,u64::MAX] { assert!(Layout::calculate(image(8,a),&descriptor()).is_err()); }
        let mut m=image(8,64);m.file_size=9;
        assert!(Layout::calculate(m,&descriptor()).is_err());
        m.file_size=1;m.virtual_address=1;
        assert!(Layout::calculate(m,&descriptor()).is_err());
        assert!(Layout::calculate(image(u64::MAX,8),&descriptor()).is_err());
    }
}
